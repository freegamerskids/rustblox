//! Mapping from the live instance tree onto `rbx-render`'s frame hand-off.
//!
//! [`build_frame_input`] walks `Workspace`, `Lighting` and the current
//! `Camera` and fills an [`rbx_render::FrameInput`]; [`build_snapshot`] then
//! runs the renderer's CPU pass through [`rbx_render::FrameInput::build`].
//! The mapping is read-only: it copies property values and never writes the
//! tree. The renderer itself stays independent of `rbx-dom`.
//!
//! # Identity and ordering
//!
//! A [`rbx_render::RenderId`] and the `creation_order` field are both the
//! instance's `rbx_variant::Ref` value. References are allocated
//! monotonically when an instance is created, so the raw value is a stable
//! creation order within one tree; two instances never share it. Full paths
//! come from [`rbx_dom::Instance::get_full_name`]. Both are the final
//! deterministic tie-breaks the renderer documents.
//!
//! # Scope
//!
//! The walk collects:
//!
//! - `Part`, `WedgePart`, `CornerWedgePart` and `MeshPart` primitives;
//!   an unavailable mesh asset draws the documented block fallback;
//! - `Decal` and `Texture` children of a drawn part;
//! - `PointLight`, `SpotLight` and `SurfaceLight` instances that are direct
//!   children of a `BasePart` or `Attachment`; the renderer drops disabled
//!   and zero-contribution lights;
//! - `Highlight` instances anywhere below `Workspace`, in depth-first order,
//!   with the first 255 consuming slots whether or not they are enabled;
//! - `Lighting` properties, the first `Atmosphere`, and enabled post-effect
//!   children of `Lighting` and of the current camera;
//! - the camera assigned to `Workspace.CurrentCamera`, using the clip and
//!   inset rules of `docs/spec/rendering.md`.
//!
//! Terrain chunk meshes from the live [`super::TerrainEngine`] are appended to
//! the scene. CSG, particles, beams, trails and `Sky` are not part of the
//! frame hand-off; `rbx-render` draws its own procedural sky.

use std::cell::RefMut;
use std::collections::HashMap;
use std::sync::Arc;

use rbx_dom::{Dom, Instance};
use rbx_math::{CFrame, Color3, NormalId, Vector2, Vector3};
use rbx_render::{
    Appearance, Atmosphere, Bloom, Blur, Camera, CameraType, Clouds, ColorCorrection, ColorGrading,
    DecalPlacement, DecalUv, DepthOfField, FieldOfViewMode, Fog, FrameInput, Geometry, Highlight,
    HighlightDepthMode, HighlightTargets, LightAttenuationMode, Lighting, LightingStyle,
    LocalLight, LocalLightKind, Material, MaterialMaps, OrthographicMode, OverlayPlacement,
    PartShape, PostEffect, ProjectionType, QualityLevel, RenderId, RenderSnapshot, ResampleMode,
    Scene, ScenePart, Sky, SkyFace, SpecialMeshShape, SunRays, SurfaceAlphaMode, SurfaceMaps,
    Technology, TerrainDecoration, TextureData, TextureUv, TonemapperPreset, Viewport,
    WaterAppearance, special_mesh_unit,
};
use rbx_variant::{EnumValue, Variant};

use super::assets::ContentHost;
use super::effects::EffectRenderData;

/// The per-frame host inputs the scene mapper needs.
///
/// The windowed client supplies the same viewport it hands the GUI layout and
/// the quality level it resolved for the display; the remaining fields are
/// the render counter and the inter-frame duration from the scheduler.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SceneSettings {
    /// Monotonic client render counter.
    pub frame_index: u64,
    /// Wall-clock inter-frame duration in seconds.
    pub frame_delta: f32,
    /// Fullscreen pixel size and the GUI insets.
    pub viewport: Viewport,
    /// The active render quality level.
    pub quality: QualityLevel,
    /// Whether the light grid and froxel clusters shade the frame.
    pub light_grid: bool,
}

impl Default for SceneSettings {
    fn default() -> Self {
        Self {
            frame_index: 0,
            frame_delta: 0.0,
            viewport: Viewport::new(Vector2::new(1.0, 1.0)),
            quality: QualityLevel::AUTOMATIC,
            light_grid: std::env::var_os("RUSTBLOX_LIGHT_GRID").is_none_or(|value| value != "0"),
        }
    }
}

/// Builds the frame input for one scheduler frame.
///
/// A tree without a `Workspace` yields an empty scene and no camera, which
/// [`rbx_render::FrameInput::build`] turns into no snapshot. A tree with a
/// workspace but no `CurrentCamera` also yields no snapshot.
pub fn build_frame_input(dom: &Dom, settings: &SceneSettings) -> FrameInput {
    build_frame_input_with_content_and_terrain(dom, settings, None, None)
}

/// Builds the frame input with an optional content backend for meshes and
/// textures. The plain form renders the documented fallbacks.
pub fn build_frame_input_with_content(
    dom: &Dom,
    settings: &SceneSettings,
    content: Option<&std::rc::Rc<std::cell::RefCell<ContentHost>>>,
) -> FrameInput {
    build_frame_input_with_content_and_terrain(dom, settings, content, None)
}

/// Builds the frame input with the live terrain chunk meshes.
///
/// The engine passes its terrain value so the scene carries the solid and
/// water chunk meshes; a caller without terrain passes `None`.
pub fn build_frame_input_with_terrain(
    dom: &Dom,
    settings: &SceneSettings,
    terrain: Option<&mut super::TerrainEngine>,
) -> FrameInput {
    build_frame_input_with_content_and_terrain(dom, settings, None, terrain)
}

/// Builds the frame input with both the content backend and terrain meshes.
pub fn build_frame_input_with_content_and_terrain(
    dom: &Dom,
    settings: &SceneSettings,
    content: Option<&std::rc::Rc<std::cell::RefCell<ContentHost>>>,
    terrain: Option<&mut super::TerrainEngine>,
) -> FrameInput {
    build_frame_input_with_content_terrain_effects(dom, settings, content, terrain, None)
}

/// Builds the frame input with the content backend, terrain and the effects
/// phase output.
///
/// This is the engine's frame hand-off: the effects draws are completed with
/// the frame's camera before [`rbx_render::FrameInput::build`] sorts and
/// snapshots the scene.
pub fn build_frame_input_with_content_terrain_effects(
    dom: &Dom,
    settings: &SceneSettings,
    content: Option<&std::rc::Rc<std::cell::RefCell<ContentHost>>>,
    terrain: Option<&mut super::TerrainEngine>,
    effects: Option<&EffectRenderData<'_>>,
) -> FrameInput {
    let root = dom.root();
    let workspace = root.find_service("Workspace").ok().flatten();
    let lighting_instance = root.find_service("Lighting").ok().flatten();

    let mut scene = workspace
        .as_ref()
        .map(|workspace| {
            let mut content = content.map(|content| content.borrow_mut());
            collect_scene(dom, workspace, &mut content)
        })
        .unwrap_or_default();
    if let Some(terrain) = terrain {
        scene.terrain.extend(terrain.render_draws().iter().cloned());
    }
    let camera_instance = workspace
        .as_ref()
        .and_then(|workspace| current_camera_instance(dom, workspace));
    let camera = camera_instance
        .as_ref()
        .map(|instance| camera_from(instance, settings.viewport));
    if let Some(effects) = effects {
        scene.effects = super::effects::build_draws(dom, effects, camera.as_ref());
    }

    let mut post_effects = Vec::new();
    if let Some(lighting) = &lighting_instance {
        collect_post_effects(lighting, &mut post_effects);
    }
    if let Some(camera_instance) = &camera_instance {
        collect_post_effects(camera_instance, &mut post_effects);
    }

    let lighting = lighting_from(lighting_instance.as_ref());
    let grid_supported = settings.light_grid
        && !matches!(
            lighting.resolved(settings.quality).tier,
            rbx_render::Technology::Compatibility | rbx_render::Technology::Legacy
        );
    let light_grid = rbx_render::LightGridSettings {
        enabled: grid_supported,
        ..rbx_render::LightGridSettings::default()
    };
    FrameInput {
        frame_index: settings.frame_index,
        frame_delta: settings.frame_delta,
        camera,
        scene,
        water: water_from(workspace.as_ref()),
        decoration: decoration_from(workspace.as_ref()),
        lighting,
        quality: settings.quality,
        post_effects,
        light_grid,
    }
}

/// The water appearance values of the `Terrain` instance below `Workspace`.
///
/// `WaterTransparency` already reaches the renderer through each terrain
/// draw's opacity, so only the shading and wave values are copied here.
fn water_from(workspace: Option<&Instance>) -> WaterAppearance {
    let default = WaterAppearance::default();
    let Some(terrain) = workspace.and_then(|workspace| {
        workspace
            .children()
            .into_iter()
            .find(|child| child.class_name() == "Terrain")
    }) else {
        return default;
    };
    WaterAppearance {
        reflectance: f32_property(&terrain, "WaterReflectance").unwrap_or(default.reflectance),
        wave_size: f32_property(&terrain, "WaterWaveSize").unwrap_or(default.wave_size),
        wave_speed: f32_property(&terrain, "WaterWaveSpeed").unwrap_or(default.wave_speed),
    }
}

/// The animated-grass settings of the `Terrain` instance below `Workspace`.
///
/// `Decoration` gates the blades, `GrassLength` scales them, and
/// `Workspace.GlobalWind` supplies the wind vector. A zero wind keeps the
/// renderer's default breeze.
fn decoration_from(workspace: Option<&Instance>) -> TerrainDecoration {
    let default = TerrainDecoration::default();
    let Some(workspace) = workspace else {
        return default;
    };
    let Some(terrain) = workspace
        .children()
        .into_iter()
        .find(|child| child.class_name() == "Terrain")
    else {
        return default;
    };
    TerrainDecoration {
        enabled: bool_property(&terrain, "Decoration").unwrap_or(default.enabled),
        grass_length: f32_property(&terrain, "GrassLength").unwrap_or(default.grass_length),
        wind: vector3_property(workspace, "GlobalWind").unwrap_or(Vector3::ZERO),
    }
}

/// Builds the immutable render snapshot, or `None` when there is no camera.
pub fn build_snapshot(dom: &Dom, settings: &SceneSettings) -> Option<RenderSnapshot> {
    build_frame_input(dom, settings).build()
}

/// Builds the immutable render snapshot with an installed content backend.
pub fn build_snapshot_with_content(
    dom: &Dom,
    settings: &SceneSettings,
    content: Option<&std::rc::Rc<std::cell::RefCell<ContentHost>>>,
) -> Option<RenderSnapshot> {
    build_frame_input_with_content(dom, settings, content).build()
}

/// Builds the immutable render snapshot with terrain meshes.
pub fn build_snapshot_with_terrain(
    dom: &Dom,
    settings: &SceneSettings,
    terrain: Option<&mut super::TerrainEngine>,
) -> Option<RenderSnapshot> {
    build_frame_input_with_terrain(dom, settings, terrain).build()
}

/// Collects every drawable part, light and highlight below `Workspace`.
fn collect_scene(
    dom: &Dom,
    workspace: &Instance,
    content: &mut Option<RefMut<'_, ContentHost>>,
) -> Scene {
    let mut scene = Scene::default();
    let variants = MaterialVariants::new(dom);
    let mut stack: Vec<Instance> = workspace.children().into_iter().rev().collect();
    while let Some(instance) = stack.pop() {
        let class = instance.class_name();
        if is_primitive_part(class) {
            let mut part = part_from(&instance, class, content, &variants);
            collect_part_children(&instance, &mut part, &mut scene.lights);
            scene.parts.push(part);
        } else if class == "Highlight" {
            let highlight = highlight_from(&instance);
            scene.highlight_targets.push(HighlightTargets {
                highlight: highlight.id,
                targets: highlight_target_ids(dom, &instance),
            });
            scene.highlights.push(highlight);
        }
        for child in instance.children().into_iter().rev() {
            stack.push(child);
        }
    }
    if let Some(host) = content.as_mut() {
        scene.materials = Some(host.material_textures());
    }
    scene.sky = Some(sky_from(dom, content));
    scene.clouds = clouds_from(workspace);
    scene
}

/// The drawn `BasePart` ids a highlight covers.
///
/// The target is `Adornee` when set, otherwise the highlight's parent. Every
/// `BasePart` descendant of the target is included, and the target itself
/// when it is a part. Only classes the scene mapper draws are collected, so a
/// target that is not drawn contributes no pixels.
fn highlight_target_ids(dom: &Dom, highlight: &Instance) -> Vec<RenderId> {
    let target = ref_property(highlight, "Adornee")
        .and_then(|referent| dom.instance(referent))
        .or_else(|| highlight.parent());
    let Some(target) = target else {
        return Vec::new();
    };
    let mut ids = Vec::new();
    let mut stack = vec![target];
    while let Some(instance) = stack.pop() {
        if is_primitive_part(instance.class_name()) {
            ids.push(RenderId(instance.referent().get()));
        }
        for child in instance.children().into_iter().rev() {
            stack.push(child);
        }
    }
    ids
}

/// Whether a class is drawn as a primitive part.
///
/// `MeshPart` is included because `docs/spec/rendering.md` §3.6.1 defines a
/// deterministic block fallback when the mesh asset is unavailable. Terrain
/// chunk meshes are appended separately; solid-model classes are out of scope.
fn is_primitive_part(class: &str) -> bool {
    matches!(class, "Part" | "WedgePart" | "CornerWedgePart" | "MeshPart")
}

/// Builds one part description from its instance.
fn part_from(
    instance: &Instance,
    class: &str,
    content: &mut Option<RefMut<'_, ContentHost>>,
    variants: &MaterialVariants,
) -> ScenePart {
    let size = vector3_property(instance, "Size").unwrap_or(Vector3::new(4.0, 1.0, 2.0));
    let shape = match class {
        "WedgePart" => PartShape::Wedge,
        "CornerWedgePart" => PartShape::CornerWedge,
        "MeshPart" => PartShape::Block,
        _ => enum_property(instance, "Shape")
            .and_then(|value| PartShape::from_enum_value(value as i32))
            .unwrap_or(PartShape::Block),
    };
    let default_appearance = Appearance::default();
    let color = color3_property(instance, "Color")
        .or_else(|| brick_color_property(instance, "BrickColor").map(rbx_math::BrickColor::color))
        .unwrap_or(default_appearance.color);
    let material = enum_property(instance, "Material")
        .and_then(|value| Material::from_enum_value(value as u16))
        .unwrap_or(default_appearance.material);
    let appearance = Appearance {
        color,
        material,
        transparency: f32_property(instance, "Transparency").unwrap_or(0.0),
        local_transparency_modifier: f32_property(instance, "LocalTransparencyModifier")
            .unwrap_or(0.0),
        reflectance: f32_property(instance, "Reflectance").unwrap_or(0.0),
        cast_shadow: bool_property(instance, "CastShadow").unwrap_or(true),
        double_sided: class == "MeshPart"
            && bool_property(instance, "DoubleSided").unwrap_or(false),
    };
    let mut cframe = cframe_property(instance, "CFrame").unwrap_or(CFrame::IDENTITY);
    let surface = if class == "MeshPart" {
        surface_appearance(instance, content)
    } else {
        None
    };
    // A texture the avatar clothing compositor baked for this part wins over
    // the part's own content reference and avoids requesting that reference.
    let mut base_texture = match r15_part_texture(instance, content) {
        Some(texture) => Some(texture),
        None => texture_reference(instance, class).and_then(|asset| {
            content
                .as_mut()
                .and_then(|content| content.ensure_texture(&asset))
        }),
    };
    let mut geometry = Geometry::Primitive { shape, size };
    if class == "MeshPart"
        && let Some(mesh_ref) = effective_ref(instance, &["MeshContent", "MeshId"])
        && let Some(mesh) = content
            .as_mut()
            .and_then(|content| content.ensure_mesh_part(&mesh_ref, size))
    {
        geometry = Geometry::Mesh { mesh, size };
    }
    if let Some(special) = special_mesh_draw(instance, size, content) {
        geometry = special.geometry;
        cframe = cframe * CFrame::new(special.offset.x, special.offset.y, special.offset.z);
        if let Some(texture) = special.texture {
            base_texture = content
                .as_mut()
                .and_then(|content| content.ensure_texture(&texture));
        }
    }
    ScenePart {
        id: RenderId(instance.referent().get()),
        path: instance.get_full_name(),
        creation_order: instance.referent().get(),
        cframe,
        geometry,
        texture: base_texture,
        appearance,
        surface,
        material_maps: variants
            .variant_for(instance, material)
            .and_then(|variant| material_maps_from(&variant, content)),
        decals: {
            let mut decals = clothing_decals(instance, content);
            decals.extend(decals_for(instance, content));
            decals
        },
    }
}

/// Resolves `MaterialVariant` names against `MaterialService`.
///
/// A part's own `MaterialVariant` wins; otherwise a `MaterialService`
/// `<Material>Name` override selects the default variant for that base
/// material, matching the public Material Overrides behaviour. The variant's
/// `BaseMaterial` must match the part's material.
struct MaterialVariants {
    variants: HashMap<String, Instance>,
    overrides: HashMap<Material, String>,
}

impl MaterialVariants {
    fn new(dom: &Dom) -> Self {
        let Some(service) = dom.root().get_service("MaterialService").ok().flatten() else {
            return Self {
                variants: HashMap::new(),
                overrides: HashMap::new(),
            };
        };
        let variants = service
            .children()
            .into_iter()
            .filter(|child| child.class_name() == "MaterialVariant")
            .filter_map(|child| string_property(&child, "Name").map(|name| (name, child)))
            .collect();
        let mut overrides = HashMap::new();
        for material in Material::ALL {
            // The MaterialService `<Material>Name` overrides are serialized,
            // not scriptable; read the stored value.
            let property = format!("{}Name", material.name());
            if let Some(Variant::String(name)) = service.get_property_for_load(&property)
                && !name.is_empty()
            {
                overrides.insert(material, name);
            }
        }
        Self {
            variants,
            overrides,
        }
    }

    fn variant_for(&self, part: &Instance, material: Material) -> Option<Instance> {
        let name = string_property(part, "MaterialVariant")
            .filter(|name| !name.is_empty())
            .or_else(|| self.overrides.get(&material).cloned())?;
        let variant = self.variants.get(&name)?.clone();
        let base = enum_property(&variant, "BaseMaterial")
            .and_then(|value| Material::from_enum_value(value as u16))
            .unwrap_or(Material::Plastic);
        (base == material).then_some(variant)
    }
}

/// Loads a `MaterialVariant`'s maps.
fn material_maps_from(
    variant: &Instance,
    content: &mut Option<RefMut<'_, ContentHost>>,
) -> Option<MaterialMaps> {
    let mut map = |properties: &[&str]| {
        effective_ref(variant, properties).and_then(|asset| {
            content
                .as_mut()
                .and_then(|host| host.ensure_texture(&asset))
        })
    };
    let color = map(&["ColorMapContent", "ColorMap"]);
    let normal = map(&["NormalMapContent", "NormalMap"]);
    let roughness = map(&["RoughnessMapContent", "RoughnessMap"]);
    let metalness = map(&["MetalnessMapContent", "MetalnessMap"]);
    let emissive = map(&["EmissiveMaskContent", "EmissiveMask"]);
    if color.is_none()
        && normal.is_none()
        && roughness.is_none()
        && metalness.is_none()
        && emissive.is_none()
    {
        return None;
    }
    let default = MaterialMaps::default();
    Some(MaterialMaps {
        color,
        normal,
        roughness,
        metalness,
        emissive,
        emissive_tint: color3_property(variant, "EmissiveTint").unwrap_or(default.emissive_tint),
        emissive_strength: f32_property(variant, "EmissiveStrength")
            .unwrap_or(default.emissive_strength),
        studs_per_tile: f32_property(variant, "StudsPerTile").unwrap_or(default.studs_per_tile),
    })
}

/// The `Sky` background: the first `Sky` under `Lighting`, or the default
/// skybox when none is authored.
///
/// The default face and sprite references are the reflection defaults, so a
/// stock client still renders the official skybox from its content packages.
/// A missing image leaves that role empty; the shader then falls back to the
/// procedural colour or flat disc.
fn sky_from(dom: &Dom, content: &mut Option<RefMut<'_, ContentHost>>) -> Sky {
    let sky_instance = dom
        .root()
        .get_service("Lighting")
        .ok()
        .flatten()
        .and_then(|lighting| lighting.find_first_child_which_is_a("Sky", true));
    let default = Sky::default();
    let mut sky = Sky::new();
    let source = sky_instance.as_ref();
    let face = |properties: &[&str], fallback: &str| -> String {
        source
            .and_then(|instance| effective_ref(instance, properties))
            .unwrap_or_else(|| fallback.to_owned())
    };
    let faces = [
        (
            SkyFace::Right,
            ["SkyboxRightContent", "SkyboxRt"],
            "rbxasset://textures/sky/sky512_rt.tex",
        ),
        (
            SkyFace::Left,
            ["SkyboxLeftContent", "SkyboxLf"],
            "rbxasset://textures/sky/sky512_lf.tex",
        ),
        (
            SkyFace::Up,
            ["SkyboxUpContent", "SkyboxUp"],
            "rbxasset://textures/sky/sky512_up.tex",
        ),
        (
            SkyFace::Down,
            ["SkyboxDownContent", "SkyboxDn"],
            "rbxasset://textures/sky/sky512_dn.tex",
        ),
        (
            SkyFace::Front,
            ["SkyboxFrontContent", "SkyboxFt"],
            "rbxasset://textures/sky/sky512_ft.tex",
        ),
        (
            SkyFace::Back,
            ["SkyboxBackContent", "SkyboxBk"],
            "rbxasset://textures/sky/sky512_bk.tex",
        ),
    ];
    for (face_index, properties, fallback) in faces {
        let asset = face(&properties, fallback);
        if let Some(texture) = content
            .as_mut()
            .and_then(|host| host.load_texture_untracked(&asset))
        {
            sky.faces[face_index as usize] = Some(texture);
        }
    }
    if let Some(instance) = source {
        sky.celestial_bodies_shown = bool_property(instance, "CelestialBodiesShown")
            .unwrap_or(default.celestial_bodies_shown);
        sky.star_count = i32_property(instance, "StarCount")
            .and_then(|value| u32::try_from(value).ok())
            .unwrap_or(default.star_count);
        sky.sun_angular_size =
            f32_property(instance, "SunAngularSize").unwrap_or(default.sun_angular_size);
        sky.moon_angular_size =
            f32_property(instance, "MoonAngularSize").unwrap_or(default.moon_angular_size);
        sky.orientation =
            vector3_property(instance, "SkyboxOrientation").unwrap_or(default.orientation);
    }
    let sun = source
        .and_then(|instance| effective_ref(instance, &["SunTextureContent", "SunTextureId"]))
        .unwrap_or_else(|| "rbxasset://sky/sun.jpg".to_owned());
    if let Some(texture) = content
        .as_mut()
        .and_then(|host| host.load_texture_untracked(&sun))
    {
        sky.sun = Some(texture);
    }
    let moon = source
        .and_then(|instance| effective_ref(instance, &["MoonTextureContent", "MoonTextureId"]))
        .unwrap_or_else(|| "rbxasset://sky/moon.jpg".to_owned());
    if let Some(texture) = content
        .as_mut()
        .and_then(|host| host.load_texture_untracked(&moon))
    {
        sky.moon = Some(texture);
    }
    sky
}

/// The `Clouds` layer: the first `Clouds` whose ancestor is `Terrain`.
///
/// The dynamic-clouds guide is explicit: the object may be placed anywhere for
/// organisation or replication, but "clouds only render if you parent the
/// object under the `Terrain` class". A place without one draws no volumetric
/// clouds. `Cover` is the reflected property name; `Coverage` is accepted for
/// API revisions that use it. `Workspace.GlobalWind` advects the layer
/// horizontally and a `Clouds.Offset` (when the client exposes one) shifts
/// the pattern.
///
/// <https://create.roblox.com/docs/environment/clouds>
fn clouds_from(workspace: &Instance) -> Option<Clouds> {
    let terrain = workspace.find_first_child_which_is_a("Terrain", false)?;
    let instance = terrain.find_first_child_which_is_a("Clouds", true)?;
    let default = Clouds::default();
    let wind = vector3_property(workspace, "GlobalWind").unwrap_or(Vector3::ZERO);
    Some(Clouds {
        color: color3_property(&instance, "Color").unwrap_or(default.color),
        cover: f32_property(&instance, "Cover")
            .or_else(|| f32_property(&instance, "Coverage"))
            .unwrap_or(default.cover),
        density: f32_property(&instance, "Density").unwrap_or(default.density),
        enabled: bool_property(&instance, "Enabled").unwrap_or(default.enabled),
        wind: Vector2::new(wind.x, wind.z),
        offset: vector2_property(&instance, "Offset").unwrap_or(default.offset),
    })
}

/// The baked R15 clothing texture of one body part.
///
/// The bake runs once per character model and is cached on the model
/// referent; the signature covers the clothing atlases and the group colours,
/// so a description change rebakes. A model with no clothing produces an
/// empty map and this returns `None`.
fn r15_part_texture(
    part: &Instance,
    content: &mut Option<RefMut<'_, ContentHost>>,
) -> Option<Arc<TextureData>> {
    if !matches!(
        part.name().as_str(),
        "UpperTorso"
            | "LowerTorso"
            | "LeftUpperArm"
            | "LeftLowerArm"
            | "LeftHand"
            | "RightUpperArm"
            | "RightLowerArm"
            | "RightHand"
            | "LeftUpperLeg"
            | "LeftLowerLeg"
            | "LeftFoot"
            | "RightUpperLeg"
            | "RightLowerLeg"
            | "RightFoot"
    ) {
        return None;
    }
    let model = character_model(part)?;
    let humanoid = model.find_first_child_of_class("Humanoid")?;
    if !matches!(
        humanoid.get_property("RigType"),
        Some(Variant::Enum(value)) if value.0 == 1
    ) {
        return None;
    }
    let content = content.as_mut()?;
    let signature = crate::engine::avatar_clothing::texture_signature(&model);
    if let Some(textures) = content.cached_model_textures(model.referent(), signature) {
        return textures.get(&part.name()).cloned();
    }
    let textures = Arc::new(crate::engine::avatar_clothing::bake_model(&model, content));
    let value = textures.get(&part.name()).cloned();
    content.store_model_textures(model.referent(), signature, textures);
    value
}

/// The classic 2D clothing overlays of one R6 body part.
///
/// The character model's `Shirt`, `Pants` and `ShirtGraphic` instances are
/// 2D atlases; each block face samples one atlas rectangle. Pants draw first,
/// the shirt over them and a T-shirt last, with a small depth separation so
/// the layers survive the depth test.
fn clothing_decals(
    part: &Instance,
    content: &mut Option<RefMut<'_, ContentHost>>,
) -> Vec<rbx_render::DecalPlacement> {
    if part.class_name() != "Part" {
        return Vec::new();
    }
    if !matches!(
        part.name().as_str(),
        "Torso" | "Left Arm" | "Right Arm" | "Left Leg" | "Right Leg"
    ) {
        return Vec::new();
    }
    let Some(model) = character_model(part) else {
        return Vec::new();
    };
    let Some(humanoid) = model.find_first_child_of_class("Humanoid") else {
        return Vec::new();
    };
    if !matches!(
        humanoid.get_property("RigType"),
        Some(Variant::Enum(value)) if value.0 == 0
    ) {
        return Vec::new();
    }
    let Some(content) = content.as_mut() else {
        return Vec::new();
    };
    let mut decals = Vec::new();
    for (layer, class) in [(0usize, "Pants"), (1, "Shirt")] {
        let Some(descriptor) = model
            .children()
            .into_iter()
            .find(|child| child.class_name() == class)
        else {
            continue;
        };
        let template = effective_content_reference(
            &descriptor,
            if layer == 0 {
                &["PantsTemplateContent", "PantsTemplate"]
            } else {
                &["ShirtTemplateContent", "ShirtTemplate"]
            },
        );
        let texture = template.and_then(|template| content.ensure_texture(&template));
        decals.extend(crate::engine::avatar_clothing::r6_overlays(
            part,
            layer,
            texture,
            0.0015 * layer as f32,
        ));
    }
    if let Some(descriptor) = model
        .children()
        .into_iter()
        .find(|child| child.class_name() == "ShirtGraphic")
    {
        let template = effective_content_reference(&descriptor, &["TextureContent", "Graphic"]);
        let texture = template.and_then(|template| content.ensure_texture(&template));
        if let Some(overlay) = crate::engine::avatar_clothing::r6_tshirt_overlay(part, texture) {
            decals.push(overlay);
        }
    }
    decals
}

/// The `Model` ancestor that owns a character part.
fn character_model(part: &Instance) -> Option<Instance> {
    let mut current = part.parent();
    while let Some(instance) = current {
        if instance.class_name() == "Model" {
            return Some(instance);
        }
        current = instance.parent();
    }
    None
}

/// The decoded `SurfaceAppearance` of a `MeshPart`, when one is present.
///
/// Every non-empty map role is requested and used when it resolves; a role
/// that is empty or still loading keeps its documented default. The first
/// child in depth-first order is used, as `docs/spec/assets.md` 8.4 requires.
fn surface_appearance(
    instance: &Instance,
    content: &mut Option<RefMut<'_, ContentHost>>,
) -> Option<SurfaceMaps> {
    let surface_instance = instance
        .children()
        .into_iter()
        .find(|child| child.class_name() == "SurfaceAppearance")?;
    let default = SurfaceMaps::default();
    let mut texture = |properties: &[&str]| -> Option<std::sync::Arc<rbx_render::TextureData>> {
        let asset = effective_ref(&surface_instance, properties)?;
        content
            .as_mut()
            .and_then(|content| content.ensure_texture(&asset))
    };
    Some(SurfaceMaps {
        color: color3_property(&surface_instance, "Color").unwrap_or(default.color),
        alpha_mode: enum_property(&surface_instance, "AlphaMode")
            .and_then(SurfaceAlphaMode::from_enum_value)
            .unwrap_or(default.alpha_mode),
        emissive_tint: color3_property(&surface_instance, "EmissiveTint")
            .unwrap_or(default.emissive_tint),
        emissive_strength: f32_property(&surface_instance, "EmissiveStrength")
            .unwrap_or(default.emissive_strength),
        normal: texture(&["NormalMapContent", "NormalMap"]),
        roughness: texture(&["RoughnessMapContent", "RoughnessMap"]),
        metalness: texture(&["MetalnessMapContent", "MetalnessMap"]),
        emissive: texture(&["EmissiveMaskContent"]),
    })
}

/// The effective base texture of a part, honoring `SurfaceAppearance`.
fn texture_reference(instance: &Instance, class: &str) -> Option<String> {
    if class == "MeshPart" {
        if let Some(surface) = instance
            .children()
            .into_iter()
            .find(|child| child.class_name() == "SurfaceAppearance")
        {
            return effective_ref(&surface, &["ColorMapContent", "ColorMap"]);
        }
        effective_ref(instance, &["TextureContent", "TextureID"])
    } else if class == "SpecialMesh" {
        effective_ref(instance, &["TextureContent", "TextureId"])
    } else {
        None
    }
}

/// One `SpecialMesh` draw: the geometry, the part-local offset and, for a
/// `FileMesh`, the mesh texture that replaces the part's own texture.
struct SpecialMeshDraw {
    geometry: Geometry,
    offset: Vector3,
    texture: Option<String>,
}

/// A `SpecialMesh` child replaces the parent primitive geometry.
///
/// `docs/spec/rendering.md` 3.6.2 maps every `MeshType` to either the loaded
/// file mesh or a generated shape. `Head` and `Torso` are canonical unit
/// meshes scaled only by `Scale` (the parent's `Size` does not affect a
/// `SpecialMesh`, and the non-standard head scaling in particular must not use
/// the 2×1×1 head part); `Brick`, `Wedge` and `Sphere` scale with the parent's
/// `Size`; `Cylinder` keeps a circular cross-section. A `FileMesh` without a
/// loadable asset falls back to the parent's primitive shape and its own
/// texture is not used.
fn special_mesh_draw(
    part: &Instance,
    parent_size: Vector3,
    content: &mut Option<RefMut<'_, ContentHost>>,
) -> Option<SpecialMeshDraw> {
    let child = part
        .children()
        .into_iter()
        .find(|child| child.class_name() == "SpecialMesh")?;
    let mesh_type = enum_property(&child, "MeshType").unwrap_or(0);
    let raw_scale = vector3_property(&child, "Scale").unwrap_or(Vector3::ONE);
    let scale = Vector3::new(
        raw_scale.x.max(0.001),
        raw_scale.y.max(0.001),
        raw_scale.z.max(0.001),
    );
    let offset = vector3_property(&child, "Offset").unwrap_or(Vector3::ZERO);
    // A file mesh is used by `FileMesh` itself, and by every deprecated mesh
    // type whose `MeshId` is set and loads.
    let file_mesh = mesh_type == 5 || matches!(mesh_type, 7..=11);
    if file_mesh
        && let Some(mesh_ref) = effective_ref(&child, &["MeshContent", "MeshId"])
        && let Some(mesh) = content
            .as_mut()
            .and_then(|content| content.ensure_special_mesh(&mesh_ref, scale))
    {
        let size = mesh.bounds.size();
        return Some(SpecialMeshDraw {
            geometry: Geometry::Mesh { mesh, size },
            offset,
            texture: (mesh_type == 5)
                .then(|| effective_ref(&child, &["TextureContent", "TextureId"]))
                .flatten(),
        });
    }
    let scaled = Vector3::new(
        parent_size.x * scale.x,
        parent_size.y * scale.y,
        parent_size.z * scale.z,
    );
    // `Head` and `Torso` are canonical unit meshes scaled only by `Scale`;
    // the legacy `Prism`, `Pyramid` and `ParallelRamp` meshes scale with the
    // parent's `Size` like `Brick`, `Wedge` and `Sphere`, and the remaining
    // types are `PartShape` primitives.
    let geometry = match SpecialMeshShape::from_mesh_type(mesh_type) {
        Some(shape) => Geometry::Mesh {
            mesh: special_mesh_unit(shape),
            size: match shape {
                SpecialMeshShape::Head | SpecialMeshShape::Torso => scale,
                SpecialMeshShape::Prism
                | SpecialMeshShape::Pyramid
                | SpecialMeshShape::ParallelRamp => scaled,
            },
        },
        None => {
            let (shape, size) = match mesh_type {
                2 | 10 => (PartShape::Wedge, scaled),
                3 => (PartShape::Ball, scaled),
                4 => {
                    let diameter = scaled.y.min(scaled.z);
                    (
                        PartShape::Cylinder,
                        Vector3::new(scaled.x, diameter, diameter),
                    )
                }
                6 => (PartShape::Block, scaled),
                11 => (PartShape::CornerWedge, scaled),
                _ => return None,
            };
            Geometry::Primitive { shape, size }
        }
    };
    Some(SpecialMeshDraw {
        geometry,
        offset,
        texture: None,
    })
}

/// The first non-empty `Content` or `ContentId` alias of `instance`.
pub(crate) fn effective_content_reference(
    instance: &Instance,
    properties: &[&str],
) -> Option<String> {
    effective_ref(instance, properties)
}

/// The first non-empty `Content` or `ContentId` alias of `instance`.
fn effective_ref(instance: &Instance, properties: &[&str]) -> Option<String> {
    for property in properties {
        let Some(value) = instance.get_property(property) else {
            continue;
        };
        match value {
            Variant::Content(rbx_variant::Content::None) => continue,
            Variant::Content(rbx_variant::Content::Object(_)) => return None,
            Variant::Content(rbx_variant::Content::Uri(uri)) if uri.is_empty() => continue,
            Variant::Content(rbx_variant::Content::Uri(uri)) => return Some(uri),
            Variant::ContentId(content) if content.0.is_empty() => continue,
            Variant::ContentId(content) => return Some(content.0),
            Variant::String(text) if text.is_empty() => continue,
            Variant::String(text) => return Some(text),
            _ => continue,
        }
    }
    None
}

/// Collects decals and the direct-child lights of a part or its attachments.
fn collect_part_children(
    part: &Instance,
    scene_part: &mut ScenePart,
    lights: &mut Vec<LocalLight>,
) {
    let part_size = scene_part.geometry.size();
    let part_cframe = scene_part.cframe;
    for child in part.children() {
        let class = child.class_name();
        if class == "Attachment" {
            let attachment_cframe = attachment_cframe(part_cframe, &child);
            for light in child.children() {
                if let Some(mut local_light) = local_light_from(&light, &child, attachment_cframe) {
                    local_light.parent_size = Vector3::ZERO;
                    lights.push(local_light);
                }
            }
        } else if let Some(mut local_light) = local_light_from(&child, part, part_cframe) {
            local_light.parent_size = part_size;
            lights.push(local_light);
        }
    }
}

/// Builds a local light when `instance` has a light class.
fn local_light_from(instance: &Instance, parent: &Instance, cframe: CFrame) -> Option<LocalLight> {
    let class = instance.class_name();
    let kind = LocalLightKind::from_class_name(class)?;
    let kind = if kind == LocalLightKind::SurfacePart && parent.class_name() == "Attachment" {
        LocalLightKind::SurfaceAttachment
    } else {
        kind
    };
    let default = LocalLight::default();
    Some(LocalLight {
        id: RenderId(instance.referent().get()),
        kind,
        enabled: bool_property(instance, "Enabled").unwrap_or(true),
        brightness: f32_property(instance, "Brightness").unwrap_or(default.brightness),
        color: color3_property(instance, "Color").unwrap_or(default.color),
        shadows: bool_property(instance, "Shadows").unwrap_or(false),
        range: f32_property(instance, "Range").unwrap_or(default.range),
        angle: f32_property(instance, "Angle").unwrap_or(default.angle),
        face: enum_property(instance, "Face")
            .and_then(normal_id_from_enum)
            .unwrap_or(NormalId::Front),
        cframe,
        parent_size: Vector3::ZERO,
    })
}

/// The world CFrame of an attachment under a part.
fn attachment_cframe(part_cframe: CFrame, attachment: &Instance) -> CFrame {
    part_cframe * cframe_property(attachment, "CFrame").unwrap_or(CFrame::IDENTITY)
}

/// The decal and texture overlays that are direct children of a part.
fn decals_for(
    part: &Instance,
    content: &mut Option<RefMut<'_, ContentHost>>,
) -> Vec<DecalPlacement> {
    let mut decals = Vec::new();
    for child in part.children() {
        let class = child.class_name();
        let placement = match class {
            "Decal" => OverlayPlacement::Decal(DecalUv {
                rotation: f32_property(&child, "Rotation").unwrap_or(0.0),
                uv_scale: vector2_property(&child, "UVScale").unwrap_or(Vector2::ONE),
                uv_offset: vector2_property(&child, "UVOffset").unwrap_or(Vector2::ZERO),
            }),
            "Texture" => OverlayPlacement::Texture(TextureUv {
                rotation: f32_property(&child, "Rotation").unwrap_or(0.0),
                studs_per_tile: Vector2::new(
                    f32_property(&child, "StudsPerTileU").unwrap_or(2.0),
                    f32_property(&child, "StudsPerTileV").unwrap_or(2.0),
                ),
                offset_studs: Vector2::new(
                    f32_property(&child, "OffsetStudsU").unwrap_or(0.0),
                    f32_property(&child, "OffsetStudsV").unwrap_or(0.0),
                ),
            }),
            _ => continue,
        };
        let resample_mode = enum_property(&child, "ResampleMode")
            .map(|value| {
                if value == 1 {
                    ResampleMode::Pixelated
                } else {
                    ResampleMode::Default
                }
            })
            .unwrap_or_default();
        let texture = effective_ref(
            &child,
            &["ColorMapContent", "TextureContent", "ColorMap", "Texture"],
        )
        .and_then(|asset| {
            content
                .as_mut()
                .and_then(|content| content.ensure_texture(&asset))
        });
        // A decal on a classic `Head` `SpecialMesh` is forced onto the front
        // face and drawn at the reference head's face fraction, matching the
        // client's head-overlay rule (`docs/spec/rendering.md` 3.7.1).
        let on_head = part.children().into_iter().any(|candidate| {
            candidate.class_name() == "SpecialMesh"
                && enum_property(&candidate, "MeshType").unwrap_or(0) == 0
        });
        let (face, face_scale) = if on_head {
            (NormalId::Front, rbx_render::HEAD_FACE_SCALE)
        } else {
            (
                enum_property(&child, "Face")
                    .and_then(normal_id_from_enum)
                    .unwrap_or(NormalId::Front),
                Vector2::ONE,
            )
        };
        decals.push(DecalPlacement {
            id: RenderId(child.referent().get()),
            path: child.get_full_name(),
            creation_order: child.referent().get(),
            face,
            face_scale,
            placement,
            color: color3_property(&child, "Color3").unwrap_or(Color3::new(1.0, 1.0, 1.0)),
            transparency: f32_property(&child, "Transparency").unwrap_or(0.0),
            local_transparency_modifier: f32_property(&child, "LocalTransparencyModifier")
                .unwrap_or(0.0),
            z_index: i32_property(&child, "ZIndex").unwrap_or(1),
            resample_mode,
            texture_id: None,
            texture,
            depth_bias: 0.0,
        });
    }
    decals
}

/// Builds one `Highlight` description.
fn highlight_from(instance: &Instance) -> Highlight {
    let default = Highlight::default();
    Highlight {
        id: RenderId(instance.referent().get()),
        enabled: bool_property(instance, "Enabled").unwrap_or(default.enabled),
        fill_color: color3_property(instance, "FillColor").unwrap_or(default.fill_color),
        fill_transparency: f32_property(instance, "FillTransparency")
            .unwrap_or(default.fill_transparency),
        outline_color: color3_property(instance, "OutlineColor").unwrap_or(default.outline_color),
        outline_transparency: f32_property(instance, "OutlineTransparency")
            .unwrap_or(default.outline_transparency),
        depth_mode: match enum_property(instance, "DepthMode").unwrap_or(0) {
            1 => HighlightDepthMode::Occluded,
            _ => HighlightDepthMode::AlwaysOnTop,
        },
        line_thickness: i32_property(instance, "LineThickness")
            .map(|value| value as f32)
            .unwrap_or(default.line_thickness),
    }
}

/// Builds the `Lighting` service state, falling back to the crate defaults
/// when the service or a property is absent.
fn lighting_from(instance: Option<&Instance>) -> Lighting {
    let mut value = Lighting::default();
    let Some(instance) = instance else {
        return value;
    };
    value.ambient = color3_property(instance, "Ambient").unwrap_or(value.ambient);
    value.outdoor_ambient =
        color3_property(instance, "OutdoorAmbient").unwrap_or(value.outdoor_ambient);
    value.brightness = f32_property(instance, "Brightness").unwrap_or(value.brightness);
    value.clock_time = f32_property(instance, "ClockTime").unwrap_or(value.clock_time);
    value.geographic_latitude =
        f32_property(instance, "GeographicLatitude").unwrap_or(value.geographic_latitude);
    value.global_shadows = bool_property(instance, "GlobalShadows").unwrap_or(value.global_shadows);
    value.shadow_softness =
        f32_property(instance, "ShadowSoftness").unwrap_or(value.shadow_softness);
    value.color_shift_top =
        color3_property(instance, "ColorShift_Top").unwrap_or(value.color_shift_top);
    value.color_shift_bottom =
        color3_property(instance, "ColorShift_Bottom").unwrap_or(value.color_shift_bottom);
    value.exposure_compensation =
        f32_property(instance, "ExposureCompensation").unwrap_or(value.exposure_compensation);
    value.environment_diffuse_scale = f32_property(instance, "EnvironmentDiffuseScale")
        .unwrap_or(value.environment_diffuse_scale);
    value.environment_specular_scale = f32_property(instance, "EnvironmentSpecularScale")
        .unwrap_or(value.environment_specular_scale);
    value.ambient_occlusion_intensity = f32_property(instance, "AmbientOcclusionIntensity")
        .unwrap_or(value.ambient_occlusion_intensity);
    value.technology = enum_property(instance, "Technology")
        .and_then(|raw| u8::try_from(raw).ok())
        .and_then(Technology::from_enum_value)
        .unwrap_or(value.technology);
    value.lighting_style = enum_property(instance, "LightingStyle")
        .and_then(|raw| u8::try_from(raw).ok())
        .and_then(LightingStyle::from_enum_value)
        .unwrap_or(value.lighting_style);
    value.prioritize_lighting_quality = bool_property(instance, "PrioritizeLightingQuality")
        .unwrap_or(value.prioritize_lighting_quality);
    value.fog = Fog {
        color: color3_property(instance, "FogColor").unwrap_or(value.fog.color),
        start: f32_property(instance, "FogStart").unwrap_or(value.fog.start),
        end: f32_property(instance, "FogEnd").unwrap_or(value.fog.end),
    };
    value.atmosphere = instance
        .find_first_child_which_is_a("Atmosphere", true)
        .map(|atmosphere| atmosphere_from(&atmosphere));
    value.light_attenuation = enum_property(instance, "LightAttenuationMode")
        .and_then(|raw| u8::try_from(raw).ok())
        .and_then(LightAttenuationMode::from_enum_value)
        .unwrap_or(value.light_attenuation);
    value
}

/// Builds the atmosphere description from its instance.
fn atmosphere_from(instance: &Instance) -> Atmosphere {
    let default = Atmosphere::default();
    Atmosphere {
        color: color3_property(instance, "Color").unwrap_or(default.color),
        decay: color3_property(instance, "Decay").unwrap_or(default.decay),
        density: f32_property(instance, "Density").unwrap_or(default.density),
        offset: f32_property(instance, "Offset").unwrap_or(default.offset),
        glare: f32_property(instance, "Glare").unwrap_or(default.glare),
        haze: f32_property(instance, "Haze").unwrap_or(default.haze),
        start_distance: f32_property(instance, "StartDistance").unwrap_or(default.start_distance),
    }
}

/// Collects enabled post effects below `root` in depth-first order.
fn collect_post_effects(root: &Instance, effects: &mut Vec<PostEffect>) {
    let mut stack: Vec<Instance> = root.children().into_iter().rev().collect();
    while let Some(instance) = stack.pop() {
        if bool_property(&instance, "Enabled").unwrap_or(false)
            && let Some(effect) = post_effect_from(&instance)
        {
            effects.push(effect);
        }
        for child in instance.children().into_iter().rev() {
            stack.push(child);
        }
    }
}

/// Builds one post effect from its class and properties.
fn post_effect_from(instance: &Instance) -> Option<PostEffect> {
    Some(match instance.class_name() {
        "ColorCorrectionEffect" => {
            let default = ColorCorrection::default();
            PostEffect::ColorCorrection(ColorCorrection {
                brightness: f32_property(instance, "Brightness").unwrap_or(default.brightness),
                contrast: f32_property(instance, "Contrast").unwrap_or(default.contrast),
                saturation: f32_property(instance, "Saturation").unwrap_or(default.saturation),
                tint: color3_property(instance, "TintColor").unwrap_or(default.tint),
                lut_intensity: f32_property(instance, "ColorLutIntensity")
                    .unwrap_or(default.lut_intensity),
            })
        }
        "BloomEffect" => {
            let default = Bloom::default();
            PostEffect::Bloom(Bloom {
                threshold: f32_property(instance, "Threshold").unwrap_or(default.threshold),
                intensity: f32_property(instance, "Intensity").unwrap_or(default.intensity),
                size: f32_property(instance, "Size").unwrap_or(default.size),
            })
        }
        "BlurEffect" => PostEffect::Blur(Blur {
            size: f32_property(instance, "Size").unwrap_or(Blur::default().size),
        }),
        "SunRaysEffect" => {
            let default = SunRays::default();
            PostEffect::SunRays(SunRays {
                intensity: f32_property(instance, "Intensity").unwrap_or(default.intensity),
                spread: f32_property(instance, "Spread").unwrap_or(default.spread),
            })
        }
        "DepthOfFieldEffect" => {
            let default = DepthOfField::default();
            PostEffect::DepthOfField(DepthOfField {
                focus_distance: f32_property(instance, "FocusDistance")
                    .unwrap_or(default.focus_distance),
                in_focus_radius: f32_property(instance, "InFocusRadius")
                    .unwrap_or(default.in_focus_radius),
                near_intensity: f32_property(instance, "NearIntensity")
                    .unwrap_or(default.near_intensity),
                far_intensity: f32_property(instance, "FarIntensity")
                    .unwrap_or(default.far_intensity),
            })
        }
        "ColorGradingEffect" => PostEffect::ColorGrading(ColorGrading {
            tonemapper_preset: match enum_property(instance, "TonemapperPreset").unwrap_or(0) {
                1 => TonemapperPreset::Retro,
                _ => TonemapperPreset::Default,
            },
        }),
        _ => return None,
    })
}

/// The camera assigned to `Workspace.CurrentCamera`.
fn current_camera_instance(dom: &Dom, workspace: &Instance) -> Option<Instance> {
    let referent = match workspace.get_property("CurrentCamera")? {
        Variant::Ref(referent) => referent?,
        _ => return None,
    };
    let camera = dom.instance(referent)?;
    (camera.class_name() == "Camera").then_some(camera)
}

/// Builds a camera description, using the supplied viewport for projection.
pub(crate) fn camera_from(instance: &Instance, viewport: Viewport) -> Camera {
    let default = Camera::default();
    Camera {
        cframe: cframe_property(instance, "CFrame").unwrap_or(default.cframe),
        focus: cframe_property(instance, "Focus").unwrap_or(default.focus),
        camera_type: enum_property(instance, "CameraType")
            .and_then(|raw| u8::try_from(raw).ok())
            .and_then(CameraType::from_enum_value)
            .unwrap_or(default.camera_type),
        field_of_view: f32_property(instance, "FieldOfView").unwrap_or(default.field_of_view),
        field_of_view_mode: enum_property(instance, "FieldOfViewMode")
            .and_then(|raw| u8::try_from(raw).ok())
            .and_then(FieldOfViewMode::from_enum_value)
            .unwrap_or(default.field_of_view_mode),
        projection_type: enum_property(instance, "ProjectionType")
            .and_then(|raw| u8::try_from(raw).ok())
            .and_then(ProjectionType::from_enum_value)
            .unwrap_or(default.projection_type),
        orthographic_size: f32_property(instance, "OrthographicSize")
            .unwrap_or(default.orthographic_size),
        orthographic_mode: enum_property(instance, "OrthographicMode")
            .and_then(|raw| u8::try_from(raw).ok())
            .and_then(OrthographicMode::from_enum_value)
            .unwrap_or(default.orthographic_mode),
        near_plane_z: f32_property(instance, "NearPlaneZ").unwrap_or(default.near_plane_z),
        view_stretch: f32_property(instance, "ViewStretch").unwrap_or(default.view_stretch),
        head_locked: bool_property(instance, "HeadLocked").unwrap_or(default.head_locked),
        head_scale: f32_property(instance, "HeadScale").unwrap_or(default.head_scale),
        head_pose: None,
        viewport,
        vr_tilt_and_roll_enabled: bool_property(instance, "VRTiltAndRollEnabled")
            .unwrap_or(default.vr_tilt_and_roll_enabled),
    }
}

/// Maps a reflection `NormalId` value onto the face type.
fn normal_id_from_enum(value: u32) -> Option<NormalId> {
    Some(match value {
        0 => NormalId::Right,
        1 => NormalId::Top,
        2 => NormalId::Back,
        3 => NormalId::Left,
        4 => NormalId::Bottom,
        5 => NormalId::Front,
        _ => return None,
    })
}

pub(crate) fn f32_property(instance: &Instance, name: &str) -> Option<f32> {
    match instance.get_property(name)? {
        Variant::Float32(value) => Some(value),
        Variant::Float64(value) => Some(value as f32),
        Variant::Int32(value) => Some(value as f32),
        _ => None,
    }
}

pub(crate) fn i32_property(instance: &Instance, name: &str) -> Option<i32> {
    match instance.get_property(name)? {
        Variant::Int32(value) => Some(value),
        Variant::Int64(value) => i32::try_from(value).ok(),
        _ => None,
    }
}

pub(crate) fn bool_property(instance: &Instance, name: &str) -> Option<bool> {
    match instance.get_property(name)? {
        Variant::Bool(value) => Some(value),
        _ => None,
    }
}

pub(crate) fn enum_property(instance: &Instance, name: &str) -> Option<u32> {
    match instance.get_property(name)? {
        Variant::Enum(EnumValue(value)) => Some(value),
        _ => None,
    }
}

pub(crate) fn vector2_property(instance: &Instance, name: &str) -> Option<Vector2> {
    match instance.get_property(name)? {
        Variant::Vector2(value) => Some(value),
        _ => None,
    }
}

pub(crate) fn vector3_property(instance: &Instance, name: &str) -> Option<Vector3> {
    match instance.get_property(name)? {
        Variant::Vector3(value) => Some(value),
        _ => None,
    }
}

pub(crate) fn cframe_property(instance: &Instance, name: &str) -> Option<CFrame> {
    match instance.get_property(name)? {
        Variant::CFrame(value) => Some(value),
        _ => None,
    }
}

pub(crate) fn color3_property(instance: &Instance, name: &str) -> Option<Color3> {
    match instance.get_property(name)? {
        Variant::Color3(value) => Some(value),
        _ => None,
    }
}

pub(crate) fn brick_color_property(
    instance: &Instance,
    name: &str,
) -> Option<rbx_math::BrickColor> {
    match instance.get_property(name)? {
        Variant::BrickColor(value) => Some(value),
        _ => None,
    }
}

pub(crate) fn string_property(instance: &Instance, name: &str) -> Option<String> {
    match instance.get_property(name)? {
        Variant::String(value) => Some(value),
        _ => None,
    }
}

pub(crate) fn color_sequence_property(
    instance: &Instance,
    name: &str,
) -> Option<rbx_math::ColorSequence> {
    match instance.get_property(name)? {
        Variant::ColorSequence(value) => Some(value),
        _ => None,
    }
}

pub(crate) fn number_sequence_property(
    instance: &Instance,
    name: &str,
) -> Option<rbx_math::NumberSequence> {
    match instance.get_property(name)? {
        Variant::NumberSequence(value) => Some(value),
        _ => None,
    }
}

pub(crate) fn ref_property(instance: &Instance, name: &str) -> Option<rbx_variant::Ref> {
    match instance.get_property(name)? {
        Variant::Ref(value) => value,
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use rbx_dom::Dom;
    use rbx_variant::{EnumValue, Variant};

    use super::{MaterialVariants, clouds_from, material_maps_from, sky_from};
    use rbx_render::Material;

    fn set(instance: &rbx_dom::Instance, name: &str, value: Variant) {
        instance
            .set_property(name, value.clone())
            .or_else(|_| instance.load_property(name, value))
            .expect("property is writable");
    }

    fn variant(dom: &Dom, service: &rbx_dom::Instance, name: &str, base: u32) -> rbx_dom::Instance {
        let variant = dom
            .new_instance_with_parent("MaterialVariant", Some(service))
            .expect("variant");
        set(&variant, "Name", Variant::String(name.to_owned()));
        set(&variant, "BaseMaterial", Variant::Enum(EnumValue(base)));
        variant
    }

    #[test]
    fn material_variants_require_a_matching_base_material() {
        let dom = Dom::with_reflection();
        let root = dom.root();
        let service = root
            .get_service("MaterialService")
            .expect("service lookup")
            .expect("MaterialService");
        let brick = variant(&dom, &service, "BrickVariant", 848);
        variant(&dom, &service, "ConcreteVariant", 816);
        let workspace = root
            .get_service("Workspace")
            .expect("workspace lookup")
            .expect("Workspace");
        let part = dom
            .new_instance_with_parent("Part", Some(&workspace))
            .expect("part");
        set(&part, "Material", Variant::Enum(EnumValue(848)));
        set(
            &part,
            "MaterialVariant",
            Variant::String("BrickVariant".to_owned()),
        );
        let resolver = MaterialVariants::new(&dom);
        let selected = resolver
            .variant_for(&part, Material::Brick)
            .expect("variant");
        assert_eq!(selected.referent(), brick.referent());
        assert!(resolver.variant_for(&part, Material::Concrete).is_none());
        set(
            &part,
            "MaterialVariant",
            Variant::String("Missing".to_owned()),
        );
        assert!(resolver.variant_for(&part, Material::Brick).is_none());
    }

    #[test]
    fn material_service_name_overrides_select_the_matching_variant() {
        let dom = Dom::with_reflection();
        let root = dom.root();
        let service = root
            .get_service("MaterialService")
            .expect("service lookup")
            .expect("MaterialService");
        let custom = variant(&dom, &service, "CustomGrass", 1280);
        set(
            &service,
            "GrassName",
            Variant::String("CustomGrass".to_owned()),
        );
        let workspace = root
            .get_service("Workspace")
            .expect("workspace lookup")
            .expect("Workspace");
        let part = dom
            .new_instance_with_parent("Part", Some(&workspace))
            .expect("part");
        let resolver = MaterialVariants::new(&dom);
        let selected = resolver
            .variant_for(&part, Material::Grass)
            .expect("variant");
        assert_eq!(selected.referent(), custom.referent());
        assert!(resolver.variant_for(&part, Material::Brick).is_none());
    }

    #[test]
    fn sky_reads_the_documented_properties_and_defaults() {
        let dom = Dom::with_reflection();
        let lighting = dom
            .root()
            .get_service("Lighting")
            .expect("lighting lookup")
            .expect("Lighting");
        let sky = dom
            .new_instance_with_parent("Sky", Some(&lighting))
            .expect("sky");
        set(&sky, "StarCount", Variant::Int32(1234));
        set(&sky, "SunAngularSize", Variant::Float32(30.0));
        set(&sky, "MoonAngularSize", Variant::Float32(7.5));
        set(&sky, "CelestialBodiesShown", Variant::Bool(false));
        set(
            &sky,
            "SkyboxOrientation",
            Variant::Vector3(rbx_math::Vector3::new(10.0, 20.0, 30.0)),
        );
        let mut content = None;
        let parsed = sky_from(&dom, &mut content);
        assert_eq!(parsed.star_count, 1234);
        assert!((parsed.sun_angular_size - 30.0).abs() < 1e-6);
        assert!((parsed.moon_angular_size - 7.5).abs() < 1e-6);
        assert!(!parsed.celestial_bodies_shown);
        assert_eq!(parsed.orientation, rbx_math::Vector3::new(10.0, 20.0, 30.0));

        let empty = Dom::with_reflection();
        let mut content = None;
        let defaulted = sky_from(&empty, &mut content);
        assert_eq!(defaulted.star_count, 3000);
        assert!((defaulted.sun_angular_size - 21.0).abs() < 1e-6);
        assert!((defaulted.moon_angular_size - 11.0).abs() < 1e-6);
        assert!(defaulted.celestial_bodies_shown);
    }

    #[test]
    fn clouds_read_the_documented_properties_and_defaults() {
        let dom = Dom::with_reflection();
        let lighting = dom
            .root()
            .get_service("Lighting")
            .expect("lighting lookup")
            .expect("Lighting");
        let workspace = dom
            .root()
            .get_service("Workspace")
            .expect("workspace lookup")
            .expect("Workspace");
        set(
            &workspace,
            "GlobalWind",
            Variant::Vector3(rbx_math::Vector3::new(2.0, 3.0, 4.0)),
        );
        // The object renders only under `Terrain`; anywhere else it is inert.
        let terrain = dom.create_for_load("Terrain").expect("terrain");
        terrain
            .set_parent(Some(&workspace))
            .expect("parent terrain");
        let misplaced = dom
            .new_instance_with_parent("Clouds", Some(&lighting))
            .expect("misplaced clouds");
        set(&misplaced, "Cover", Variant::Float32(0.95));
        assert!(
            clouds_from(&workspace).is_none(),
            "a Clouds under Lighting must not render"
        );
        let clouds = dom
            .new_instance_with_parent("Clouds", Some(&terrain))
            .expect("clouds");
        set(
            &clouds,
            "Color",
            Variant::Color3(rbx_math::Color3::new(0.2, 0.4, 0.6)),
        );
        set(&clouds, "Cover", Variant::Float32(0.8));
        set(&clouds, "Density", Variant::Float32(0.3));
        set(&clouds, "Enabled", Variant::Bool(false));
        let parsed = clouds_from(&workspace).expect("clouds layer");
        assert!((parsed.color.r - 0.2).abs() < 1e-6);
        assert!((parsed.color.g - 0.4).abs() < 1e-6);
        assert!((parsed.color.b - 0.6).abs() < 1e-6);
        assert!((parsed.cover - 0.8).abs() < 1e-6);
        assert!((parsed.density - 0.3).abs() < 1e-6);
        assert!(!parsed.enabled);
        assert_eq!(parsed.wind, rbx_math::Vector2::new(2.0, 4.0));

        let empty = Dom::with_reflection();
        let workspace = empty
            .root()
            .get_service("Workspace")
            .expect("workspace lookup")
            .expect("Workspace");
        assert!(clouds_from(&workspace).is_none());
    }

    #[test]
    fn a_variant_without_maps_is_not_reported() {
        let dom = Dom::with_reflection();
        let root = dom.root();
        let service = root
            .get_service("MaterialService")
            .expect("service lookup")
            .expect("MaterialService");
        let variant = variant(&dom, &service, "Plain", 848);
        let mut content = None;
        assert!(material_maps_from(&variant, &mut content).is_none());
    }
}
