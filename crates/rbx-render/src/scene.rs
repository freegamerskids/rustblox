//! Plain scene descriptions, the render-frame hand-off and draw ordering.
//!
//! The integration maps the instance tree onto [`ScenePart`], [`LocalLight`]
//! and [`Highlight`] values and fills [`FrameInput`]; [`RenderSnapshot`] is
//! the immutable copy the renderer and a later GPU backend consume. Opaque
//! draw items come first, sorted front-to-back by view depth; transparent
//! items follow, sorted back-to-front by squared distance to the part centre.

use std::sync::Arc;

use rbx_math::{CFrame, Color3, NormalId, Vector2, Vector3};

use crate::RenderId;
use crate::camera::{Camera, Projection, Viewport};
use crate::decal::{DecalUv, TextureUv, decal_corner_uvs_scaled, face_corners, texture_st};
use crate::lighting::{Lighting, LightingSnapshot};
use crate::local_light::LocalLight;
use crate::material::Material;
use crate::material_texture::MaterialTextures;
use crate::mesh::{Bounds, MeshData, PartShape, clamp_part_size};
use crate::post::{PostEffect, PostEffectKind};
use crate::quality::{QualityLevel, ResolvedQuality};
use crate::transparency::{decal_effective_transparency, effective_transparency};

/// The maximum number of `Highlight` instances a client draws.
pub const MAX_HIGHLIGHTS: usize = 255;

/// Decoded RGBA8 pixels handed to the renderer as a texture.
///
/// The snapshot owns the pixel buffer by `Arc`, so a per-frame snapshot copies
/// only the handle. Equality compares the handle identity, not the pixels.
#[derive(Debug, Clone)]
pub struct TextureData {
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Tightly packed RGBA8 pixels, `width * height * 4` bytes.
    pub rgba: Vec<u8>,
}

impl TextureData {
    /// Builds a texture, rejecting zero dimensions and a wrong-length buffer.
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))?;
        (rgba.len() == expected).then_some(Self {
            width,
            height,
            rgba,
        })
    }
}

impl PartialEq for TextureData {
    fn eq(&self, other: &Self) -> bool {
        self.width == other.width && self.height == other.height && self.rgba == other.rgba
    }
}

/// Geometry source for a drawn part.
#[derive(Debug, Clone, PartialEq)]
pub enum Geometry {
    /// A primitive generated from a [`PartShape`] and size.
    Primitive {
        /// Primitive shape.
        shape: PartShape,
        /// Part size in studs.
        size: Vector3,
    },
    /// An imported mesh with its bind-pose bounds normalised to a unit box.
    ///
    /// The renderer maps the normalised mesh linearly onto `size`, so
    /// non-uniform sizes stretch it.
    Mesh {
        /// Mesh data in normalised local coordinates.
        mesh: Arc<MeshData>,
        /// Part size in studs.
        size: Vector3,
    },
}

impl Default for Geometry {
    fn default() -> Self {
        Self::Primitive {
            shape: PartShape::Block,
            size: Vector3::new(4.0, 1.0, 2.0),
        }
    }
}

impl Geometry {
    /// The local-space bounds, centred on the part origin.
    pub fn local_bounds(&self) -> Bounds {
        let size = match self {
            Self::Primitive { size, .. } | Self::Mesh { size, .. } => clamp_part_size(*size),
        };
        Bounds::from_center_size(Vector3::ZERO, size)
    }

    /// The part size used for bounds and decal faces.
    pub fn size(&self) -> Vector3 {
        match self {
            Self::Primitive { size, .. } | Self::Mesh { size, .. } => clamp_part_size(*size),
        }
    }

    /// The primitive shape, when this geometry is a primitive.
    pub fn shape(&self) -> Option<PartShape> {
        match self {
            Self::Primitive { shape, .. } => Some(*shape),
            Self::Mesh { .. } => None,
        }
    }
}

/// One face of a `Sky` cubemap, in WebGPU cube-layer order.
///
/// WebGPU samples cubemaps by a direction and expects the six layers in
/// `+X, -X, +Y, -Y, +Z, -Z` order; the `Sky` properties use the documented
/// front/back/right/left/up/down names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SkyFace {
    /// `SkyboxRightContent` / `SkyboxRt`, local `+X`.
    Right = 0,
    /// `SkyboxLeftContent` / `SkyboxLf`, local `-X`.
    Left = 1,
    /// `SkyboxUpContent` / `SkyboxUp`, local `+Y`.
    Up = 2,
    /// `SkyboxDownContent` / `SkyboxDn`, local `-Y`.
    Down = 3,
    /// `SkyboxBackContent` / `SkyboxBk`, local `+Z`.
    Back = 4,
    /// `SkyboxFrontContent` / `SkyboxFt`, local `-Z`.
    Front = 5,
}

/// A `Sky` instance's render description.
///
/// The integration loads the six face images and the optional sun and moon
/// sprites; the renderer draws them as a cubemap at infinity. Missing faces
/// fall back to the procedural sky.
#[derive(Debug, Clone, PartialEq)]
pub struct Sky {
    /// Six faces in [`SkyFace`] order; `None` for a missing or unreadable face.
    pub faces: [Option<Arc<TextureData>>; 6],
    /// Sun sprite texture.
    pub sun: Option<Arc<TextureData>>,
    /// Moon sprite texture.
    pub moon: Option<Arc<TextureData>>,
    /// Whether the sun, moon and stars are drawn.
    pub celestial_bodies_shown: bool,
    /// Number of stars to distribute over the sphere.
    pub star_count: u32,
    /// Angular diameter of the sun sprite in degrees.
    pub sun_angular_size: f32,
    /// Angular diameter of the moon sprite in degrees.
    pub moon_angular_size: f32,
    /// `SkyboxOrientation` in degrees, applied in `XYZ` Euler order.
    pub orientation: Vector3,
}

impl Default for Sky {
    fn default() -> Self {
        Self::new()
    }
}

impl Sky {
    /// The reflection defaults, with no images loaded.
    pub fn new() -> Self {
        Self {
            faces: Default::default(),
            sun: None,
            moon: None,
            celestial_bodies_shown: true,
            star_count: 3000,
            sun_angular_size: 21.0,
            moon_angular_size: 11.0,
            orientation: Vector3::ZERO,
        }
    }

    /// Whether every face image is present, so the cubemap can be drawn.
    pub fn has_faces(&self) -> bool {
        self.faces.iter().all(Option::is_some)
    }

    /// The values with their documented ranges applied.
    pub fn clamped(mut self) -> Self {
        self.star_count = self.star_count.min(100_000);
        self.sun_angular_size = crate::finite_clamp(self.sun_angular_size, 0.0, 180.0, 21.0);
        self.moon_angular_size = crate::finite_clamp(self.moon_angular_size, 0.0, 180.0, 11.0);
        let orientation = self.orientation;
        self.orientation = Vector3::new(
            crate::finite_or(orientation.x, 0.0),
            crate::finite_or(orientation.y, 0.0),
            crate::finite_or(orientation.z, 0.0),
        );
        self
    }
}

/// A `Clouds` instance's render description.
///
/// The reflection defaults are `Color = (1, 1, 1)`, `Cover = 0.5`,
/// `Density = 0.7` and `Enabled = true`. The renderer draws a volumetric
/// cloud layer only when a `Clouds` instance provides this description and
/// `enabled` is set, so a place without one keeps its previous sky.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Clouds {
    /// Cloud tint (`Color`), authored gamma-2 encoded like other colours.
    pub color: Color3,
    /// Coverage threshold in `[0, 1]` (`Cover`); higher covers more sky.
    pub cover: f32,
    /// Extinction scale in `[0, 1]` (`Density`).
    pub density: f32,
    /// Whether the pass runs (`Enabled`). `false` reproduces the cloudless
    /// image exactly.
    pub enabled: bool,
    /// Horizontal wind in studs per second, from `Workspace.GlobalWind`.
    pub wind: Vector2,
    /// Advection offset in studs, from a `Clouds.Offset` when the client
    /// exposes one; otherwise zero.
    pub offset: Vector2,
}

impl Default for Clouds {
    fn default() -> Self {
        Self {
            color: Color3::new(1.0, 1.0, 1.0),
            cover: 0.5,
            density: 0.7,
            enabled: true,
            wind: Vector2::ZERO,
            offset: Vector2::ZERO,
        }
    }
}

impl Clouds {
    /// The values with their documented ranges applied.
    pub fn clamped(mut self) -> Self {
        self.color = Color3::new(
            crate::finite_clamp(self.color.r, 0.0, 1.0, 1.0),
            crate::finite_clamp(self.color.g, 0.0, 1.0, 1.0),
            crate::finite_clamp(self.color.b, 0.0, 1.0, 1.0),
        );
        self.cover = crate::finite_clamp(self.cover, 0.0, 1.0, 0.5);
        self.density = crate::finite_clamp(self.density, 0.0, 1.0, 0.7);
        self.wind = Vector2::new(
            crate::finite_or(self.wind.x, 0.0),
            crate::finite_or(self.wind.y, 0.0),
        );
        self.offset = Vector2::new(
            crate::finite_or(self.offset.x, 0.0),
            crate::finite_or(self.offset.y, 0.0),
        );
        self
    }
}

/// The runtime maps of a `MaterialVariant` applied to a part.
///
/// The part colour still tints the colour map; the maps replace the built-in
/// material's generated appearance. `studs_per_tile` is the variant's
/// `StudsPerTile` (default `10`).
#[derive(Debug, Clone, PartialEq)]
pub struct MaterialMaps {
    /// Gamma-2-encoded colour map.
    pub color: Option<Arc<TextureData>>,
    /// Tangent-space normal map.
    pub normal: Option<Arc<TextureData>>,
    /// Roughness map, green channel.
    pub roughness: Option<Arc<TextureData>>,
    /// Metalness map, blue channel.
    pub metalness: Option<Arc<TextureData>>,
    /// Emissive mask.
    pub emissive: Option<Arc<TextureData>>,
    /// Emissive tint.
    pub emissive_tint: Color3,
    /// Emissive tint strength.
    pub emissive_strength: f32,
    /// World studs covered by one texture tile.
    pub studs_per_tile: f32,
}

impl Default for MaterialMaps {
    fn default() -> Self {
        Self {
            color: None,
            normal: None,
            roughness: None,
            metalness: None,
            emissive: None,
            emissive_tint: Color3::new(1.0, 1.0, 1.0),
            emissive_strength: 1.0,
            studs_per_tile: 10.0,
        }
    }
}

impl MaterialMaps {
    /// The values with their documented ranges applied.
    pub fn clamped(self) -> Self {
        Self {
            emissive_tint: Color3::new(
                crate::finite_clamp(self.emissive_tint.r, 0.0, 1.0, 1.0),
                crate::finite_clamp(self.emissive_tint.g, 0.0, 1.0, 1.0),
                crate::finite_clamp(self.emissive_tint.b, 0.0, 1.0, 1.0),
            ),
            emissive_strength: crate::finite_or(self.emissive_strength, 1.0).max(0.0),
            studs_per_tile: crate::finite_clamp(self.studs_per_tile, 0.05, 1000.0, 10.0),
            ..self
        }
    }
}

/// The appearance properties that affect drawing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Appearance {
    /// Linear albedo tint.
    pub color: Color3,
    /// Visual material category.
    pub material: Material,
    /// Visual transparency in `[0, 1]`.
    pub transparency: f32,
    /// Client-only local transparency multiplier.
    pub local_transparency_modifier: f32,
    /// Environment reflection strength in `[0, 1]`.
    pub reflectance: f32,
    /// Whether the part is a shadow caster.
    pub cast_shadow: bool,
    /// Whether back faces are drawn.
    pub double_sided: bool,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            color: Color3::new(0.639, 0.635, 0.647),
            material: Material::Plastic,
            transparency: 0.0,
            local_transparency_modifier: 0.0,
            reflectance: 0.0,
            cast_shadow: true,
            double_sided: false,
        }
    }
}

impl Appearance {
    /// The effective transparency for drawing, including the material floor.
    ///
    /// `Glass` is never more opaque than `0.5` and `ForceField` never more
    /// opaque than `0.65`; both still become invisible at transparency `1`.
    pub fn effective_transparency(self) -> f32 {
        let base = effective_transparency(self.transparency, self.local_transparency_modifier);
        base.max(self.material.transparency_floor())
    }

    /// Clamped reflectance.
    pub fn reflectance_value(self) -> f32 {
        crate::finite_clamp(self.reflectance, 0.0, 1.0, 0.0)
    }

    /// Whether the part casts a shadow on the current tier.
    pub fn casts_shadow(self) -> bool {
        self.cast_shadow && self.material.casts_shadow()
    }
}

/// How a decal or texture image is filtered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ResampleMode {
    /// Bilinear filtering.
    #[default]
    Default,
    /// Nearest-neighbour sampling.
    Pixelated,
}

/// How the colour map's alpha is used by a `SurfaceAppearance`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SurfaceAlphaMode {
    /// Alpha is ignored and the surface is opaque; `Transparency` controls
    /// blending.
    #[default]
    Overlay,
    /// Alpha is opacity. At surface transparency below `0.02` it is an alpha
    /// test with a `0.5` threshold; above that the surface blends.
    Transparency,
    /// Alpha is ignored for opacity and instead scales the surface colour.
    TintMask,
    /// Alpha is ignored and the surface is fully opaque.
    Opaque,
}

impl SurfaceAlphaMode {
    /// Maps the reflection `SurfaceAppearance.AlphaMode` enum value.
    pub const fn from_enum_value(value: u32) -> Option<Self> {
        match value {
            0 => Some(Self::Overlay),
            1 => Some(Self::Transparency),
            2 => Some(Self::TintMask),
            3 => Some(Self::Opaque),
            _ => None,
        }
    }

    /// The reflection enum value.
    pub const fn enum_value(self) -> u32 {
        match self {
            Self::Overlay => 0,
            Self::Transparency => 1,
            Self::TintMask => 2,
            Self::Opaque => 3,
        }
    }
}

/// The decoded PBR maps and parameters of a `SurfaceAppearance`.
///
/// The colour map replaces [`crate::scene::ScenePart::texture`]; the other
/// roles default to the material values when the handle is `None`. Map
/// channel conventions follow `docs/spec/rendering.md` §3.7.4.
#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceMaps {
    /// Tint multiplied into the colour map.
    pub color: Color3,
    /// Alpha handling mode.
    pub alpha_mode: SurfaceAlphaMode,
    /// Emissive tint.
    pub emissive_tint: Color3,
    /// Emissive mask multiplier.
    pub emissive_strength: f32,
    /// Tangent-space normal map.
    pub normal: Option<Arc<TextureData>>,
    /// Roughness map, green channel.
    pub roughness: Option<Arc<TextureData>>,
    /// Metalness map, blue channel.
    pub metalness: Option<Arc<TextureData>>,
    /// Emissive mask.
    pub emissive: Option<Arc<TextureData>>,
}

impl Default for SurfaceMaps {
    fn default() -> Self {
        Self {
            color: Color3::new(1.0, 1.0, 1.0),
            alpha_mode: SurfaceAlphaMode::Overlay,
            emissive_tint: Color3::new(1.0, 1.0, 1.0),
            emissive_strength: 1.0,
            normal: None,
            roughness: None,
            metalness: None,
            emissive: None,
        }
    }
}

impl SurfaceMaps {
    /// Clamps the numeric range and replaces non-finite values with defaults.
    pub fn clamped(self) -> Self {
        Self {
            color: Color3::new(
                crate::finite_clamp(self.color.r, 0.0, 1.0, 1.0),
                crate::finite_clamp(self.color.g, 0.0, 1.0, 1.0),
                crate::finite_clamp(self.color.b, 0.0, 1.0, 1.0),
            ),
            emissive_tint: Color3::new(
                crate::finite_clamp(self.emissive_tint.r, 0.0, 1.0, 1.0),
                crate::finite_clamp(self.emissive_tint.g, 0.0, 1.0, 1.0),
                crate::finite_clamp(self.emissive_tint.b, 0.0, 1.0, 1.0),
            ),
            emissive_strength: crate::finite_or(self.emissive_strength, 1.0).max(0.0),
            ..self
        }
    }

    /// Whether the colour map's alpha blends the surface at `transparency`.
    pub fn blends_alpha(&self, transparency: f32) -> bool {
        self.alpha_mode == SurfaceAlphaMode::Transparency && transparency >= 0.02
    }
}

/// The placement rule for an overlay.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OverlayPlacement {
    /// A `Decal`: stretches to the face and clamps outside `[0, 1]`.
    Decal(DecalUv),
    /// A `Texture`: repeats in studs.
    Texture(TextureUv),
}

impl Default for OverlayPlacement {
    fn default() -> Self {
        Self::Decal(DecalUv::default())
    }
}

/// A `Decal` or `Texture` child of a part.
#[derive(Debug, Clone, PartialEq)]
pub struct DecalPlacement {
    /// Stable instance id.
    pub id: RenderId,
    /// Full instance path, used for deterministic ordering.
    pub path: String,
    /// Creation order, the final deterministic tie-break.
    pub creation_order: u64,
    /// Parent face.
    pub face: NormalId,
    /// Decal stretch or texture repeat placement.
    pub placement: OverlayPlacement,
    /// The drawn sub-rectangle of the parent face, as a fraction of its width
    /// and height about the face centre. `(1, 1)` is the whole face.
    pub face_scale: Vector2,
    /// Multiplicative albedo tint.
    pub color: Color3,
    /// The overlay's own transparency in `[0, 1]`.
    pub transparency: f32,
    /// The overlay's client-only local transparency multiplier.
    pub local_transparency_modifier: f32,
    /// Ordering among overlays on the same face; lower draws first.
    pub z_index: i32,
    /// Filtering mode.
    pub resample_mode: ResampleMode,
    /// Host asset key for the albedo image, if any.
    pub texture_id: Option<u64>,
    /// Decoded albedo pixels, when the host resolved them.
    pub texture: Option<Arc<TextureData>>,
    /// Extra offset along the face normal, in studs.
    ///
    /// Engine-generated overlays that share a face (the two classic clothing
    /// layers) need a stable depth separation; a script `Decal` keeps zero.
    pub depth_bias: f32,
}

impl Default for DecalPlacement {
    fn default() -> Self {
        Self {
            id: RenderId::default(),
            path: String::new(),
            creation_order: 0,
            face: NormalId::Front,
            placement: OverlayPlacement::default(),
            face_scale: Vector2::ONE,
            color: Color3::new(1.0, 1.0, 1.0),
            transparency: 0.0,
            local_transparency_modifier: 0.0,
            z_index: 1,
            resample_mode: ResampleMode::Default,
            texture_id: None,
            texture: None,
            depth_bias: 0.0,
        }
    }
}

impl DecalPlacement {
    /// The overlay's effective transparency, including the parent part's
    /// local modifier but not its visual transparency.
    pub fn effective_transparency(&self, parent_local_transparency_modifier: f32) -> f32 {
        decal_effective_transparency(
            self.transparency,
            self.local_transparency_modifier,
            parent_local_transparency_modifier,
        )
    }

    /// The four face-corner sampling coordinates for this overlay.
    pub fn corner_uvs(&self, part_size: Vector3) -> [Vector2; 4] {
        match self.placement {
            OverlayPlacement::Decal(params) => {
                decal_corner_uvs_scaled(self.face, part_size, self.face_scale, params)
            }
            OverlayPlacement::Texture(params) => {
                let size = Vector3::new(
                    part_size.x * self.face_scale.x,
                    part_size.y * self.face_scale.y,
                    part_size.z,
                );
                face_corners(self.face, size)
                    .map(|corner| texture_st(self.face, size, corner, params))
            }
        }
    }
}

/// A drawn part description supplied by the integration.
#[derive(Debug, Clone, PartialEq)]
pub struct ScenePart {
    /// Stable instance id.
    pub id: RenderId,
    /// Full instance path, used for deterministic ordering.
    pub path: String,
    /// Creation order, the final deterministic tie-break.
    pub creation_order: u64,
    /// Part local-to-world transform.
    pub cframe: CFrame,
    /// Primitive or imported-mesh geometry.
    pub geometry: Geometry,
    /// Base albedo texture sampled with the mesh UVs, if any.
    pub texture: Option<Arc<TextureData>>,
    /// Colour, material and transparency.
    pub appearance: Appearance,
    /// A child `SurfaceAppearance`'s PBR maps, when present.
    pub surface: Option<SurfaceMaps>,
    /// A `MaterialVariant`'s maps, when one is applied.
    pub material_maps: Option<MaterialMaps>,
    /// Child decals and textures.
    pub decals: Vec<DecalPlacement>,
}

impl Default for ScenePart {
    fn default() -> Self {
        Self {
            id: RenderId::default(),
            path: String::new(),
            creation_order: 0,
            cframe: CFrame::IDENTITY,
            geometry: Geometry::default(),
            texture: None,
            appearance: Appearance::default(),
            surface: None,
            material_maps: None,
            decals: Vec::new(),
        }
    }
}

impl ScenePart {
    /// A part with the given identity, path, transform and geometry.
    pub fn new(id: RenderId, path: impl Into<String>, cframe: CFrame, geometry: Geometry) -> Self {
        Self {
            id,
            path: path.into(),
            cframe,
            geometry,
            ..Self::default()
        }
    }
}

/// A `Highlight` overlay description.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Highlight {
    /// Stable instance id.
    pub id: RenderId,
    /// Whether the highlight draws. Disabled highlights still consume a slot.
    pub enabled: bool,
    /// Interior colour.
    pub fill_color: Color3,
    /// Interior transparency in `[0, 1]`.
    pub fill_transparency: f32,
    /// Outline colour.
    pub outline_color: Color3,
    /// Outline transparency in `[0, 1]`.
    pub outline_transparency: f32,
    /// Depth-testing mode.
    pub depth_mode: HighlightDepthMode,
    /// Outline width in pixels, clamped to `[1, 16]`.
    pub line_thickness: f32,
}

impl Default for Highlight {
    fn default() -> Self {
        Self {
            id: RenderId::default(),
            enabled: true,
            fill_color: Color3::new(1.0, 0.0, 0.0),
            fill_transparency: 0.5,
            outline_color: Color3::new(1.0, 1.0, 1.0),
            outline_transparency: 0.0,
            depth_mode: HighlightDepthMode::AlwaysOnTop,
            line_thickness: 1.0,
        }
    }
}

impl Highlight {
    /// The highlight with its numeric ranges clamped.
    pub fn clamped(self) -> Self {
        Self {
            fill_transparency: crate::finite_clamp(self.fill_transparency, 0.0, 1.0, 0.5),
            outline_transparency: crate::finite_clamp(self.outline_transparency, 0.0, 1.0, 0.0),
            line_thickness: crate::finite_clamp(self.line_thickness, 1.0, 16.0, 1.0),
            ..self
        }
    }
}

/// Whether a highlight ignores scene depth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum HighlightDepthMode {
    /// Drawn after all scene geometry with depth testing disabled.
    #[default]
    AlwaysOnTop,
    /// Hidden by nearer geometry.
    Occluded,
}

/// The drawn parts a `Highlight` covers, in depth-first order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HighlightTargets {
    /// The highlight instance id this list belongs to.
    pub highlight: RenderId,
    /// Draw-item ids of every `BasePart` descendant of the target.
    pub targets: Vec<RenderId>,
}

/// The water appearance values that affect the terrain water pass.
///
/// `transparency` reaches the renderer through each [`TerrainDraw::opacity`];
/// the remaining values shape the surface here.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaterAppearance {
    /// Environment reflection strength in `[0, 1]`.
    pub reflectance: f32,
    /// Peak wave displacement in studs, `[0, 1]`.
    pub wave_size: f32,
    /// Wave cycles per minute, `[0, 100]`.
    pub wave_speed: f32,
}

impl Default for WaterAppearance {
    fn default() -> Self {
        Self {
            reflectance: 1.0,
            wave_size: 0.15,
            wave_speed: 10.0,
        }
    }
}

impl WaterAppearance {
    /// The values with their documented ranges applied.
    pub fn clamped(self) -> Self {
        Self {
            reflectance: crate::finite_clamp(self.reflectance, 0.0, 1.0, 1.0),
            wave_size: crate::finite_clamp(self.wave_size, 0.0, 1.0, 0.15),
            wave_speed: crate::finite_clamp(self.wave_speed, 0.0, 100.0, 10.0),
        }
    }
}

/// Terrain decoration: the animated grass blades on `Grass` and `LeafyGrass`
/// terrain cells.
///
/// `Terrain.Decoration` gates the blades, `Terrain.GrassLength` scales their
/// height and `Workspace.GlobalWind` supplies the wind direction and speed.
/// The blade placement, radius and wind model live in the crate's grass
/// module (`grass.rs`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerrainDecoration {
    /// Whether grass blades render at all.
    pub enabled: bool,
    /// Blade length multiplier in `0.1..=1`.
    pub grass_length: f32,
    /// `Workspace.GlobalWind`, in studs per second. Zero keeps the default
    /// breeze.
    pub wind: Vector3,
}

impl Default for TerrainDecoration {
    fn default() -> Self {
        Self {
            enabled: false,
            grass_length: 0.7,
            wind: Vector3::ZERO,
        }
    }
}

impl TerrainDecoration {
    /// The values with their documented ranges applied.
    pub fn clamped(self) -> Self {
        Self {
            enabled: self.enabled,
            grass_length: crate::finite_clamp(self.grass_length, 0.1, 1.0, 0.7),
            wind: if self.wind.x.is_finite() && self.wind.y.is_finite() && self.wind.z.is_finite() {
                self.wind
            } else {
                Vector3::ZERO
            },
        }
    }
}

/// The wavelength of the rustblox-only terrain wave model, in studs.
pub const WATER_WAVELENGTH: f32 = 32.0;

/// The visual water-surface displacement of the rustblox wave model.
///
/// This is `WaterWaveSize * sin(2π * (WaterWaveSpeed / 60) * t + (x + z) / 32)`
/// from `docs/spec/terrain.md` §3.8.1. It never moves the query, collision or
/// buoyancy surface. The returned value is bounded by the clamped wave size.
pub fn water_wave_height(wave_size: f32, wave_speed: f32, x: f32, z: f32, time: f32) -> f32 {
    let size = crate::finite_clamp(wave_size, 0.0, 1.0, 0.0);
    let speed = crate::finite_clamp(wave_speed, 0.0, 100.0, 0.0);
    let time = crate::finite_or(time, 0.0);
    let phase = std::f32::consts::TAU * (speed / 60.0) * time + (x + z) / WATER_WAVELENGTH;
    size * phase.sin()
}

/// One vertex of a terrain chunk mesh.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerrainVertex {
    /// World-space position.
    pub position: Vector3,
    /// Outward unit normal.
    pub normal: Vector3,
    /// The material colour from the terrain palette, in the engine's linear
    /// colour space.
    pub color: Color3,
    /// Terrain material of the surface, selecting its texture tile.
    pub material: Material,
}

/// The vertices and triangles of one terrain chunk.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TerrainMeshData {
    /// The vertices.
    pub vertices: Vec<TerrainVertex>,
    /// Triangle indices into `vertices`.
    pub indices: Vec<u32>,
}

impl TerrainMeshData {
    /// Whether the mesh has no triangles.
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }
}

/// One terrain chunk draw item.
///
/// The integration shares the mesh allocation with its chunk cache; a mesh is
/// only rebuilt after an edit, and the GPU cache keys it by allocation.
#[derive(Debug, Clone)]
pub struct TerrainDraw {
    /// Stable chunk key.
    pub key: u64,
    /// The mesh vertices and triangles.
    pub mesh: Arc<TerrainMeshData>,
    /// Whether this is the water surface rather than the solid surface.
    pub water: bool,
    /// The water surface opacity (`1 - WaterTransparency`), ignored for the
    /// solid surface.
    pub opacity: f32,
    /// World-space bounds.
    pub bounds: Bounds,
}

/// The drawable scene supplied by the integration.
#[derive(Debug, Clone, Default)]
pub struct Scene {
    /// Parts in the order the integration walked them; sorting is internal.
    pub parts: Vec<ScenePart>,
    /// Terrain chunk meshes.
    pub terrain: Vec<TerrainDraw>,
    /// Valid local lights.
    pub lights: Vec<LocalLight>,
    /// Highlights in depth-first order; the first [`MAX_HIGHLIGHTS`] consume
    /// slots even when disabled.
    pub highlights: Vec<Highlight>,
    /// Drawn-part ids for every highlight, in the same order as
    /// [`Self::highlights`].
    pub highlight_targets: Vec<HighlightTargets>,
    /// Particle billboards and beam/trail ribbon geometry from the effects
    /// phase.
    pub effects: Vec<crate::effects::EffectDraw>,
    /// The first `Sky` under `Lighting`, when one exists.
    pub sky: Option<Sky>,
    /// The first `Clouds` under `Lighting`, when one exists.
    pub clouds: Option<Clouds>,
    /// Material texture atlases for this frame.
    pub materials: Option<Arc<MaterialTextures>>,
}

/// One decal or texture ready for drawing.
#[derive(Debug, Clone)]
pub struct DecalDraw {
    /// Stable instance id.
    pub id: RenderId,
    /// Full instance path.
    pub path: String,
    /// Creation order.
    pub creation_order: u64,
    /// Parent face.
    pub face: NormalId,
    /// The drawn sub-rectangle of the parent face, as a fraction of its width
    /// and height about the face centre.
    pub face_scale: Vector2,
    /// Placement parameters.
    pub placement: OverlayPlacement,
    /// Albedo tint.
    pub color: Color3,
    /// Ordering among decals on the same face.
    pub z_index: i32,
    /// Filtering mode.
    pub resample_mode: ResampleMode,
    /// Host asset key for the albedo image.
    pub texture_id: Option<u64>,
    /// Decoded albedo pixels, when the host resolved them.
    pub texture: Option<Arc<TextureData>>,
    /// Face-corner sampling coordinates.
    pub uvs: [Vector2; 4],
    /// Effective transparency after the local-modifier combination.
    pub effective_transparency: f32,
    /// Opacity `1 - effective_transparency`.
    pub alpha: f32,
    /// Extra offset along the face normal, in studs.
    pub depth_bias: f32,
}

/// One part surface and its overlays in a sorted pass.
#[derive(Debug, Clone)]
pub struct DrawItem {
    /// Stable instance id.
    pub id: RenderId,
    /// Full instance path.
    pub path: String,
    /// Creation order.
    pub creation_order: u64,
    /// Part local-to-world transform.
    pub cframe: CFrame,
    /// Geometry source.
    pub geometry: Geometry,
    /// Base albedo texture sampled with the mesh UVs.
    pub texture: Option<Arc<TextureData>>,
    /// Appearance properties.
    pub appearance: Appearance,
    /// `SurfaceAppearance` PBR maps, when the part has one.
    pub surface: Option<SurfaceMaps>,
    /// `MaterialVariant` maps, when one is applied.
    pub material_maps: Option<MaterialMaps>,
    /// Whether the part surface itself is visible. A fully transparent part
    /// with visible decals keeps an item with this flag false.
    pub surface_visible: bool,
    /// Surface effective transparency.
    pub effective_transparency: f32,
    /// World-space axis-aligned bounds.
    pub bounds: Bounds,
    /// View-space depth of the bounds centre, used for opaque ordering.
    pub sort_depth: f32,
    /// Squared distance from the camera to the bounds centre, used for
    /// transparent ordering.
    pub sort_distance_squared: f32,
    /// Decals in ascending `ZIndex` order.
    pub decals: Vec<DecalDraw>,
}

impl DrawItem {
    /// The world-space centre of the bounds.
    pub fn center(&self) -> Vector3 {
        self.bounds.center()
    }

    /// Whether the item belongs in the transparent pass.
    pub fn is_transparent(&self) -> bool {
        if self.surface_visible {
            self.effective_transparency > 0.0
        } else {
            self.decals.iter().any(|decal| decal.alpha < 1.0)
        }
    }
}

/// Everything the scheduler hands the renderer for one frame.
#[derive(Debug, Clone)]
pub struct FrameInput {
    /// Monotonic client render counter.
    pub frame_index: u64,
    /// Wall-clock inter-frame duration in seconds.
    pub frame_delta: f32,
    /// The current camera, or `None` for no render.
    pub camera: Option<Camera>,
    /// Drawable scene.
    pub scene: Scene,
    /// Terrain water shading and wave values.
    pub water: WaterAppearance,
    /// Terrain decoration (animated grass) settings.
    pub decoration: TerrainDecoration,
    /// Lighting state.
    pub lighting: Lighting,
    /// Quality level; `Automatic` resolves to `10`.
    pub quality: QualityLevel,
    /// Enabled post effects in depth-first order, `Lighting` descendants
    /// first and then camera descendants.
    pub post_effects: Vec<PostEffect>,
    /// Light-grid and froxel-cluster settings for this frame.
    pub light_grid: crate::light_grid::LightGridSettings,
}

impl Default for FrameInput {
    fn default() -> Self {
        Self {
            frame_index: 0,
            frame_delta: 0.0,
            camera: None,
            scene: Scene::default(),
            water: WaterAppearance::default(),
            decoration: TerrainDecoration::default(),
            lighting: Lighting::default(),
            quality: QualityLevel::AUTOMATIC,
            post_effects: Vec::new(),
            light_grid: crate::light_grid::LightGridSettings::default(),
        }
    }
}

impl FrameInput {
    /// Builds the immutable snapshot, or `None` when the camera is missing.
    pub fn build(&self) -> Option<RenderSnapshot> {
        let camera = self.camera?;
        let render_cframe = camera.render_cframe();
        let projection = camera.projection();
        let resolved = crate::quality::resolve(self.quality, self.lighting.technology);
        let lighting = self.lighting.snapshot(self.quality);
        let camera_position = render_cframe.position();
        let mut opaque = Vec::new();
        let mut transparent = Vec::new();
        for part in &self.scene.parts {
            let surface_transparency = part.appearance.effective_transparency();
            let surface_visible = surface_transparency < 1.0;
            let mut decals: Vec<DecalDraw> = part
                .decals
                .iter()
                .filter_map(|decal| {
                    let transparency =
                        decal.effective_transparency(part.appearance.local_transparency_modifier);
                    if transparency >= 1.0 {
                        return None;
                    }
                    Some(DecalDraw {
                        id: decal.id,
                        path: decal.path.clone(),
                        creation_order: decal.creation_order,
                        face: decal.face,
                        face_scale: decal.face_scale,
                        placement: decal.placement,
                        color: decal.color,
                        z_index: decal.z_index,
                        resample_mode: decal.resample_mode,
                        texture_id: decal.texture_id,
                        texture: decal.texture.clone(),
                        uvs: decal.corner_uvs(part.geometry.size()),
                        effective_transparency: transparency,
                        alpha: 1.0 - transparency,
                        depth_bias: decal.depth_bias,
                    })
                })
                .collect();
            decals.sort_by(|left, right| {
                left.z_index
                    .cmp(&right.z_index)
                    .then_with(|| left.path.cmp(&right.path))
                    .then_with(|| left.creation_order.cmp(&right.creation_order))
            });
            if !surface_visible && decals.is_empty() {
                continue;
            }
            let bounds = part.geometry.local_bounds().transformed(part.cframe);
            if !camera.bounds_visible(bounds) {
                continue;
            }
            let center = bounds.center();
            let sort_depth = camera.world_to_view_space(center).z;
            let offset = center - camera_position;
            let surface = part.surface.clone().map(SurfaceMaps::clamped);
            let material_maps = part.material_maps.clone().map(MaterialMaps::clamped);
            let surface_blend = surface
                .as_ref()
                .is_some_and(|surface| surface.blends_alpha(surface_transparency));
            let item = DrawItem {
                id: part.id,
                path: part.path.clone(),
                creation_order: part.creation_order,
                cframe: part.cframe,
                geometry: part.geometry.clone(),
                texture: part.texture.clone(),
                appearance: part.appearance,
                surface,
                material_maps,
                surface_visible,
                effective_transparency: surface_transparency,
                bounds,
                sort_depth,
                sort_distance_squared: offset.dot(offset),
                decals,
            };
            let transparent_item = if surface_visible {
                item.effective_transparency > 0.0 || surface_blend
            } else {
                item.decals.iter().any(|decal| decal.alpha < 1.0)
            };
            if transparent_item {
                transparent.push(item);
            } else {
                opaque.push(item);
            }
        }
        opaque.sort_by(|left, right| {
            left.sort_depth
                .total_cmp(&right.sort_depth)
                .then_with(|| left.path.cmp(&right.path))
                .then_with(|| left.creation_order.cmp(&right.creation_order))
        });
        transparent.sort_by(|left, right| {
            right
                .sort_distance_squared
                .total_cmp(&left.sort_distance_squared)
                .then_with(|| left.path.cmp(&right.path))
                .then_with(|| left.creation_order.cmp(&right.creation_order))
        });
        let mut terrain: Vec<(f32, f32, TerrainDraw)> = Vec::new();
        for draw in &self.scene.terrain {
            if draw.mesh.is_empty() || !camera.bounds_visible(draw.bounds) {
                continue;
            }
            let center = draw.bounds.center();
            let sort_depth = camera.world_to_view_space(center).z;
            let offset = center - camera_position;
            terrain.push((sort_depth, offset.dot(offset), draw.clone()));
        }
        terrain.sort_by(|left, right| {
            left.2
                .water
                .cmp(&right.2.water)
                .then_with(|| {
                    if left.2.water {
                        right.1.total_cmp(&left.1)
                    } else {
                        left.0.total_cmp(&right.0)
                    }
                })
                .then_with(|| left.2.key.cmp(&right.2.key))
        });
        let grid_settings = self.light_grid.clamped();
        let light_limit = if grid_settings.enabled {
            crate::light_grid::LIGHT_GRID_MAX_LIGHTS
        } else {
            resolved.max_local_lights as usize
        };
        let lights: Vec<LocalLight> = self
            .scene
            .lights
            .iter()
            .filter(|light| {
                light.enabled && light.brightness_value() > 0.0 && light.range_value() > 0.0
            })
            .take(light_limit)
            .map(|light| LocalLight {
                range: light.range_value(),
                angle: light.angle_value(),
                brightness: light.brightness_value(),
                ..*light
            })
            .collect();
        let (light_grid, clusters) = if grid_settings.enabled {
            let mut occluders = Vec::new();
            let mut region: Option<Bounds> = None;
            for part in &self.scene.parts {
                if part.appearance.effective_transparency() >= 1.0 {
                    continue;
                }
                let bounds = part.geometry.local_bounds().transformed(part.cframe);
                region = Some(match region {
                    Some(current) => {
                        Bounds::new(current.min.min(bounds.min), current.max.max(bounds.max))
                    }
                    None => bounds,
                });
                if part.appearance.effective_transparency() <= 0.5 {
                    occluders.push(bounds);
                }
            }
            for draw in &self.scene.terrain {
                if draw.mesh.is_empty() {
                    continue;
                }
                region = Some(match region {
                    Some(current) => Bounds::new(
                        current.min.min(draw.bounds.min),
                        current.max.max(draw.bounds.max),
                    ),
                    None => draw.bounds,
                });
                if !draw.water {
                    occluders.push(draw.bounds);
                }
            }
            crate::light_grid::build_lighting_volumes(
                grid_settings,
                &camera,
                &occluders,
                region,
                &lights,
                lighting.attenuation,
            )
        } else {
            (None, None)
        };
        let mut highlights = Vec::new();
        let mut highlight_targets = Vec::new();
        for highlight in self.scene.highlights.iter().take(MAX_HIGHLIGHTS) {
            if !highlight.enabled {
                continue;
            }
            highlights.push(highlight.clamped());
            highlight_targets.push(
                self.scene
                    .highlight_targets
                    .iter()
                    .find(|targets| targets.highlight == highlight.id)
                    .cloned()
                    .unwrap_or(HighlightTargets {
                        highlight: highlight.id,
                        targets: Vec::new(),
                    }),
            );
        }
        let allowed: Vec<PostEffect> = self
            .post_effects
            .iter()
            .copied()
            .filter(|effect| resolved.post_effects.allows(effect.kind()))
            .collect();
        // Only the greatest BlurEffect.Size is applied; ties keep the first
        // effect in depth-first order.
        let blurs: Vec<crate::post::Blur> = allowed
            .iter()
            .filter_map(|effect| match effect {
                PostEffect::Blur(blur) => Some(*blur),
                _ => None,
            })
            .collect();
        let winning_blur = crate::post::select_blur(&blurs);
        let mut post_effects: Vec<PostEffect> = allowed
            .into_iter()
            .filter(|effect| !matches!(effect, PostEffect::Blur(_)))
            .collect();
        if let Some(blur) = winning_blur {
            post_effects.push(PostEffect::Blur(blur));
        }
        post_effects.sort_by_key(|effect| effect.pass_rank());
        Some(RenderSnapshot {
            frame_index: self.frame_index,
            frame_delta: crate::finite_or(self.frame_delta, 0.0).max(0.0),
            camera,
            render_cframe,
            projection,
            viewport: camera.viewport,
            water: self.water.clamped(),
            decoration: self.decoration.clamped(),
            lighting,
            quality: resolved,
            opaque,
            transparent,
            terrain: terrain.into_iter().map(|(_, _, draw)| draw).collect(),
            lights,
            light_grid,
            clusters,
            highlights,
            highlight_targets,
            effects: self.scene.effects.clone(),
            post_effects,
            sky: self.scene.sky.clone().map(Sky::clamped),
            clouds: self.scene.clouds.map(Clouds::clamped),
            materials: self.scene.materials.clone(),
        })
    }

    /// Whether the quality level allows an effect class.
    pub fn allows_effect(&self, kind: PostEffectKind) -> bool {
        crate::quality::resolve(self.quality, self.lighting.technology)
            .post_effects
            .allows(kind)
    }
}

/// The immutable render-frame hand-off.
#[derive(Debug, Clone)]
pub struct RenderSnapshot {
    /// Monotonic client render counter.
    pub frame_index: u64,
    /// Wall-clock inter-frame duration in seconds.
    pub frame_delta: f32,
    /// Camera properties copied from the dom.
    pub camera: Camera,
    /// Camera CFrame used for this frame, including the VR head offset.
    pub render_cframe: CFrame,
    /// Resolved projection for `viewport`.
    pub projection: Projection,
    /// Fullscreen size and GUI insets.
    pub viewport: Viewport,
    /// Terrain water shading and wave values.
    pub water: WaterAppearance,
    /// Terrain decoration (animated grass) settings.
    pub decoration: TerrainDecoration,
    /// Lighting values affecting drawing.
    pub lighting: LightingSnapshot,
    /// Resolved lighting tier and quality caps.
    pub quality: ResolvedQuality,
    /// Opaque draw items, sorted front-to-back.
    pub opaque: Vec<DrawItem>,
    /// Transparent draw items, sorted back-to-front.
    pub transparent: Vec<DrawItem>,
    /// Terrain chunk meshes, solid first then back-to-front water.
    pub terrain: Vec<TerrainDraw>,
    /// Enabled local lights.
    pub lights: Vec<LocalLight>,
    /// The CPU light grid for this frame, when the feature is enabled and a
    /// region exists.
    pub light_grid: Option<std::sync::Arc<crate::light_grid::LightGrid>>,
    /// Froxel light lists, when the feature is enabled.
    pub clusters: Option<std::sync::Arc<crate::light_grid::FroxelClusters>>,
    /// Enabled highlights, at most [`MAX_HIGHLIGHTS`] slots.
    pub highlights: Vec<Highlight>,
    /// The drawn parts of each enabled highlight, aligned with
    /// [`Self::highlights`].
    pub highlight_targets: Vec<HighlightTargets>,
    /// Particle billboards and beam/trail ribbon geometry, in registry order.
    pub effects: Vec<crate::effects::EffectDraw>,
    /// Enabled post effects in canonical pass order.
    pub post_effects: Vec<PostEffect>,
    /// The sky background, when a `Sky` or the default skybox is available.
    pub sky: Option<Sky>,
    /// The volumetric cloud layer, when a `Clouds` instance exists.
    pub clouds: Option<Clouds>,
    /// Material texture atlases for this frame.
    pub materials: Option<Arc<MaterialTextures>>,
}

impl RenderSnapshot {
    /// The camera position used for this frame.
    pub fn camera_position(&self) -> Vector3 {
        self.render_cframe.position()
    }

    /// Opaque items followed by transparent items, the draw order.
    pub fn draw_items(&self) -> impl Iterator<Item = &DrawItem> {
        self.opaque.iter().chain(self.transparent.iter())
    }

    /// The total number of part draw items.
    pub fn draw_item_count(&self) -> usize {
        self.opaque.len() + self.transparent.len()
    }

    /// The number of non-empty effect draw items.
    pub fn effect_draw_item_count(&self) -> usize {
        crate::effects::non_empty_count(&self.effects)
    }

    /// The total number of effect vertices.
    pub fn effect_vertex_count(&self) -> usize {
        self.effects.iter().map(|draw| draw.vertices.len()).sum()
    }

    /// Whether there is no scene geometry to draw.
    pub fn is_empty(&self) -> bool {
        self.opaque.is_empty() && self.transparent.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{
        Appearance, Bounds, FrameInput, Geometry, Highlight, Scene, ScenePart, TerrainDraw,
        TerrainMeshData, TerrainVertex,
    };
    use crate::RenderId;
    use rbx_math::Vector3;

    #[test]
    fn fully_transparent_part_without_decals_is_not_drawn() {
        let part = ScenePart {
            id: RenderId(1),
            path: "Workspace.Part".to_owned(),
            geometry: Geometry::Primitive {
                shape: crate::PartShape::Block,
                size: Vector3::new(1.0, 1.0, 1.0),
            },
            appearance: Appearance {
                transparency: 1.0,
                ..Appearance::default()
            },
            ..ScenePart::default()
        };
        let input = FrameInput {
            camera: Some(crate::Camera::default()),
            scene: Scene {
                parts: vec![part],
                ..Scene::default()
            },
            ..FrameInput::default()
        };
        let snapshot = input.build().unwrap();
        assert_eq!(snapshot.draw_item_count(), 0);
    }

    #[test]
    fn missing_camera_produces_no_snapshot() {
        assert!(FrameInput::default().build().is_none());
    }

    #[test]
    fn light_grid_removes_the_local_light_cap() {
        use crate::QualityLevel;
        use crate::light_grid::LightGridSettings;
        use crate::local_light::{LocalLight, LocalLightKind};

        let lights: Vec<LocalLight> = (0..9)
            .map(|index| LocalLight {
                id: RenderId(index + 1),
                kind: LocalLightKind::Point,
                cframe: rbx_math::CFrame::new(index as f32 * 2.0 - 8.0, 0.0, -18.0),
                range: 12.0,
                ..LocalLight::default()
            })
            .collect();
        let wall = ScenePart {
            id: RenderId(20),
            path: "Workspace.Wall".to_owned(),
            cframe: rbx_math::CFrame::new(0.0, 0.0, -24.0),
            geometry: Geometry::Primitive {
                shape: crate::PartShape::Block,
                size: Vector3::new(40.0, 30.0, 1.0),
            },
            ..ScenePart::default()
        };
        let base = FrameInput {
            camera: Some(crate::Camera::default()),
            scene: Scene {
                parts: vec![wall],
                lights,
                ..Scene::default()
            },
            quality: QualityLevel(7),
            ..FrameInput::default()
        };
        let off = base.build().expect("camera present");
        assert_eq!(off.lights.len(), 4, "the quality cap still applies");
        assert!(off.light_grid.is_none());
        assert!(off.clusters.is_none());
        let on = FrameInput {
            light_grid: LightGridSettings {
                enabled: true,
                ..LightGridSettings::default()
            },
            ..base
        }
        .build()
        .expect("camera present");
        assert_eq!(on.lights.len(), 9, "every reachable light is kept");
        assert!(on.light_grid.is_some(), "the wall covers a grid");
        assert!(on.clusters.is_some(), "froxel lists are built");
    }

    #[test]
    fn highlight_defaults_match_spec() {
        let highlight = Highlight::default();
        assert_eq!(highlight.fill_color, rbx_math::Color3::new(1.0, 0.0, 0.0));
        assert_eq!(highlight.fill_transparency, 0.5);
        assert_eq!(highlight.line_thickness, 1.0);
    }

    #[test]
    fn block_defaults_to_studio_size() {
        assert_eq!(Geometry::default().size(), Vector3::new(4.0, 1.0, 2.0));
    }

    #[test]
    fn water_wave_matches_the_spec_samples() {
        use super::water_wave_height;
        assert!((water_wave_height(0.15, 10.0, 0.0, 0.0, 0.0)).abs() < 1e-6);
        assert!((water_wave_height(0.15, 10.0, 0.0, 0.0, 1.5) - 0.15).abs() < 1e-6);
        assert!((water_wave_height(0.4, 60.0, 0.0, 0.0, 0.25) - 0.4).abs() < 1e-6);
        assert_eq!(
            water_wave_height(0.4, 0.0, 3.0, 5.0, 1.0),
            water_wave_height(0.4, 0.0, 3.0, 5.0, 12.0)
        );
        // The documented range clamps a larger size and speed.
        assert!((water_wave_height(2.0, 10.0, 0.0, 0.0, 1.5) - 1.0).abs() < 1e-6);
        assert!(water_wave_height(0.15, 10.0, 0.0, 0.0, f32::NAN).abs() < 1e-6);
    }

    #[test]
    fn surface_alpha_mode_controls_the_blend_pass() {
        use super::{SurfaceAlphaMode, SurfaceMaps};
        let transparency = 0.0;
        let mut surface = SurfaceMaps::default();
        assert!(!surface.blends_alpha(transparency));
        surface.alpha_mode = SurfaceAlphaMode::Transparency;
        assert!(!surface.blends_alpha(0.01));
        assert!(surface.blends_alpha(0.02));
        assert_eq!(
            SurfaceAlphaMode::from_enum_value(3),
            Some(SurfaceAlphaMode::Opaque)
        );
    }

    #[test]
    fn terrain_draws_reach_the_snapshot() {
        use crate::Material;
        use rbx_math::Color3;
        let mesh = TerrainMeshData {
            vertices: vec![
                TerrainVertex {
                    position: rbx_math::Vector3::new(-2.0, 0.0, -2.0),
                    normal: rbx_math::Vector3::Y_AXIS,
                    color: Color3::new(0.4, 0.5, 0.2),
                    material: Material::Grass,
                },
                TerrainVertex {
                    position: rbx_math::Vector3::new(2.0, 0.0, -2.0),
                    normal: rbx_math::Vector3::Y_AXIS,
                    color: Color3::new(0.4, 0.5, 0.2),
                    material: Material::Grass,
                },
                TerrainVertex {
                    position: rbx_math::Vector3::new(0.0, 0.0, 2.0),
                    normal: rbx_math::Vector3::Y_AXIS,
                    color: Color3::new(0.4, 0.5, 0.2),
                    material: Material::Grass,
                },
            ],
            indices: vec![0, 1, 2],
        };
        let draw = TerrainDraw {
            key: 7,
            mesh: Arc::new(mesh),
            water: false,
            opacity: 1.0,
            bounds: Bounds::new(
                rbx_math::Vector3::new(-2.0, 0.0, -2.0),
                rbx_math::Vector3::new(2.0, 0.0, 2.0),
            ),
        };
        let input = FrameInput {
            camera: Some(crate::Camera::default()),
            scene: Scene {
                terrain: vec![draw],
                ..Scene::default()
            },
            ..FrameInput::default()
        };
        let snapshot = input.build().expect("camera present");
        assert_eq!(snapshot.terrain.len(), 1);
        assert_eq!(snapshot.terrain[0].key, 7);
        assert!(!snapshot.terrain[0].water);
        assert!(snapshot.draw_item_count() == 0);
    }
}
