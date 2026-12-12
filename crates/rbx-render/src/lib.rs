//! CPU-side renderer for rustblox: camera projection, lighting, primitive
//! geometry, transparency sorting and the immutable render-frame hand-off.
//!
//! The crate is deliberately dom-independent. `rbx-dom` maps the instance
//! tree onto the plain description types re-exported here. The optional
//! default-on `gpu` feature adds a wgpu backend in [`gpu`] that consumes the
//! same immutable snapshot; [`backend::RenderBackend`] remains the seam for
//! other backends. Nothing here reads a live `DataModel`, runs scripts or
//! mutates engine state.
//!
//! The numeric contract is `docs/spec/rendering.md`. Camera tangent and
//! angle values are computed in `f64` from the stored `f32` properties so the
//! spec's tangent tolerance (`1e-9`) is reachable; exposed positions, sizes
//! and colours use the engine's `f32` value types.

mod camera;
mod decal;
mod effects;
mod grass;
mod light_grid;
mod lighting;
mod local_light;
mod local_shadow;
mod material;
mod material_texture;
mod mesh;
mod post;
mod quality;
mod scene;
mod sky_tint;
mod terrain_material;
mod transparency;

pub mod backend;

/// System-font loading, metrics, rasterisation and the glyph atlas.
pub mod text;

/// The wgpu backend, enabled by the default-on `gpu` feature.
#[cfg(feature = "gpu")]
pub mod gpu;

pub use camera::{
    Camera, CameraType, FieldOfViewMode, FovTangents, HeadPose, Insets, OrthographicMode,
    ProjectedPoint, Projection, ProjectionType, Viewport,
};
pub use decal::{
    DEFAULT_FACE_CONTENT, DecalUv, FaceBasis, HEAD_FACE_SCALE, TextureUv, decal_corner_uvs,
    decal_corner_uvs_scaled, decal_sample_uv, decal_uv, face_basis, face_coordinates, face_corners,
    face_normal_direction, texture_st, texture_uv, texture_uv_wrapped,
};
pub use effects::{EffectDraw, EffectLayers, EffectVertex};
pub use grass::{
    DEFAULT_GUST_FREQUENCY, DEFAULT_GUST_GAIN, DEFAULT_WIND_DIRECTION, DEFAULT_WIND_SPEED,
    GRASS_BLADE_HEIGHT, GRASS_BLADES_PER_CELL, GRASS_CELL_STUDS, GRASS_FADE_STUDS,
    GRASS_FULL_DENSITY_STUDS, GRASS_GENERATION_MARGIN, GRASS_JITTER_STUDS, GRASS_LEAN,
    GRASS_MAX_BLADES, GRASS_MIN_DENSITY, GRASS_RADIUS, GRASS_SWAY, GrassMeshData, GrassVertex,
    GrassWind, build_grass_mesh, is_grass,
};
pub use light_grid::{
    FROXEL_COUNT, FROXEL_FAR, FROXEL_MAX_INDICES, FROXEL_MAX_LIGHTS_PER_TILE, FROXEL_NEAR,
    FROXEL_SLICES, FROXEL_TILES_X, FROXEL_TILES_Y, FroxelClusters, FroxelRange,
    LIGHT_GRID_DEFAULT_BOUNCE, LIGHT_GRID_MAX_CELLS_PER_AXIS, LIGHT_GRID_MAX_LIGHTS,
    LIGHT_GRID_SAMPLE_OFFSET, LIGHT_GRID_SPLAT_BUDGET, LIGHT_GRID_VOXEL_SIZE, LightGrid,
    LightGridInput, LightGridSample, LightGridSettings, build_froxel_clusters, build_light_grid,
    build_lighting_volumes, froxel_index,
};
pub use lighting::{
    AMBIENT_MAXIMUM, Atmosphere, Celestial, Fog, LightAttenuationMode, Lighting, LightingSnapshot,
    ambient_colour, ambient_irradiance, colour_shift, moon_direction, sun_direction, sun_moon,
};
pub use local_light::{
    LightContribution, LocalLight, LocalLightKind, clamp_light_angle, clamp_light_range,
    face_direction, falloff, spot_cone, surface_light_sample_count,
};
pub use local_shadow::{
    LOCAL_EVSM_POSITIVE_EXPONENT, LOCAL_SHADOW_DEPTH_BIAS, LOCAL_SHADOW_FACES, LOCAL_SHADOW_LAYERS,
    LOCAL_SHADOW_LAYERS_PER_SLOT, LOCAL_SHADOW_MAP_SIZE_HIGH, LOCAL_SHADOW_MAP_SIZE_LOW,
    LOCAL_SHADOW_MAX_BLUR_RADIUS, LOCAL_SHADOW_NORMAL_BIAS, LOCAL_SHADOW_VARIANCE_BIAS,
    LocalShadowBudget, MAX_LOCAL_SHADOW_LIGHTS, casts_local_shadow,
    face_count as local_shadow_face_count, select_lights as select_shadow_lights,
};
pub use material::{Material, MaterialCategory, MaterialProperties};
pub use material_texture::{
    MATERIAL_ATLAS_COLUMNS, MATERIAL_ATLAS_ROWS, MATERIAL_TILE_SIZE, MaterialTextures,
};
pub use mesh::{
    Bounds, MeshData, MeshError, PartShape, SpecialMeshShape, clamp_part_size, primitive_mesh,
    rounded_box_mesh, special_mesh_unit,
};
pub use post::{
    BLOOM_LAYER_MAX, Bloom, Blur, ColorCorrection, ColorGrading, ColorLut, ColorLutError,
    DepthOfField, DisplayMatrix, GaussianKernel, PostEffect, PostEffectKind, SunRays,
    TonemapperPreset, combine_blur_sigmas, depth_of_field_strength, exposure_scale,
    gaussian_kernel, select_blur, srgb_encode, srgb_encode_color, tonemap, tonemap_channel,
    tonemap_with_matrix,
};
pub use quality::{
    AmbientOcclusion, LightingStyle, PostEffectSupport, QualityLevel, ResolvedQuality, Technology,
    resolve,
};
pub use scene::{
    Appearance, Clouds, DecalDraw, DecalPlacement, DrawItem, FrameInput, Geometry, Highlight,
    HighlightDepthMode, HighlightTargets, MAX_HIGHLIGHTS, MaterialMaps, OverlayPlacement,
    RenderSnapshot, ResampleMode, Scene, ScenePart, Sky, SkyFace, SurfaceAlphaMode, SurfaceMaps,
    TerrainDecoration, TerrainDraw, TerrainMeshData, TerrainVertex, TextureData, WATER_WAVELENGTH,
    WaterAppearance, water_wave_height,
};
pub use sky_tint::{SkyTint, sky_tint, tint_at};
pub use terrain_material::{
    TERRAIN_BOTTOM_TILING_RATIO, TERRAIN_HEIGHT_BLEND, TERRAIN_MATERIALS,
    TERRAIN_SIDE_TILING_RATIO, TerrainAxis, TerrainDetailMaps, has_terrain_projection,
};
pub use transparency::{
    RenderPass, decal_alpha, decal_effective_transparency, effective_transparency,
};

/// Stable identifier for an instance in a render description.
///
/// The integration assigns the value from its own instance registry; the
/// renderer treats it as opaque. Ids are unique within one `DataModel`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct RenderId(pub u64);

/// The spec's `smoothstep(a, b, x)`, `t * t * (3 - 2t)` on a clamped `t`.
///
/// When the edges are equal, the function is a step: `0` below `edge0` and
/// `1` at or above it. This matches the shadow and spot-cone helpers.
pub fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if edge0 == edge1 {
        return if x < edge0 { 0.0 } else { 1.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Clamps a finite value into `[min, max]`, replacing non-finite values with
/// `fallback`.
pub(crate) fn finite_clamp(value: f32, min: f32, max: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        fallback
    }
}

/// Returns a finite value, or `fallback` for `NaN` and infinities.
pub(crate) fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

/// Multiplies every channel by `scale`.
pub(crate) fn color_scale(color: rbx_math::Color3, scale: f32) -> rbx_math::Color3 {
    rbx_math::Color3::new(color.r * scale, color.g * scale, color.b * scale)
}

/// Component-wise `a + b`.
pub(crate) fn color_add(a: rbx_math::Color3, b: rbx_math::Color3) -> rbx_math::Color3 {
    rbx_math::Color3::new(a.r + b.r, a.g + b.g, a.b + b.b)
}
