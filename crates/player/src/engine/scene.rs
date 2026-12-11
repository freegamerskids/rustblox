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

use rbx_dom::{Dom, Instance};
use rbx_math::{CFrame, Color3, NormalId, Vector2, Vector3};
use rbx_render::{
    Appearance, Atmosphere, Bloom, Blur, Camera, CameraType, ColorCorrection, ColorGrading,
    DecalPlacement, DecalUv, DepthOfField, FieldOfViewMode, Fog, FrameInput, Geometry, Highlight,
    HighlightDepthMode, HighlightTargets, LightAttenuationMode, Lighting, LightingStyle,
    LocalLight, LocalLightKind, Material, OrthographicMode, OverlayPlacement, PartShape,
    PostEffect, ProjectionType, QualityLevel, RenderId, RenderSnapshot, ResampleMode, Scene,
    ScenePart, SunRays, SurfaceAlphaMode, SurfaceMaps, Technology, TextureUv, TonemapperPreset,
    Viewport, WaterAppearance,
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
}

impl Default for SceneSettings {
    fn default() -> Self {
        Self {
            frame_index: 0,
            frame_delta: 0.0,
            viewport: Viewport::new(Vector2::new(1.0, 1.0)),
            quality: QualityLevel::AUTOMATIC,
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

    FrameInput {
        frame_index: settings.frame_index,
        frame_delta: settings.frame_delta,
        camera,
        scene,
        water: water_from(workspace.as_ref()),
        lighting: lighting_from(lighting_instance.as_ref()),
        quality: settings.quality,
        post_effects,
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
    let mut stack: Vec<Instance> = workspace.children().into_iter().rev().collect();
    while let Some(instance) = stack.pop() {
        let class = instance.class_name();
        if is_primitive_part(&class) {
            let mut part = part_from(&instance, &class, content);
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
        if is_primitive_part(&instance.class_name()) {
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
    let base_texture = texture_reference(instance, class).and_then(|asset| {
        content
            .as_mut()
            .and_then(|content| content.ensure_texture(&asset))
    });
    let mut geometry = Geometry::Primitive { shape, size };
    if class == "MeshPart"
        && let Some(mesh_ref) = effective_ref(instance, &["MeshContent", "MeshId"])
        && let Some(mesh) = content
            .as_mut()
            .and_then(|content| content.ensure_mesh_part(&mesh_ref, size))
    {
        geometry = Geometry::Mesh { mesh, size };
    }
    if let Some(special) = special_mesh_geometry(instance, content) {
        geometry = special;
        if let Some(offset) = vector3_property(instance, "Offset") {
            cframe = cframe * CFrame::new(offset.x, offset.y, offset.z);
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
        decals: decals_for(instance, content),
    }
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

/// A `FileMesh` `SpecialMesh` child replaces the parent primitive geometry.
fn special_mesh_geometry(
    part: &Instance,
    content: &mut Option<RefMut<'_, ContentHost>>,
) -> Option<Geometry> {
    for child in part.children() {
        if child.class_name() != "SpecialMesh" {
            continue;
        }
        if enum_property(&child, "MeshType").unwrap_or(0) != 5 {
            continue;
        }
        let mesh_ref = effective_ref(&child, &["MeshContent", "MeshId"])?;
        let scale = vector3_property(&child, "Scale").unwrap_or(Vector3::ONE);
        let mesh = content
            .as_mut()
            .and_then(|content| content.ensure_special_mesh(&mesh_ref, scale))?;
        let size = mesh.bounds.size();
        return Some(Geometry::Mesh { mesh, size });
    }
    None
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
    let kind = LocalLightKind::from_class_name(&class)?;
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
        let placement = match class.as_str() {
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
        decals.push(DecalPlacement {
            id: RenderId(child.referent().get()),
            path: child.get_full_name(),
            creation_order: child.referent().get(),
            face: enum_property(&child, "Face")
                .and_then(normal_id_from_enum)
                .unwrap_or(NormalId::Front),
            placement,
            color: color3_property(&child, "Color3").unwrap_or(Color3::new(1.0, 1.0, 1.0)),
            transparency: f32_property(&child, "Transparency").unwrap_or(0.0),
            local_transparency_modifier: f32_property(&child, "LocalTransparencyModifier")
                .unwrap_or(0.0),
            z_index: i32_property(&child, "ZIndex").unwrap_or(1),
            resample_mode,
            texture_id: None,
            texture,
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
    Some(match instance.class_name().as_str() {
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

pub(crate) fn udim2_property(instance: &Instance, name: &str) -> Option<rbx_math::UDim2> {
    match instance.get_property(name)? {
        Variant::UDim2(value) => Some(value),
        _ => None,
    }
}

pub(crate) fn udim_property(instance: &Instance, name: &str) -> Option<rbx_math::UDim> {
    match instance.get_property(name)? {
        Variant::UDim(value) => Some(value),
        _ => None,
    }
}

pub(crate) fn rect_property(instance: &Instance, name: &str) -> Option<rbx_math::Rect> {
    match instance.get_property(name)? {
        Variant::Rect(value) => Some(value),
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

pub(crate) fn font_property(instance: &Instance, name: &str) -> Option<rbx_variant::Font> {
    match instance.get_property(name)? {
        Variant::Font(value) => Some(value),
        _ => None,
    }
}

pub(crate) fn ref_property(instance: &Instance, name: &str) -> Option<rbx_variant::Ref> {
    match instance.get_property(name)? {
        Variant::Ref(value) => value,
        _ => None,
    }
}
