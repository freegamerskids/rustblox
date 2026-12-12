//! Host-shareable uniform data and the CPU packing for one frame.
//!
//! Every struct here mirrors a WGSL struct field for field. The layout tests
//! in [`crate::gpu::shaders`] compare the struct sizes and the shader
//! interfaces, so a mismatch fails without a GPU.

use bytemuck::{Pod, Zeroable};
use rbx_math::{Color3, Vector3};

use crate::decal::face_basis;
use crate::finite_or;
use crate::local_light::{LocalLight, LocalLightKind, surface_light_sample_count};
use crate::material::MaterialCategory;
use crate::post::{Bloom, PostEffect, TonemapperPreset};
use crate::scene::{DrawItem, Geometry, RenderSnapshot, TerrainDraw};

use super::math::{Mat4, sun_light_matrix, view_projection};

/// The capacity of the local-light storage buffer.
///
/// With froxel clusters enabled the snapshot may carry more lights than the
/// fallback loop shades; every one is addressable by a cluster index.
pub(crate) const MAX_UPLOAD_LIGHTS: usize = crate::light_grid::LIGHT_GRID_MAX_LIGHTS;
/// The maximum number of depth-of-field effects a frame uploads.
pub(crate) const MAX_DOF_EFFECTS: usize = 8;
/// The half-angle size of the default sun sprite, in degrees.
const SUN_ANGULAR_HALF_DEGREES: f32 = 10.5;
/// The half-angle size of the default moon sprite, in degrees.
const MOON_ANGULAR_HALF_DEGREES: f32 = 5.5;

fn color4(color: Color3) -> [f32; 4] {
    [
        finite_or(color.r, 0.0),
        finite_or(color.g, 0.0),
        finite_or(color.b, 0.0),
        0.0,
    ]
}

fn color4_with(color: Color3, value: f32) -> [f32; 4] {
    let mut packed = color4(color);
    packed[3] = value;
    packed
}

/// Per-frame scene uniforms, mirroring `FrameUniforms` in `scene.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct FrameUniforms {
    pub view_proj: [[f32; 4]; 4],
    pub inv_view_proj: [[f32; 4]; 4],
    pub camera_position: [f32; 4],
    pub sun_direction: [f32; 4],
    pub moon_direction: [f32; 4],
    pub sun_radiance: [f32; 4],
    pub moon_radiance: [f32; 4],
    pub sun_color: [f32; 4],
    pub ambient: [f32; 4],
    pub outdoor_ambient: [f32; 4],
    pub color_shift_top: [f32; 4],
    pub color_shift_bottom: [f32; 4],
    pub fog_color: [f32; 4],
    pub fog_params: [f32; 4],
    pub atmosphere_color: [f32; 4],
    pub atmosphere_decay: [f32; 4],
    pub atmosphere_params: [f32; 4],
    pub shadow_params: [f32; 4],
    pub light_view_proj: [[f32; 4]; 4],
    pub light_count: [u32; 4],
    pub lighting_params: [f32; 4],
    pub sky_params: [f32; 4],
    pub water_params: [f32; 4],
    pub sky_orientation: [[f32; 4]; 3],
    pub sky_celestial: [f32; 4],
    pub light_grid_origin: [f32; 4],
    pub light_grid_dims: [f32; 4],
    pub light_grid_params: [f32; 4],
    pub cluster_params: [f32; 4],
    pub cluster_depth: [f32; 4],
    pub screen_size: [f32; 4],
}

/// Per-frame uniforms for the grass pass, mirroring `GrassUniforms` in
/// `grass.wgsl` and `grass_shadow.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct GrassUniforms {
    pub camera_position: [f32; 4],
    pub wind_direction: [f32; 4],
    pub wind_params: [f32; 4],
    pub blade_params: [f32; 4],
}

/// Packs the wind model, the fade parameters and the camera for one frame.
pub(crate) fn grass_uniforms(
    wind: crate::grass::GrassWind,
    time: f32,
    camera: Vector3,
) -> GrassUniforms {
    use crate::grass::{
        DEFAULT_GUST_FREQUENCY, DEFAULT_GUST_GAIN, DEFAULT_WIND_DIRECTION, DEFAULT_WIND_SPEED,
        GRASS_FADE_STUDS, GRASS_LEAN, GRASS_RADIUS, GRASS_SWAY,
    };
    GrassUniforms {
        camera_position: [
            finite_or(camera.x, 0.0),
            finite_or(camera.y, 0.0),
            finite_or(camera.z, 0.0),
            0.0,
        ],
        wind_direction: [
            finite_or(wind.direction.x, DEFAULT_WIND_DIRECTION.x),
            0.0,
            finite_or(wind.direction.z, DEFAULT_WIND_DIRECTION.z),
            GRASS_LEAN,
        ],
        wind_params: [
            finite_or(wind.speed, DEFAULT_WIND_SPEED).max(0.0),
            finite_or(wind.gust_gain, DEFAULT_GUST_GAIN).max(0.0),
            finite_or(wind.gust_frequency, DEFAULT_GUST_FREQUENCY).max(0.0),
            finite_or(time, 0.0).max(0.0),
        ],
        blade_params: [GRASS_RADIUS, GRASS_FADE_STUDS, GRASS_SWAY, 0.0],
    }
}

/// Per-frame uniforms for the effects pass, mirroring `EffectUniforms` in
/// `effects.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct EffectUniforms {
    pub view: [[f32; 4]; 4],
    pub proj: [[f32; 4]; 4],
    pub camera_position: [f32; 4],
    pub near_far: [f32; 4],
}

/// Packs the view and projection separately so the effects vertex shader can
/// subtract `ZOffset` in camera space.
pub(crate) fn effect_uniforms(snapshot: &RenderSnapshot) -> EffectUniforms {
    let view_proj = view_projection(
        snapshot.render_cframe,
        snapshot.projection,
        snapshot.camera.near_plane_z,
    );
    let view = Mat4::from_cframe(snapshot.render_cframe)
        .inverse()
        .unwrap_or(Mat4::IDENTITY);
    let proj = view_proj.mul(view.inverse().unwrap_or(Mat4::IDENTITY));
    let position = snapshot.camera_position();
    let near = (-snapshot.camera.near_plane_z).max(0.001);
    EffectUniforms {
        view: view.columns,
        proj: proj.columns,
        camera_position: [position.x, position.y, position.z, 0.0],
        near_far: [near, super::math::FAR_PLANE, 0.0, 0.0],
    }
}

/// Per-draw uniforms, mirroring `DrawUniforms` in `scene.wgsl` and
/// `shadow.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct DrawUniforms {
    pub model: [[f32; 4]; 4],
    pub normal_matrix: [[f32; 4]; 3],
    pub albedo: [f32; 4],
    pub material: [f32; 4],
    pub emission: [f32; 4],
    pub emissive: [f32; 4],
    pub flags: [u32; 4],
    pub texture_params: [f32; 4],
}

/// One local light, mirroring `LocalLight` in `scene.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct LightUniform {
    pub position: [f32; 4],
    pub axis: [f32; 4],
    pub color: [f32; 4],
    pub corner: [f32; 4],
    pub u_axis: [f32; 4],
    pub v_axis: [f32; 4],
    pub padding: [f32; 4],
}

/// Sun-shadow uniforms, mirroring `ShadowUniforms` in `shadow.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct ShadowUniforms {
    pub light_view_proj: [[f32; 4]; 4],
}

/// The number of local shadow slots in one frame.
pub(crate) const LOCAL_SHADOW_SLOTS: usize = crate::local_shadow::MAX_LOCAL_SHADOW_LIGHTS;

/// The number of local shadow cube-face matrices, six per slot.
pub(crate) const LOCAL_SHADOW_TRANSFORMS: usize = crate::local_shadow::LOCAL_SHADOW_LAYERS;

/// The texture-array layer stride between two local shadow slots.
pub(crate) const LOCAL_SHADOW_LAYERS_PER_SLOT: usize =
    crate::local_shadow::LOCAL_SHADOW_LAYERS_PER_SLOT;

/// Local-light shadow uniforms, mirroring `LocalShadowUniforms` in
/// `scene.wgsl` and `terrain.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct LocalShadowUniforms {
    /// Six view-projection matrices per slot; a spot light uses the first.
    pub transform: [[[f32; 4]; 4]; LOCAL_SHADOW_TRANSFORMS],
    /// One row per slot: `x` is the face count and the rest is reserved.
    pub params: [[f32; 4]; LOCAL_SHADOW_SLOTS],
}

/// Local shadow blur uniforms, mirroring `BlurUniforms` in
/// `local_shadow_blur.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct LocalShadowBlurUniforms {
    /// Direction in texels, radius in texels, source mode.
    pub params: [f32; 4],
    /// `1/w`, `1/h`, `w`, `h`.
    pub texel: [f32; 4],
    /// Texture-array layer.
    pub layer: [u32; 4],
}

/// Blur uniforms, mirroring `BlurUniforms` in `blur.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct BlurUniforms {
    pub inv_view_proj: [[f32; 4]; 4],
    pub camera_position: [f32; 4],
    pub params: [f32; 4],
    pub texel: [f32; 4],
    pub dof_count: [f32; 4],
    pub dof_effects: [[f32; 4]; MAX_DOF_EFFECTS],
}

/// Bloom uniforms, mirroring `BloomUniforms` in `bloom.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct BloomUniforms {
    pub params: [f32; 4],
    pub texel: [f32; 4],
    pub misc: [f32; 4],
}

/// Fullscreen copy/add uniforms, mirroring `FullscreenUniforms` in
/// `fullscreen.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct FullscreenUniforms {
    pub params: [f32; 4],
}

/// Cloud-layer uniforms, mirroring `CloudUniforms` in `clouds.wgsl`.
///
/// `color` is the gamma-2-decoded `Clouds.Color` tint, `params` holds
/// coverage, density, the advection time and the detail erosion strength,
/// and `wind` holds the horizontal wind and the authored offset in studs.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct CloudUniforms {
    pub color: [f32; 4],
    pub params: [f32; 4],
    pub wind: [f32; 4],
}

/// Packs a `Clouds` description for the cloud pass.
pub(crate) fn cloud_uniforms(clouds: &crate::scene::Clouds, time: f32) -> CloudUniforms {
    CloudUniforms {
        color: [
            clouds.color.r * clouds.color.r,
            clouds.color.g * clouds.color.g,
            clouds.color.b * clouds.color.b,
            0.0,
        ],
        // `Cover` is a threshold on the noise field's `[0, 1]` distribution.
        // Cover 0 keeps the threshold at zero, so the density stays zero and
        // the sky is clear; the reflected default 0.5 sits at the field's
        // midpoint, leaving gaps between the cumulus cells.
        params: [clouds.cover, clouds.density, time.max(0.0), 0.95],
        wind: [
            clouds.wind.x,
            clouds.wind.y,
            clouds.offset.x,
            clouds.offset.y,
        ],
    }
}

/// Sun-ray uniforms, mirroring `SunRaysUniforms` in `sun_rays.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct SunRaysUniforms {
    pub sun_screen: [f32; 4],
    pub params: [f32; 4],
    pub sun_color: [f32; 4],
}

/// Highlight dilation uniforms, mirroring `DilateUniforms` in
/// `highlight_dilate.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct HighlightDilateUniforms {
    pub texel: [f32; 4],
    pub params: [f32; 4],
}

/// Highlight fill/outline uniforms, mirroring `HighlightUniforms` in
/// `highlight_composite.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct HighlightCompositeUniforms {
    pub fill: [f32; 4],
    pub outline: [f32; 4],
    pub alpha: [f32; 4],
}

/// Tonemap uniforms, mirroring `TonemapUniforms` in `tonemap.wgsl`.
///
/// `matrix` holds one row per output channel; `xyz` is the matrix row and `w`
/// the offset. The CPU folds every enabled `ColorCorrectionEffect` into it
/// with [`DisplayMatrix::from_corrections`].
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct TonemapUniforms {
    pub params: [f32; 4],
    pub matrix: [[f32; 4]; 3],
}

/// The per-frame values that are not part of the snapshot but come from the
/// shadow and target setup.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ShadowState {
    pub enabled: bool,
    pub size: u32,
    pub filter_radius: f32,
    pub matrix: Mat4,
}

/// Packs the draw uniform of one terrain chunk.
pub(crate) fn terrain_draw_uniforms(
    draw: &TerrainDraw,
    water: crate::scene::WaterAppearance,
) -> DrawUniforms {
    let normal_matrix = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ];
    let (roughness, metalness) = if draw.water { (0.10, 0.0) } else { (0.85, 0.0) };
    DrawUniforms {
        model: Mat4::IDENTITY.columns,
        normal_matrix,
        albedo: [1.0, 1.0, 1.0, draw.opacity.clamp(0.0, 1.0)],
        material: [
            roughness,
            metalness,
            if draw.water { water.reflectance } else { 0.5 },
            0.5,
        ],
        emission: [0.0, 0.0, 0.0, 0.0],
        emissive: [0.0, 0.0, 0.0, 0.0],
        flags: [if draw.water { 1 } else { 0 }, 0, 0, 0],
        texture_params: [
            if draw.water {
                crate::Material::Water.atlas_index() as f32
            } else {
                0.0
            },
            4.0,
            if draw.water { 2.0 } else { 1.0 },
            0.0,
        ],
    }
}

/// Packs everything the scene, sky and shadow shaders need.
///
/// `water_time` is the renderer's accumulated visual clock in seconds; the
/// terrain wave model uses it and nothing else does.
pub(crate) fn frame_uniforms(
    snapshot: &RenderSnapshot,
    shadow: ShadowState,
    water_time: f32,
    width: u32,
    height: u32,
) -> FrameUniforms {
    let view_proj = view_projection(
        snapshot.render_cframe,
        snapshot.projection,
        snapshot.camera.near_plane_z,
    );
    let inv_view_proj = view_proj.inverse().unwrap_or(Mat4::IDENTITY);
    let camera_position = snapshot.camera_position();
    let celestial = snapshot.lighting.celestial;
    let lighting = snapshot.lighting;
    let fog = lighting.fog.normalized();
    let atmosphere = lighting.atmosphere;
    let shadow_enabled = shadow.enabled;
    let texel = if shadow.size > 0 {
        1.0 / shadow.size as f32
    } else {
        0.0
    };
    // The fog factor is the reference exponential curve; packing its two
    // coefficients keeps the shader free of the FogStart/FogEnd conversion.
    let (fog_scale, fog_start) = fog.exponential_terms();
    let (atmosphere_color, atmosphere_decay, atmosphere_params, fog_params) =
        if let Some(atmosphere) = atmosphere {
            (
                color4_with(atmosphere.color, atmosphere.offset_clamped()),
                color4_with(atmosphere.decay, atmosphere.glare_clamped()),
                [
                    atmosphere.haze_clamped(),
                    lighting.environment_diffuse_scale,
                    lighting.environment_specular_scale,
                    if lighting.specular { 1.0 } else { 0.0 },
                ],
                [
                    fog_scale,
                    1.0,
                    atmosphere.start_distance_clamped(),
                    atmosphere.density_clamped(),
                ],
            )
        } else {
            (
                color4(fog.color),
                color4(Color3::new(0.0, 0.0, 0.0)),
                [
                    0.0,
                    lighting.environment_diffuse_scale,
                    lighting.environment_specular_scale,
                    if lighting.specular { 1.0 } else { 0.0 },
                ],
                [fog_scale, 0.0, 0.0, 0.0],
            )
        };
    // The tint gradient's six components ride in `.w` slots that no shading
    // pass reads: top `rgb` in the sun/moon radiance and sun colour `.w`, and
    // bottom `rgb` in the colour-shift `.w` and `sky_params.z`. The sky pass
    // reconstructs them; `sky_params.z`'s former star-fade value is not read
    // anywhere and the shader recomputes the fade from the sun elevation.
    let tint = crate::sky_tint(lighting.clock_time, lighting.brightness);
    let (sky_orientation, sky_celestial, sun_cos_radius, moon_cos_radius) =
        snapshot.sky.as_ref().map_or(
            (
                [
                    [1.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0],
                ],
                [3000.0, 1.0, 0.0, 0.0],
                (SUN_ANGULAR_HALF_DEGREES.to_radians()).cos(),
                (MOON_ANGULAR_HALF_DEGREES.to_radians()).cos(),
            ),
            |sky| {
                let radians = Vector3::new(
                    sky.orientation.x.to_radians(),
                    sky.orientation.y.to_radians(),
                    sky.orientation.z.to_radians(),
                );
                let inverse = rbx_math::CFrame::angles(radians.x, radians.y, radians.z).inverse();
                let right = inverse.right_vector();
                let up = inverse.up_vector();
                let back = -inverse.look_vector();
                let sun_radius = finite_or(sky.sun_angular_size, 21.0).clamp(0.0, 180.0) * 0.5;
                let moon_radius = finite_or(sky.moon_angular_size, 11.0).clamp(0.0, 180.0) * 0.5;
                (
                    [
                        [right.x, right.y, right.z, 0.0],
                        [up.x, up.y, up.z, 0.0],
                        [back.x, back.y, back.z, 0.0],
                    ],
                    [
                        sky.star_count as f32,
                        if sky.celestial_bodies_shown { 1.0 } else { 0.0 },
                        if sky.has_faces() { 1.0 } else { 0.0 },
                        if sky.sun.is_some() { 1.0 } else { 0.0 }
                            + if sky.moon.is_some() { 2.0 } else { 0.0 },
                    ],
                    sun_radius.to_radians().cos(),
                    moon_radius.to_radians().cos(),
                )
            },
        );
    let (light_grid_origin, light_grid_dims, light_grid_params) =
        if let Some(grid) = snapshot.light_grid.as_ref() {
            (
                [
                    grid.origin.x,
                    grid.origin.y,
                    grid.origin.z,
                    1.0 / grid.cell_size.max(1.0e-3),
                ],
                [
                    grid.dimensions[0] as f32,
                    grid.dimensions[1] as f32,
                    grid.dimensions[2] as f32,
                    1.0,
                ],
                [grid.local_light_bounce, grid.sample_offset, 0.0, 0.0],
            )
        } else {
            ([0.0; 4], [0.0; 4], [0.0; 4])
        };
    let (cluster_params, cluster_depth) = if let Some(clusters) = snapshot.clusters.as_ref() {
        (
            [
                clusters.tiles_x as f32,
                clusters.tiles_y as f32,
                clusters.slices as f32,
                1.0,
            ],
            [
                clusters.near,
                clusters.far,
                (clusters.far / clusters.near.max(1.0e-3)).ln(),
                crate::light_grid::FROXEL_MAX_LIGHTS_PER_TILE as f32,
            ],
        )
    } else {
        ([0.0; 4], [0.0; 4])
    };
    FrameUniforms {
        view_proj: view_proj.columns,
        inv_view_proj: inv_view_proj.columns,
        camera_position: [
            camera_position.x,
            camera_position.y,
            camera_position.z,
            lighting.exposure_scale(),
        ],
        sun_direction: [
            celestial.sun_direction.x,
            celestial.sun_direction.y,
            celestial.sun_direction.z,
            celestial.sun_visibility,
        ],
        moon_direction: [
            celestial.moon_direction.x,
            celestial.moon_direction.y,
            celestial.moon_direction.z,
            celestial.moon_visibility,
        ],
        sun_radiance: color4_with(celestial.sun_radiance, tint.top.r),
        moon_radiance: color4_with(celestial.moon_radiance, tint.top.g),
        sun_color: color4_with(celestial.sun_color, tint.top.b),
        ambient: color4_with(lighting.ambient, lighting.ambient_occlusion_intensity),
        outdoor_ambient: color4_with(
            lighting.outdoor_ambient,
            if lighting.global_shadows { 1.0 } else { 0.0 },
        ),
        color_shift_top: color4_with(lighting.color_shift_top, tint.bottom.r),
        color_shift_bottom: color4_with(lighting.color_shift_bottom, tint.bottom.g),
        fog_color: color4_with(fog.color, fog_start),
        fog_params,
        atmosphere_color,
        atmosphere_decay,
        atmosphere_params,
        shadow_params: [
            shadow.filter_radius,
            if shadow_enabled { 1.0 } else { 0.0 },
            texel,
            0.05,
        ],
        light_view_proj: shadow.matrix.columns,
        light_count: [snapshot.lights.len().min(MAX_UPLOAD_LIGHTS) as u32, 0, 0, 0],
        lighting_params: [
            lighting.attenuation.enum_value() as f32,
            finite_or(lighting.brightness, 0.0).max(0.0),
            lighting.technology.enum_value() as f32,
            crate::lighting::AMBIENT_MAXIMUM,
        ],
        sky_params: [
            sun_cos_radius,
            moon_cos_radius,
            tint.bottom.b,
            if lighting.specular { 1.0 } else { 0.0 },
        ],
        water_params: [
            snapshot.water.wave_size,
            snapshot.water.wave_speed,
            snapshot.water.reflectance,
            finite_or(water_time, 0.0).max(0.0),
        ],
        sky_orientation,
        sky_celestial,
        light_grid_origin,
        light_grid_dims,
        light_grid_params,
        cluster_params,
        cluster_depth,
        screen_size: [
            width as f32,
            height as f32,
            1.0 / width.max(1) as f32,
            1.0 / height.max(1) as f32,
        ],
    }
}

fn mesh_scale(item: &DrawItem) -> Vector3 {
    match &item.geometry {
        Geometry::Primitive { .. } => Vector3::new(1.0, 1.0, 1.0),
        Geometry::Mesh { mesh, size } => {
            let bounds = mesh.bounds.size();
            let size = crate::mesh::clamp_part_size(*size);
            Vector3::new(
                size.x / bounds.x.max(0.001),
                size.y / bounds.y.max(0.001),
                size.z / bounds.z.max(0.001),
            )
        }
    }
}

/// Packs one draw item's model, material and emission values.
pub(crate) fn draw_uniforms(item: &DrawItem) -> DrawUniforms {
    let appearance = item.appearance;
    let material = appearance.material.properties();
    let scale = mesh_scale(item);
    let model = match &item.geometry {
        Geometry::Primitive { .. } => Mat4::from_cframe(item.cframe),
        Geometry::Mesh { mesh, .. } => Mat4::from_cframe_scale(item.cframe, scale)
            .mul(Mat4::translation(-mesh.bounds.center())),
    };
    let normal_matrix = Mat4::normal_matrix(item.cframe, scale);
    let opacity = if item.surface_visible {
        (1.0 - item.effective_transparency).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let tint = item
        .surface
        .as_ref()
        .map_or(appearance.color, |surface| surface.color);
    let albedo = Color3::new(
        tint.r * material.albedo_multiplier,
        tint.g * material.albedo_multiplier,
        tint.b * material.albedo_multiplier,
    );
    // Authored colours are gamma-2 encoded, as the reference material
    // shaders' `(2 * colour)^2` decode shows; emission is radiance, so it is
    // derived from the decoded colour.
    let decoded = Color3::new(
        albedo.r * albedo.r,
        albedo.g * albedo.g,
        albedo.b * albedo.b,
    );
    let mut emission = Color3::new(0.0, 0.0, 0.0);
    let mut unlit = false;
    let mut additive = false;
    if item.surface.is_none() {
        match appearance.material.category() {
            MaterialCategory::Emissive => match appearance.material {
                crate::material::Material::Neon => {
                    emission = Color3::new(decoded.r * 2.0, decoded.g * 2.0, decoded.b * 2.0);
                    unlit = true;
                }
                crate::material::Material::ForceField => {
                    emission = decoded;
                    additive = true;
                }
                _ => {}
            },
            MaterialCategory::Lava => {
                emission = Color3::new(decoded.r * 0.15, decoded.g * 0.15, decoded.b * 0.15);
            }
            _ => {}
        }
    }
    let mut map_mask = 0_u32;
    let mut alpha_mode = 0_u32;
    let mut emissive = [1.0, 1.0, 1.0, 0.0];
    let mut texture_params = [0.0; 4];
    if let Some(surface) = &item.surface {
        map_mask |= 16;
        if surface.normal.is_some() {
            map_mask |= 1;
        }
        if surface.roughness.is_some() {
            map_mask |= 2;
        }
        if surface.metalness.is_some() {
            map_mask |= 4;
        }
        if surface.emissive.is_some() {
            map_mask |= 8;
        }
        alpha_mode = surface.alpha_mode.enum_value();
        emissive = [
            surface.emissive_tint.r,
            surface.emissive_tint.g,
            surface.emissive_tint.b,
            surface.emissive_strength,
        ];
    } else if let Some(maps) = &item.material_maps {
        // A MaterialVariant supplies its own colour and PBR maps; the part
        // colour still tints the colour map.
        map_mask |= 32;
        if maps.normal.is_some() {
            map_mask |= 1;
        }
        if maps.roughness.is_some() {
            map_mask |= 2;
        }
        if maps.metalness.is_some() {
            map_mask |= 4;
        }
        if maps.emissive.is_some() {
            map_mask |= 8;
        }
        emissive = [
            maps.emissive_tint.r,
            maps.emissive_tint.g,
            maps.emissive_tint.b,
            maps.emissive_strength,
        ];
        texture_params = [0.0, maps.studs_per_tile, 2.0, 0.0];
    } else if item.texture.is_none() {
        map_mask |= 64;
        texture_params = [
            appearance.material.atlas_index() as f32,
            appearance.material.texture_studs(),
            1.0,
            0.0,
        ];
    }
    DrawUniforms {
        model: model.columns,
        normal_matrix,
        albedo: [albedo.r, albedo.g, albedo.b, opacity],
        material: [
            material.roughness,
            material.metalness,
            appearance.reflectance_value(),
            material.reflection_response,
        ],
        emission: [
            emission.r,
            emission.g,
            emission.b,
            if unlit { 1.0 } else { 0.0 },
        ],
        emissive,
        flags: [
            if appearance.double_sided { 1 } else { 0 },
            if additive { 1 } else { 0 },
            map_mask,
            alpha_mode,
        ],
        texture_params,
    }
}

fn light_kind(kind: LocalLightKind) -> f32 {
    match kind {
        LocalLightKind::Point => 0.0,
        LocalLightKind::Spot => 1.0,
        LocalLightKind::SurfacePart => 2.0,
        LocalLightKind::SurfaceAttachment => 3.0,
    }
}

/// Packs one local light for the shader's capped light list.
pub(crate) fn light_uniform(
    light: &LocalLight,
    quality_level: u8,
    shadow_slot: i32,
) -> LightUniform {
    let brightness = light.brightness_value();
    let color = Color3::new(
        light.color.r * brightness,
        light.color.g * brightness,
        light.color.b * brightness,
    );
    let axis = light.axis();
    let position = light.position();
    let mut packed = LightUniform {
        position: [position.x, position.y, position.z, light.range_value()],
        axis: [axis.x, axis.y, axis.z, light.angle_value()],
        color: [color.r, color.g, color.b, light_kind(light.kind)],
        corner: [0.0; 4],
        u_axis: [0.0; 4],
        v_axis: [0.0; 4],
        padding: [shadow_slot as f32, 0.0, 0.0, 0.0],
    };
    if light.kind == LocalLightKind::SurfacePart {
        let basis = face_basis(light.face, light.parent_size);
        let corner = light.cframe * basis.corner;
        let u_axis = light.cframe.vector_to_world_space(basis.u_axis);
        let v_axis = light.cframe.vector_to_world_space(basis.v_axis);
        packed.corner = [
            corner.x,
            corner.y,
            corner.z,
            surface_light_sample_count(quality_level) as f32,
        ];
        packed.u_axis = [u_axis.x, u_axis.y, u_axis.z, basis.u_size];
        packed.v_axis = [v_axis.x, v_axis.y, v_axis.z, basis.v_size];
    }
    packed
}

/// The camera-space sun screen position and its visibility for sun rays.
pub(crate) fn sun_screen_position(
    snapshot: &RenderSnapshot,
    view_proj: &Mat4,
) -> Option<(f32, f32)> {
    let celestial = snapshot.lighting.celestial;
    if celestial.sun_visibility <= 0.0 || celestial.sun_direction.y <= -0.1045 {
        return None;
    }
    let camera = snapshot.camera_position();
    let point = camera + celestial.sun_direction * 1000.0;
    let clip = view_proj.transform_point(point);
    if clip[3] <= 1.0e-6 {
        return None;
    }
    let x = clip[0] / clip[3];
    let y = clip[1] / clip[3];
    let u = x * 0.5 + 0.5;
    let v = 0.5 - y * 0.5;
    if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
        return None;
    }
    Some((u, v))
}

/// The blur/depth-of-field uniforms for a target size.
pub(crate) fn blur_uniforms(snapshot: &RenderSnapshot, width: u32, height: u32) -> BlurUniforms {
    let mut dof_effects = [[0.0_f32; 4]; MAX_DOF_EFFECTS];
    let mut dof_count = 0_usize;
    let mut blur_sigma = 0.0_f32;
    for effect in &snapshot.post_effects {
        match effect {
            PostEffect::DepthOfField(dof) => {
                if dof_count < MAX_DOF_EFFECTS {
                    dof_effects[dof_count] = [
                        finite_or(dof.focus_distance, 0.05),
                        finite_or(dof.in_focus_radius, 10.0).max(0.0),
                        finite_or(dof.near_intensity, 0.75),
                        finite_or(dof.far_intensity, 0.75),
                    ];
                    dof_count += 1;
                }
            }
            PostEffect::Blur(blur) => {
                blur_sigma = blur.sigma().max(blur_sigma);
            }
            _ => {}
        }
    }
    let view_proj = view_projection(
        snapshot.render_cframe,
        snapshot.projection,
        snapshot.camera.near_plane_z,
    );
    let camera = snapshot.camera_position();
    BlurUniforms {
        inv_view_proj: view_proj.inverse().unwrap_or(Mat4::IDENTITY).columns,
        camera_position: [camera.x, camera.y, camera.z, 0.0],
        params: [1.0, 0.0, blur_sigma, if dof_count > 0 { 1.0 } else { 0.0 }],
        texel: [
            1.0 / width.max(1) as f32,
            1.0 / height.max(1) as f32,
            0.0,
            0.0,
        ],
        dof_count: [dof_count as f32, 0.0, 0.0, 0.0],
        dof_effects,
    }
}

/// The enabled bloom effects in snapshot order.
pub(crate) fn bloom_effects(snapshot: &RenderSnapshot) -> Vec<Bloom> {
    snapshot
        .post_effects
        .iter()
        .filter_map(|effect| match effect {
            PostEffect::Bloom(bloom) => Some(*bloom),
            _ => None,
        })
        .collect()
}

/// The enabled sun-ray effects in snapshot order.
pub(crate) fn sun_ray_effects(snapshot: &RenderSnapshot) -> Vec<crate::post::SunRays> {
    snapshot
        .post_effects
        .iter()
        .filter_map(|effect| match effect {
            PostEffect::SunRays(rays) => Some(*rays),
            _ => None,
        })
        .collect()
}

/// Whether the frame needs the depth-of-field/blur pass.
pub(crate) fn needs_blur(snapshot: &RenderSnapshot) -> bool {
    snapshot
        .post_effects
        .iter()
        .any(|effect| matches!(effect, PostEffect::DepthOfField(_) | PostEffect::Blur(_)))
}

/// Packs the tonemap, colour-grading and colour-correction parameters.
pub(crate) fn tonemap_uniforms(snapshot: &RenderSnapshot) -> TonemapUniforms {
    let mut preset = TonemapperPreset::Default;
    for effect in &snapshot.post_effects {
        if let PostEffect::ColorGrading(grading) = effect {
            preset = grading.tonemapper_preset;
            break;
        }
    }
    // The reference uploads one post-curve matrix per frame, so the whole
    // `ColorCorrectionEffect` chain folds into a single row set here.
    let mut matrix = crate::post::DisplayMatrix::IDENTITY;
    for effect in &snapshot.post_effects {
        if let PostEffect::ColorCorrection(correction) = effect {
            matrix = crate::post::DisplayMatrix::from_correction(*correction).after(matrix);
        }
    }
    TonemapUniforms {
        params: [
            // Exposure already multiplies the scene radiance in the shading
            // passes, as it does in the reference client; the display pass
            // must not apply it a second time.
            1.0,
            if preset == TonemapperPreset::Retro {
                1.0
            } else {
                0.0
            },
            0.0,
            0.0,
        ],
        matrix: matrix.rows,
    }
}

/// The bright-pass stage for one bloom effect.
///
/// `source_texel` is the texel size of the full-resolution source the pass
/// reads; the 9-tap grid is relative to that size.
pub(crate) fn bloom_bright_uniforms(bloom: Bloom, source_texel: [f32; 2]) -> BloomUniforms {
    BloomUniforms {
        params: [
            0.0,
            finite_or(bloom.threshold, 0.95),
            finite_or(bloom.intensity, 0.4).max(0.0),
            bloom.sigma(),
        ],
        texel: [source_texel[0], source_texel[1], 0.0, 0.0],
        misc: [0.0; 4],
    }
}

/// One mip level's 9-tap average.
pub(crate) fn bloom_downsample_uniforms(source_texel: [f32; 2]) -> BloomUniforms {
    BloomUniforms {
        params: [1.0, 0.0, 0.0, 0.0],
        texel: [source_texel[0], source_texel[1], 0.0, 0.0],
        misc: [0.0; 4],
    }
}

/// One direction of the separable Gaussian over the bright level.
pub(crate) fn bloom_blur_uniforms(
    sigma: f32,
    source_texel: [f32; 2],
    horizontal: bool,
) -> BloomUniforms {
    BloomUniforms {
        params: [2.0, 0.0, 0.0, finite_or(sigma, 0.0)],
        texel: [source_texel[0], source_texel[1], 0.0, 0.0],
        misc: [0.0, if horizontal { 0.0 } else { 1.0 }, 0.0, 0.0],
    }
}

/// The tent upsample of a lower mip level into the next higher one.
pub(crate) fn bloom_upsample_uniforms(destination_texel: [f32; 2], weight: f32) -> BloomUniforms {
    BloomUniforms {
        params: [3.0, 0.0, 0.0, 0.0],
        texel: [destination_texel[0], destination_texel[1], 0.0, 0.0],
        misc: [weight, 0.0, 0.0, 0.0],
    }
}

/// Builds the shadow state for a snapshot and chosen shadow map size.
pub(crate) fn shadow_state(snapshot: &RenderSnapshot, size: u32) -> ShadowState {
    let enabled = size > 0 && snapshot.lighting.shadow_filter_radius > 0.0;
    let focus = snapshot.camera.focus_position();
    let sun = snapshot.lighting.celestial.sun_direction;
    let matrix = sun_light_matrix(focus, sun).unwrap_or(Mat4::IDENTITY);
    ShadowState {
        enabled,
        size: if enabled { size } else { 0 },
        filter_radius: snapshot.lighting.shadow_filter_radius.max(1.0),
        matrix,
    }
}
