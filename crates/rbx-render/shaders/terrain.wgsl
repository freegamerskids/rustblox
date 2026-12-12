// Terrain mesh pass: solid and water surfaces.
//
// This shader is authored for rustblox from docs/spec/terrain.md and the
// lighting model of docs/spec/rendering.md. Each vertex carries the material
// colour produced from the terrain palette, so the fixed palette and any
// `SetMaterialColor` edit reach the GPU without a per-draw colour table.
// Solid chunks receive the sun shadow map and cast into it; the water surface
// applies the visual-only wave displacement of section 3.8.1 plus the
// WaterReflectance and WaterTransparency shading.

struct LocalLight {
    position: vec4<f32>,
    axis: vec4<f32>,
    color: vec4<f32>,
    corner: vec4<f32>,
    u_axis: vec4<f32>,
    v_axis: vec4<f32>,
    padding: vec4<f32>,
};

struct FrameUniforms {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    camera_position: vec4<f32>,      // xyz, w exposure scale
    sun_direction: vec4<f32>,
    moon_direction: vec4<f32>,
    sun_radiance: vec4<f32>,
    moon_radiance: vec4<f32>,
    sun_color: vec4<f32>,
    ambient: vec4<f32>,
    outdoor_ambient: vec4<f32>,
    color_shift_top: vec4<f32>,
    color_shift_bottom: vec4<f32>,
    fog_color: vec4<f32>,            // rgb, w fog exp2 start term
    fog_params: vec4<f32>,           // fog exp2 scale, atmosphere present, atmosphere start, density
    atmosphere_color: vec4<f32>,
    atmosphere_decay: vec4<f32>,
    atmosphere_params: vec4<f32>,
    shadow_params: vec4<f32>,
    light_view_proj: mat4x4<f32>,
    light_count: vec4<u32>,
    lighting_params: vec4<f32>,      // attenuation mode, brightness, technology, ambient maximum
    sky_params: vec4<f32>,
    water_params: vec4<f32>,  // wave size, wave speed per minute, reflectance, time
    sky_orientation: mat3x3<f32>,
    sky_celestial: vec4<f32>,        // star count, celestial bodies, sky faces, sprite mask
    light_grid_origin: vec4<f32>,    // xyz grid origin, w inverse cell size
    light_grid_dims: vec4<f32>,      // xyz cell counts, w grid present
    light_grid_params: vec4<f32>,    // indirect bounce, sample offset
    cluster_params: vec4<f32>,       // tiles x, tiles y, depth slices, clusters present
    cluster_depth: vec4<f32>,        // near, far, log(far/near), max lights per froxel
    screen_size: vec4<f32>,          // width, height, inverse width, inverse height
};

struct DrawUniforms {
    model: mat4x4<f32>,
    normal_matrix: mat3x3<f32>,
    albedo: vec4<f32>,       // rgb white, w opacity
    material: vec4<f32>,     // roughness, metalness, reflectance, reflection response
    emission: vec4<f32>,
    emissive: vec4<f32>,
    flags: vec4<u32>,        // x water
    texture_params: vec4<f32>,  // x material tile, y studs per tile, z uv mode, w unused
};

@group(0) @binding(0) var<uniform> frame: FrameUniforms;
@group(0) @binding(1) var<storage, read> lights: array<LocalLight>;
@group(0) @binding(2) var shadow_map: texture_depth_2d;
@group(0) @binding(3) var shadow_sampler: sampler;
@group(0) @binding(4) var shadow_transmittance: texture_2d<f32>;
@group(0) @binding(5) var shadow_transmittance_sampler: sampler;
@group(0) @binding(6) var env_cube: texture_cube<f32>;
@group(0) @binding(7) var sky_sampler: sampler;
@group(0) @binding(10) var material_diffuse: texture_2d_array<f32>;
@group(0) @binding(11) var material_normal: texture_2d_array<f32>;
@group(0) @binding(12) var material_specular: texture_2d_array<f32>;
@group(0) @binding(13) var material_sampler: sampler;
@group(0) @binding(14) var ambient_occlusion: texture_2d<f32>;
@group(0) @binding(15) var ambient_occlusion_sampler: sampler;
@group(0) @binding(19) var<storage, read> cluster_ranges: array<vec2<u32>>;
@group(0) @binding(20) var<storage, read> cluster_indices: array<u32>;
@group(0) @binding(21) var light_grid: texture_3d<f32>;
@group(0) @binding(22) var light_grid_sampler: sampler;
@group(1) @binding(0) var<uniform> draw: DrawUniforms;
// The side and bottom terrain projections. Until an axis map loads, the host
// binds the diffuse atlas here, so every axis projects the same tile.
@group(2) @binding(0) var terrain_side: texture_2d_array<f32>;
@group(2) @binding(1) var terrain_bottom: texture_2d_array<f32>;

// The local shadow slots, laid out exactly as in `scene.wgsl`.
struct LocalShadowUniforms {
    transform: array<mat4x4<f32>, 12>,
    params: array<vec4<f32>, 2>,
};

@group(0) @binding(16) var<uniform> local_shadows: LocalShadowUniforms;
@group(0) @binding(17) var local_shadow_moments: texture_2d_array<f32>;
@group(0) @binding(18) var local_shadow_sampler: sampler;

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec3<f32>,
    @location(3) material: f32,
};

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) color: vec3<f32>,
    @location(3) material: f32,
};

// The rustblox wave model of docs/spec/terrain.md 3.8.1. It is visual only:
// the physics and query surface never move.
fn water_wave(position: vec3<f32>) -> f32 {
    let phase = 6.2831853 * (frame.water_params.y / 60.0) * frame.water_params.w
        + (position.x + position.z) / 32.0;
    return frame.water_params.x * sin(phase);
}

fn water_normal(position: vec3<f32>) -> vec3<f32> {
    let phase = 6.2831853 * (frame.water_params.y / 60.0) * frame.water_params.w
        + (position.x + position.z) / 32.0;
    let slope = frame.water_params.x * cos(phase) / 32.0;
    return normalize(vec3<f32>(-slope, 1.0, -slope));
}

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {
    var world = draw.model * vec4<f32>(input.position, 1.0);
    var normal = normalize(draw.normal_matrix * input.normal);
    if draw.flags.x != 0u {
        world.y = world.y + water_wave(world.xyz);
        normal = water_normal(world.xyz);
    }
    var output: VertexOutput;
    output.clip_position = frame.view_proj * world;
    output.world_position = world.xyz;
    output.world_normal = normal;
    output.color = input.color;
    output.material = input.material;
    return output;
}

fn shadow_factor(world_position: vec3<f32>, normal: vec3<f32>) -> f32 {
    if frame.shadow_params.y < 0.5 {
        return 1.0;
    }
    let biased = world_position + normal * frame.shadow_params.w;
    let clip = frame.light_view_proj * vec4<f32>(biased, 1.0);
    let ndc = clip.xyz / clip.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 {
        return 1.0;
    }
    let radius = max(frame.shadow_params.x, 1.0) * frame.shadow_params.z;
    let reference = ndc.z - 0.0015;
    var taps = array<vec2<f32>, 12>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(0.326, -0.406),
        vec2<f32>(-0.840, -0.074),
        vec2<f32>(-0.696, 0.457),
        vec2<f32>(0.969, 0.143),
        vec2<f32>(-0.282, -0.688),
        vec2<f32>(0.165, 0.833),
        vec2<f32>(0.517, -0.746),
        vec2<f32>(-0.932, -0.364),
        vec2<f32>(-0.582, 0.752),
        vec2<f32>(0.584, 0.614),
        vec2<f32>(-0.063, -0.207),
    );
    var moment_sum = 0.0;
    var squared_moment_sum = 0.0;
    var transmitted_sum = 0.0;
    for (var i = 0u; i < 12u; i = i + 1u) {
        let sample_uv = uv + taps[i] * radius;
        let stored = textureSampleLevel(shadow_map, shadow_sampler, sample_uv, 0);
        let moment = evsm_moment(stored);
        moment_sum = moment_sum + moment;
        squared_moment_sum = squared_moment_sum + moment * moment;
        transmitted_sum = transmitted_sum
            + textureSampleLevel(shadow_transmittance, shadow_transmittance_sampler, sample_uv, 0).r;
    }
    let mean = moment_sum / 12.0;
    let squared_mean = squared_moment_sum / 12.0;
    let visibility = evsm_visibility(mean, squared_mean, evsm_moment(reference));
    return visibility * clamp(transmitted_sum / 12.0, 0.0, 1.0);
}

// Local-light visibility, shared with `scene.wgsl` and reconstructed from the
// blurred positive EVSM moments. The biases match rbx-render's local_shadow
// module constants.
fn local_shadow_factor(
    slot: u32,
    world_position: vec3<f32>,
    normal: vec3<f32>,
    light_position: vec3<f32>,
) -> f32 {
    let face_count = u32(local_shadows.params[slot].x + 0.5);
    if face_count == 0u {
        return 1.0;
    }
    let biased = world_position + normal * 0.02;
    var face = 0u;
    if face_count > 1u {
        face = local_shadow_face(biased - light_position);
    }
    let matrix = local_shadows.transform[slot * 6u + face];
    let clip = matrix * vec4<f32>(biased, 1.0);
    if clip.w <= 0.0 {
        return 1.0;
    }
    let ndc = clip.xyz / clip.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 {
        return 1.0;
    }
    let moments = textureSampleLevel(
        local_shadow_moments,
        local_shadow_sampler,
        uv,
        i32(slot * 6u + face),
        0.0,
    );
    let receiver = local_evsm_moment(ndc.z - 0.0015);
    return local_evsm_visibility(moments.x, moments.y, receiver);
}

// Samples the CPU light grid: rgb is the local-light fill, a is the sky
// visibility. Positions outside the volume fall back to no fill and open sky.
fn sample_light_grid(world: vec3<f32>, normal: vec3<f32>) -> vec4<f32> {
    if frame.light_grid_dims.w < 0.5 {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    let point = world + normal * frame.light_grid_params.y;
    let coordinate = (point - frame.light_grid_origin.xyz) * frame.light_grid_origin.w;
    let dimensions = frame.light_grid_dims.xyz;
    if coordinate.x < 0.0 || coordinate.y < 0.0 || coordinate.z < 0.0 {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    if coordinate.x > dimensions.x || coordinate.y > dimensions.y || coordinate.z > dimensions.z {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    return textureSampleLevel(light_grid, light_grid_sampler, coordinate / dimensions, 0.0);
}

fn froxel_index(pixel: vec2<f32>, world: vec3<f32>) -> u32 {
    let tiles_x = max(u32(frame.cluster_params.x + 0.5), 1u);
    let tiles_y = max(u32(frame.cluster_params.y + 0.5), 1u);
    let slices = max(u32(frame.cluster_params.z + 0.5), 1u);
    let tile_x = clamp(
        u32(pixel.x * frame.screen_size.z * f32(tiles_x)),
        0u,
        tiles_x - 1u,
    );
    let tile_y = clamp(
        u32(pixel.y * frame.screen_size.w * f32(tiles_y)),
        0u,
        tiles_y - 1u,
    );
    let distance = max(length(world - frame.camera_position.xyz), frame.cluster_depth.x);
    let ratio = clamp(
        log(distance / frame.cluster_depth.x) / frame.cluster_depth.z,
        0.0,
        1.0,
    );
    let slice = min(u32(ratio * f32(slices)), slices - 1u);
    return tile_x + tiles_x * (tile_y + tiles_y * slice);
}

fn ambient_irradiance(normal: vec3<f32>, ao: f32, skylight: f32) -> vec3<f32> {
    let technology = i32(frame.lighting_params.z + 0.5);
    let shift = frame.lighting_params.y
        * (frame.color_shift_top.rgb * max(normal.y, 0.0)
            + frame.color_shift_bottom.rgb * max(-normal.y, 0.0))
        * 0.25;
    var ambient: vec3<f32>;
    // Every lighting tier uses the same indoor/outdoor ambient split. With a
    // light grid the sky visibility scales only the outdoor part.
    if frame.light_grid_dims.w < 0.5 {
        let base = select(
            max(frame.outdoor_ambient.rgb, frame.ambient.rgb),
            frame.ambient.rgb,
            frame.outdoor_ambient.w < 0.5,
        );
        ambient = base * frame.ambient.w * ao;
    } else {
        let indoor = frame.ambient.rgb;
        let outdoor = select(
            max(frame.outdoor_ambient.rgb, indoor),
            indoor,
            frame.outdoor_ambient.w < 0.5,
        );
        let sky = clamp(skylight, 0.0, 1.0);
        ambient = (indoor + max(outdoor - indoor, vec3<f32>(0.0)) * sky)
            * frame.ambient.w * ao;
    }
    var sky_scale = 1.0;
    if frame.light_grid_dims.w >= 0.5 {
        sky_scale = clamp(skylight, 0.0, 1.0);
    }
    ambient = ambient + sky_irradiance(normal) * frame.atmosphere_params.y * sky_scale;
    return min(ambient, vec3<f32>(frame.lighting_params.w)) + shift;
}

fn local_radiance(light: LocalLight, point: vec3<f32>) -> f32 {
    let offset = point - light.position.xyz;
    let distance = length(offset);
    let range = max(light.position.w, 0.0);
    if range <= 0.0 || distance >= range {
        return 0.0;
    }
    let mode = u32(frame.lighting_params.x + 0.5);
    let ratio = distance / range;
    if mode == 0u {
        let value = 1.0 - ratio * ratio;
        return clamp(value * value, 0.0, 1.0);
    }
    let value = 1.0 - ratio * ratio * ratio * ratio;
    return clamp(value * value / max(distance * distance, 1.0), 0.0, 1.0);
}

fn environment_radiance(direction: vec3<f32>, sun_direction: vec3<f32>, moon_direction: vec3<f32>) -> vec3<f32> {
    if frame.sky_celestial.z >= 0.5 {
        let rotated = normalize(frame.sky_orientation * direction);
        let sample = textureSampleLevel(env_cube, sky_sampler, rotated, 0.0).rgb;
        return sample * sample;
    }
    return procedural_sky(
        direction,
        sun_direction,
        moon_direction,
        frame.sun_color.rgb,
        frame.sun_direction.w,
        frame.moon_direction.w,
        frame.sky_params.x,
        frame.sky_params.y,
        frame.sky_celestial.x,
        frame.sky_celestial.y,
    );
}

/// The world-space tiling ratios of the side and bottom terrain projections
/// relative to the top map. The reference `materials.json` gives every
/// terrain material a `texture_top`/`texture_side`/`texture_bottom` `tiling`;
/// 1.25x and 0.556x are the common ratios (docs/spec/render.md 2.15).
const TERRAIN_SIDE_TILING_RATIO: f32 = 1.25;
const TERRAIN_BOTTOM_TILING_RATIO: f32 = 0.556;
/// How strongly a projection's own luminance biases the normal weights.
const TERRAIN_HEIGHT_BLEND: f32 = 0.35;

/// The side projection: the dominant vertical plane, like the reference's
/// per-vertex side UV basis.
fn terrain_side_uv(world: vec3<f32>, normal: vec3<f32>, studs: f32) -> vec2<f32> {
    let scale = max(studs, 0.05);
    if abs(normal.x) >= abs(normal.z) {
        return world.zy / scale;
    }
    return world.xy / scale;
}

/// The top/side/bottom blend: normal weights, biased by each projection's
/// height (its sampled luminance), then normalised.
fn terrain_projection_weights(
    normal: vec3<f32>,
    top: vec3<f32>,
    side: vec3<f32>,
    bottom: vec3<f32>,
) -> vec3<f32> {
    let up = max(normal.y, 0.0);
    let down = max(-normal.y, 0.0);
    let lateral = 1.0 - abs(normal.y);
    let heights = vec3<f32>(luminance(top), luminance(side), luminance(bottom));
    let biased = bias_height(heights);
    var weights = vec3<f32>(up, lateral, down) * biased;
    let total = weights.x + weights.y + weights.z;
    if total <= 1.0e-5 {
        return vec3<f32>(1.0, 0.0, 0.0);
    }
    return weights / total;
}

fn bias_height(heights: vec3<f32>) -> vec3<f32> {
    return mix(vec3<f32>(1.0), heights, TERRAIN_HEIGHT_BLEND);
}

/// Samples the three terrain projections of one material tile.
fn terrain_project(
    layer: f32,
    world: vec3<f32>,
    normal: vec3<f32>,
    studs: f32,
) -> vec3<f32> {
    let side_studs = studs * TERRAIN_SIDE_TILING_RATIO;
    let bottom_studs = studs * TERRAIN_BOTTOM_TILING_RATIO;
    let top = sample_atlas(material_diffuse, material_sampler, layer, world.xz / studs).rgb;
    let side = sample_atlas(
        terrain_side,
        material_sampler,
        layer,
        terrain_side_uv(world, normal, side_studs),
    ).rgb;
    let bottom = sample_atlas(
        terrain_bottom,
        material_sampler,
        layer,
        world.xz / bottom_studs,
    ).rgb;
    let weights = terrain_projection_weights(normal, top, side, bottom);
    return top * weights.x + side * weights.y + bottom * weights.z;
}

/// Two scrolling samples of the water normal tile, combined into a world
/// tangent-space normal for a horizontal water surface.
fn water_surface_normal(position: vec3<f32>, layer: f32) -> vec3<f32> {
    let time = frame.water_params.w;
    let scale = max(draw.texture_params.y, 0.05);
    let first = sample_atlas(
        material_normal,
        material_sampler,
        layer,
        position.xz / scale + vec2<f32>(time * 0.013, time * 0.009),
    ).rgb * 2.0 - 1.0;
    let second = sample_atlas(
        material_normal,
        material_sampler,
        layer,
        position.xz / (scale * 1.7) - vec2<f32>(time * 0.007, time * 0.017),
    ).rgb * 2.0 - 1.0;
    let combined = normalize(first + second);
    return normalize(vec3<f32>(combined.x, combined.z * 1.5, combined.y));
}

@fragment
fn fs_main(input: VertexOutput, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    var n = normalize(select(input.world_normal, -input.world_normal, !front_facing));
    // Planar projection uses the geometric normal. Using the normal-mapped
    // normal makes the projection axis flip per texel on noisy maps, which
    // reads as horizontal bands on a terrain slope.
    let base_normal = n;
    let water = draw.flags.x != 0u;
    let material_scale = max(draw.texture_params.y, 0.05);
    if water {
        // The reference water detail is a perturbation of the flat surface,
        // not a replacement for it; the opposite weighting reads as foam.
        n = normalize(n + water_surface_normal(input.world_position, draw.texture_params.x) * 0.35);
    } else {
        n = planar_atlas_normal(
            material_normal,
            material_sampler,
            input.material,
            input.world_position,
            base_normal,
            material_scale,
        );
    }
    let v = normalize(frame.camera_position.xyz - input.world_position);
    // Terrain palette colours are gamma-2 encoded like part colours.
    var albedo = input.color * input.color;
    var specular_balance = 1.0;
    var metalness = draw.material.y;
    if !water {
        // The reference routes solid terrain through three projections
        // (`SmoothClusterFSUnified` samples its albedo atlas three times with
        // the per-vertex top/side/bottom weights). The material's diffuse tile
        // is the top map; side and bottom come from their own atlases when the
        // pack provides them.
        let diffuse = terrain_project(
            input.material,
            input.world_position,
            base_normal,
            material_scale,
        );
        albedo = albedo * diffuse * diffuse;
        let orm = sample_atlas(
            material_specular,
            material_sampler,
            input.material,
            planar_uv(input.world_position, base_normal, material_scale),
        );
        specular_balance = mix(0.5, 1.5, orm.r);
        metalness = clamp(orm.b, 0.0, 1.0);
    }
    var diffuse_energy = vec3<f32>(0.0);
    let sun_shadow = shadow_factor(input.world_position, n);
    let sun_direction = normalize(frame.sun_direction.xyz);
    let sun_n_dot_l = max(dot(n, sun_direction), 0.0);
    diffuse_energy = diffuse_energy + frame.sun_radiance.rgb * sun_n_dot_l * sun_shadow;
    let moon_direction = normalize(frame.moon_direction.xyz);
    diffuse_energy = diffuse_energy + frame.moon_radiance.rgb * max(dot(n, moon_direction), 0.0);
    if frame.cluster_params.w >= 0.5 {
        let froxel = froxel_index(input.clip_position.xy, input.world_position);
        let range = cluster_ranges[froxel];
        let first = range.x;
        let count = min(range.y, u32(frame.cluster_depth.w + 0.5));
        for (var k = 0u; k < count; k = k + 1u) {
            let light = lights[cluster_indices[first + k]];
            let radiance = local_radiance(light, input.world_position);
            if radiance <= 0.0 {
                continue;
            }
            // The surface term needs the direction towards the light.
            let direction = normalize(
                light.position.xyz - input.world_position + vec3<f32>(0.0, 0.0, 1.0e-6)
            );
            var local_visibility = 1.0;
            if light.padding.x >= 0.0 {
                local_visibility = local_shadow_factor(
                    u32(light.padding.x + 0.5),
                    input.world_position,
                    n,
                    light.position.xyz,
                );
            }
            diffuse_energy = diffuse_energy
                + light.color.rgb * radiance * max(dot(n, direction), 0.0) * local_visibility;
        }
    } else {
        let count = min(frame.light_count.x, 32u);
        for (var i = 0u; i < count; i = i + 1u) {
            let light = lights[i];
            let radiance = local_radiance(light, input.world_position);
            if radiance <= 0.0 {
                continue;
            }
            // The surface term needs the direction towards the light.
            let direction = normalize(
                light.position.xyz - input.world_position + vec3<f32>(0.0, 0.0, 1.0e-6)
            );
            var local_visibility = 1.0;
            if light.padding.x >= 0.0 {
                local_visibility = local_shadow_factor(
                    u32(light.padding.x + 0.5),
                    input.world_position,
                    n,
                    light.position.xyz,
                );
            }
            diffuse_energy = diffuse_energy
                + light.color.rgb * radiance * max(dot(n, direction), 0.0) * local_visibility;
        }
    }
    let grid = sample_light_grid(input.world_position, n);
    if frame.light_grid_dims.w >= 0.5 {
        diffuse_energy = diffuse_energy + grid.rgb * frame.light_grid_params.x;
    }
    let diffuse = albedo * (1.0 - metalness) * diffuse_energy;
    // Water is not in the depth prepass (and is transparent), so it keeps
    // the open ambient instead of borrowing the background's openness.
    var ao = 1.0;
    if !water {
        ao = textureSampleLevel(
            ambient_occlusion,
            ambient_occlusion_sampler,
            input.clip_position.xy / vec2<f32>(textureDimensions(ambient_occlusion)),
            0.0,
        ).r;
    }
    var shaded = diffuse + albedo * (1.0 - metalness) * ambient_irradiance(n, ao, grid.a);
    if water {
        // The reference water Fresnel: strong reflection at grazing angles,
        // about 0.3 looking straight down, scaled by WaterReflectance.
        let fresnel = clamp(0.78 - 2.5 * abs(dot(n, v)), 0.0, 1.0) + 0.3;
        let reflected = environment_radiance(reflect(-v, n), sun_direction, moon_direction);
        let reflectance = clamp(draw.material.z, 0.0, 1.0) * clamp(fresnel, 0.0, 1.0);
        shaded = mix(shaded, reflected, reflectance);
    }
    let distance = length(input.world_position - frame.camera_position.xyz);
    if frame.fog_params.y >= 0.5 {
        let x = max(0.0, distance - frame.fog_params.z);
        let tau = frame.fog_params.w * x / 1000.0;
        let scatter = clamp((1.0 - exp(-tau)) * (1.0 - frame.atmosphere_color.w), 0.0, 1.0);
        shaded = mix(shaded, frame.atmosphere_color.rgb, scatter);
    } else {
        let visibility = fog_visibility(distance, frame.fog_params.x, frame.fog_color.w);
        shaded = apply_fog(shaded, frame.fog_color.rgb, visibility);
    }
    let opacity = draw.albedo.w;
    let exposure = frame.camera_position.w;
    return vec4<f32>(shaded * exposure * opacity, opacity);
}
