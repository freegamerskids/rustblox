// Mesh pass: opaque, transparent and additive surfaces.
//
// The shading model is the canonical rustblox choice in
// docs/spec/rendering.md section 3.10: Lambert diffuse, GGX/Smith/Schlick
// specular, the sun and moon, the capped local-light list, ambient terms,
// reflectance, then fog or atmosphere. Tangent-space normal maps, the
// roughness/metalness/emissive maps of a SurfaceAppearance and the partial
// transmittance of the sun shadow map are applied here.

struct LocalLight {
    position: vec4<f32>,   // xyz emitter position, w range in studs
    axis: vec4<f32>,       // xyz emission axis, w full cone angle in degrees
    color: vec4<f32>,      // rgb radiance (colour times brightness), w kind
    corner: vec4<f32>,     // surface light: xyz world face corner, w sample count
    u_axis: vec4<f32>,     // surface light: xyz world +u, w face width
    v_axis: vec4<f32>,     // surface light: xyz world +v, w face height
    padding: vec4<f32>,
};

struct FrameUniforms {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    camera_position: vec4<f32>,      // xyz, w exposure scale
    sun_direction: vec4<f32>,        // xyz, w visibility
    moon_direction: vec4<f32>,       // xyz, w visibility
    sun_radiance: vec4<f32>,         // rgb
    moon_radiance: vec4<f32>,        // rgb
    sun_color: vec4<f32>,            // rgb
    ambient: vec4<f32>,              // rgb, w ambient-occlusion intensity
    outdoor_ambient: vec4<f32>,      // rgb, w global-shadows flag
    color_shift_top: vec4<f32>,      // rgb
    color_shift_bottom: vec4<f32>,   // rgb
    fog_color: vec4<f32>,            // rgb, w fog exp2 start term
    fog_params: vec4<f32>,           // fog exp2 scale, atmosphere present, atmosphere start, density
    atmosphere_color: vec4<f32>,     // rgb, w offset
    atmosphere_decay: vec4<f32>,     // rgb, w glare
    atmosphere_params: vec4<f32>,    // haze, environment diffuse scale, environment specular scale, specular flag
    shadow_params: vec4<f32>,        // filter radius texels, shadow enabled, texel size, normal bias
    light_view_proj: mat4x4<f32>,
    light_count: vec4<u32>,          // x local light count
    lighting_params: vec4<f32>,      // attenuation mode, brightness, technology, ambient maximum
    sky_params: vec4<f32>,           // sun cos radius, moon cos radius, sky tint bottom blue, specular flag
    water_params: vec4<f32>,         // wave size, wave speed per minute, reflectance, time
    sky_orientation: mat3x3<f32>,    // inverse SkyboxOrientation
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
    albedo: vec4<f32>,       // rgb, w opacity
    material: vec4<f32>,     // roughness, metalness, reflectance, reflection response
    emission: vec4<f32>,     // rgb, w unlit flag
    emissive: vec4<f32>,     // SurfaceAppearance emissive tint rgb, w strength
    flags: vec4<u32>,        // double sided, additive, map mask, alpha mode
    texture_params: vec4<f32>,  // x material tile, y studs per tile, z uv mode, w unused
};

// The local shadow slots: six view-projection matrices per slot (one per
// point-light cube face; a spot light uses the first) and one parameter row
// per slot. `params.x` is the face count (0 for an unused slot).
struct LocalShadowUniforms {
    transform: array<mat4x4<f32>, 12>,
    params: array<vec4<f32>, 2>,
};

@group(0) @binding(0) var<uniform> frame: FrameUniforms;
@group(0) @binding(1) var<storage, read> lights: array<LocalLight>;
@group(0) @binding(2) var shadow_map: texture_depth_2d;
@group(0) @binding(3) var shadow_sampler: sampler;
@group(0) @binding(4) var shadow_transmittance: texture_2d<f32>;
@group(0) @binding(5) var shadow_transmittance_sampler: sampler;
@group(0) @binding(6) var env_cube: texture_cube<f32>;
@group(0) @binding(7) var sky_sampler: sampler;
@group(0) @binding(8) var sun_texture: texture_2d<f32>;
@group(0) @binding(9) var moon_texture: texture_2d<f32>;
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
@group(0) @binding(16) var<uniform> local_shadows: LocalShadowUniforms;
@group(0) @binding(17) var local_shadow_moments: texture_2d_array<f32>;
@group(0) @binding(18) var local_shadow_sampler: sampler;
@group(2) @binding(0) var albedo_texture: texture_2d<f32>;
@group(2) @binding(1) var albedo_sampler: sampler;
@group(2) @binding(2) var normal_texture: texture_2d<f32>;
@group(2) @binding(3) var roughness_texture: texture_2d<f32>;
@group(2) @binding(4) var metalness_texture: texture_2d<f32>;
@group(2) @binding(5) var emissive_texture: texture_2d<f32>;
@group(2) @binding(6) var surface_sampler: sampler;

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) tangent: vec4<f32>,
};

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) world_tangent: vec3<f32>,
    @location(4) tangent_handedness: f32,
};

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {
    let world = draw.model * vec4<f32>(input.position, 1.0);
    var output: VertexOutput;
    output.clip_position = frame.view_proj * world;
    output.world_position = world.xyz;
    output.world_normal = normalize(draw.normal_matrix * input.normal);
    output.uv = input.uv;
    output.world_tangent = normalize(draw.normal_matrix * input.tangent.xyz);
    output.tangent_handedness = select(-1.0, 1.0, input.tangent.w >= 0.0);
    return output;
}

// Detiling for world-space tiled material maps.
//
// Behavioural model from the reference's `DefaultUnifiedDetiledFS` and
// `DefaultUnifiedDetiledDitheredFS` (docs/spec/render.md section 1): the
// tiled UV is displaced by a per-cell pseudo-random offset and the two
// nearest cell levels are cross-faded,
//
//   noise = noiseMap(uv * noiseScale) * 8;  n = floor(noise)
//   uv    = mix(uv + sin(vec2(3, 7) * n), uv + sin(vec2(3, 7) * (n + 1)),
//               fract(noise))
//
// which breaks the repeat without a second texture set. rustblox has no
// committed noise map, so the cell field is hashed value noise with the same
// eight levels and cross-fade weight, and the +-1-tile offsets are the
// reference's own sine construction.
const DETILE_LEVELS: f32 = 8.0;
const DETILE_NOISE_SCALE: f32 = 0.25;

/// Smooth value noise over a 1/noiseScale-stud lattice.
fn detile_noise(uv: vec2<f32>) -> f32 {
    let p = uv * DETILE_NOISE_SCALE;
    let cell = floor(p);
    let fraction = fract(p);
    let eased = fraction * fraction * (3.0 - 2.0 * fraction);
    let a = hash21(cell);
    let b = hash21(cell + vec2<f32>(1.0, 0.0));
    let c = hash21(cell + vec2<f32>(0.0, 1.0));
    let d = hash21(cell + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, eased.x), mix(c, d, eased.x), eased.y);
}

/// The detiled form of a tiled UV in tile units.
fn detile_uv(uv: vec2<f32>) -> vec2<f32> {
    let noise = detile_noise(uv) * DETILE_LEVELS;
    let level = floor(noise);
    let weight = fract(noise);
    let near = sin(vec2<f32>(3.0, 7.0) * level);
    let far = sin(vec2<f32>(3.0, 7.0) * (level + 1.0));
    return uv + mix(near, far, vec2<f32>(weight));
}

/// The world-space planar normal of a material tile, rebuilt from a tangent
/// normal sample. Same reconstruction as `planar_atlas_normal`.
fn planar_normal_from_sample(sample: vec3<f32>, normal: vec3<f32>) -> vec3<f32> {
    let absolute = abs(normal);
    if absolute.y >= absolute.x && absolute.y >= absolute.z {
        return normalize(vec3<f32>(sample.x, sample.z * sign(normal.y), sample.y));
    }
    if absolute.x >= absolute.z {
        return normalize(vec3<f32>(sample.z * sign(normal.x), sample.y, sample.x));
    }
    return normalize(vec3<f32>(sample.x, sample.y, sample.z * sign(normal.z)));
}

fn detiled_albedo_atlas(
    atlas: texture_2d_array<f32>,
    atlas_sampler: sampler,
    layer: f32,
    world: vec3<f32>,
    normal: vec3<f32>,
    studs: f32,
) -> vec3<f32> {
    return sample_atlas(atlas, atlas_sampler, layer, detile_uv(planar_uv(world, normal, studs))).rgb;
}

fn detiled_albedo_plain(
    image: texture_2d<f32>,
    image_sampler: sampler,
    world: vec3<f32>,
    normal: vec3<f32>,
    studs: f32,
) -> vec3<f32> {
    let uv = fract(detile_uv(planar_uv(world, normal, studs)));
    return textureSampleLevel(image, image_sampler, uv, 0.0).rgb;
}

fn detiled_normal_atlas(
    atlas: texture_2d_array<f32>,
    atlas_sampler: sampler,
    layer: f32,
    world: vec3<f32>,
    normal: vec3<f32>,
    studs: f32,
) -> vec3<f32> {
    let uv = detile_uv(planar_uv(world, normal, studs));
    return planar_normal_from_sample(sample_atlas(atlas, atlas_sampler, layer, uv).rgb * 2.0 - 1.0, normal);
}

fn detiled_normal_plain(
    image: texture_2d<f32>,
    image_sampler: sampler,
    world: vec3<f32>,
    normal: vec3<f32>,
    studs: f32,
) -> vec3<f32> {
    let uv = fract(detile_uv(planar_uv(world, normal, studs)));
    let sample = textureSampleLevel(image, image_sampler, uv, 0.0).rgb * 2.0 - 1.0;
    return planar_normal_from_sample(sample, normal);
}

fn falloff(mode: u32, range: f32, distance: f32) -> f32 {
    let r = clamp(range, 0.0, 120.0);
    if r <= 0.0 {
        return 0.0;
    }
    if distance >= r {
        return 0.0;
    }
    let ratio = distance / r;
    if mode == 0u {
        let value = 1.0 - ratio * ratio;
        return clamp(value * value, 0.0, 1.0);
    }
    if distance <= 0.0 {
        return 1.0;
    }
    let value = 1.0 - ratio * ratio * ratio * ratio;
    return clamp(value * value / max(distance * distance, 1.0), 0.0, 1.0);
}

fn spot_cone(angle_degrees: f32, cos_theta: f32) -> f32 {
    let angle = max(clamp(angle_degrees, 0.0, 180.0), 1.0);
    let alpha = radians(angle * 0.5);
    let beta = max(alpha - radians(5.0), 0.0);
    let cos_alpha = cos(alpha);
    let cos_beta = cos(beta);
    let denominator = cos_beta - cos_alpha;
    if denominator <= 1.0e-6 {
        return select(0.0, 1.0, cos_theta >= cos_alpha);
    }
    let t = clamp((cos_theta - cos_alpha) / denominator, 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn surface_sample(light: LocalLight, point: vec3<f32>, mode: u32, u: f32, v: f32) -> f32 {
    let origin = light.corner.xyz
        + light.u_axis.xyz * (light.u_axis.w * u)
        + light.v_axis.xyz * (light.v_axis.w * v);
    let normal = -cross(light.u_axis.xyz, light.v_axis.xyz);
    let offset = point - origin;
    let distance = length(offset);
    let direction = select(normal, offset / max(distance, 1.0e-6), distance > 1.0e-6);
    let cos_theta = dot(direction, normal);
    return falloff(mode, light.position.w, distance) * spot_cone(light.axis.w, cos_theta);
}

fn local_light_direction(light: LocalLight, point: vec3<f32>) -> vec3<f32> {
    let kind = u32(light.color.w + 0.5);
    if kind == 2u {
        let offset = point - light.corner.xyz;
        let u = clamp(dot(offset, light.u_axis.xyz), 0.0, light.u_axis.w);
        let v = clamp(dot(offset, light.v_axis.xyz), 0.0, light.v_axis.w);
        let closest = light.corner.xyz + light.u_axis.xyz * u + light.v_axis.xyz * v;
        return normalize(point - closest + vec3<f32>(0.0, 0.0, 1.0e-6));
    }
    return normalize(point - light.position.xyz + vec3<f32>(0.0, 0.0, 1.0e-6));
}

fn local_light_radiance(light: LocalLight, point: vec3<f32>, mode: u32) -> f32 {
    let kind = u32(light.color.w + 0.5);
    if kind == 2u {
        let use_grid = light.corner.w >= 9.0;
        if use_grid {
            var total = 0.0;
            for (var i = 0u; i < 3u; i = i + 1u) {
                for (var j = 0u; j < 3u; j = j + 1u) {
                    total = total + surface_sample(
                        light,
                        point,
                        mode,
                        0.25 + 0.25 * f32(i),
                        0.25 + 0.25 * f32(j),
                    );
                }
            }
            return total / 9.0;
        }
        return surface_sample(light, point, mode, 0.5, 0.5);
    }
    let axis = normalize(light.axis.xyz);
    let offset = point - light.position.xyz;
    let distance = length(offset);
    let direction = select(axis, offset / max(distance, 1.0e-6), distance > 1.0e-6);
    let fall = falloff(mode, light.position.w, distance);
    if kind == 0u {
        return fall;
    }
    return fall * spot_cone(light.axis.w, dot(direction, axis));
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
    // The reference shadow map stores exponential moments of the light-space
    // depth and reconstructs visibility with the Chebyshev bound; the taps
    // here stand in for its separable moment blur. Transparent casters keep
    // working through the separate transmittance target.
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

// Local-light visibility at one receiver, reconstructed from the blurred
// positive EVSM moments of the light's shadow map. The normal and depth
// biases match `LOCAL_SHADOW_NORMAL_BIAS` and `LOCAL_SHADOW_DEPTH_BIAS` in
// rbx-render's local_shadow module; they keep a contact shadow attached
// (peter-panning under a tenth of a stud) without receiver acne.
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
// visibility. Positions outside the volume fall back to no fill and open sky,
// matching the reference shaders' out-of-bounds branch.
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

// The froxel a fragment selects: screen tile plus an exponential radial slice.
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
    // The indoor/outdoor split is not a function of the lighting tier:
    // `OutdoorAmbient` lights surfaces open to the sky in every technology,
    // and `GlobalShadows = false` removes the split. With a light grid the
    // sky visibility scales only the outdoor part, as the reference does with
    // `AmbientColorNoIBL + SkyAmbientNoIBL * skylight`.
    // The screen-space occlusion factor scales the flat ambient only; sky
    // irradiance is added after it.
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
    // EnvironmentDiffuseScale adds the sky's diffuse irradiance, as the
    // reference's ambient cube does for Future materials.
    var sky_scale = 1.0;
    if frame.light_grid_dims.w >= 0.5 {
        sky_scale = clamp(skylight, 0.0, 1.0);
    }
    ambient = ambient + sky_irradiance(normal) * frame.atmosphere_params.y * sky_scale;
    // The reference clamps the ambient sum at LightConfig0.w before it is
    // multiplied by the albedo.
    return min(ambient, vec3<f32>(frame.lighting_params.w)) + shift;
}

/// The radiance arriving from `direction`: the real skybox when the host
/// supplied one, the procedural gradient otherwise.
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

@fragment
fn fs_main(input: VertexOutput, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    let technology = i32(frame.lighting_params.z + 0.5);
    let unlit = draw.emission.w >= 0.5;
    let additive = draw.flags.y != 0u;
    let map_mask = draw.flags.z;
    let has_surface = (map_mask & 16u) != 0u;
    let has_variant = (map_mask & 32u) != 0u;
    let has_atlas = (map_mask & 64u) != 0u;
    let alpha_mode = draw.flags.w;
    let atlas_layer = draw.texture_params.x;
    let material_scale = max(draw.texture_params.y, 0.05);
    let face = select(-1.0, 1.0, front_facing);
    var n = normalize(input.world_normal) * face;
    // Planar projection must use the geometric normal; normal-map detail must
    // not choose the projection axis per texel.
    let base_normal = n;
    if has_surface && (map_mask & 1u) != 0u {
        let tangent_sample = textureSample(normal_texture, surface_sampler, input.uv).rgb * 2.0 - 1.0;
        var tangent = input.world_tangent - n * dot(n, input.world_tangent);
        if dot(tangent, tangent) < 1.0e-10 {
            tangent = select(
                vec3<f32>(1.0, 0.0, 0.0),
                vec3<f32>(0.0, 1.0, 0.0),
                abs(n.x) > 0.9,
            );
        }
        tangent = normalize(tangent);
        let bitangent = normalize(cross(n, tangent)) * input.tangent_handedness;
        n = normalize(
            tangent * tangent_sample.x + bitangent * tangent_sample.y + n * tangent_sample.z
        );
    } else if has_variant && (map_mask & 1u) != 0u {
        n = detiled_normal_plain(
            normal_texture,
            surface_sampler,
            input.world_position,
            base_normal,
            material_scale,
        );
    } else if has_atlas && (map_mask & 1u) != 0u {
        n = detiled_normal_atlas(
            material_normal,
            material_sampler,
            atlas_layer,
            input.world_position,
            n,
            material_scale,
        );
    }
    let v = normalize(frame.camera_position.xyz - input.world_position);
    var sampled: vec4<f32>;
    // A decal whose texture tiles on its face (`Texture.StudsPerTileU/V`)
    // reaches this branch with UVs in tile units; it detiles like the
    // reference's decal path does. Part textures stretch once across the face
    // and are sampled as authored.
    let detile_surface = draw.texture_params.w >= 0.5;
    if has_atlas {
        sampled = vec4<f32>(
            detiled_albedo_atlas(
                material_diffuse,
                material_sampler,
                atlas_layer,
                input.world_position,
                base_normal,
                material_scale,
            ),
            1.0,
        );
    } else if has_variant {
        sampled = vec4<f32>(
            detiled_albedo_plain(
                albedo_texture,
                albedo_sampler,
                input.world_position,
                base_normal,
                material_scale,
            ),
            1.0,
        );
    } else if detile_surface {
        sampled = textureSample(albedo_texture, albedo_sampler, fract(detile_uv(input.uv)));
    } else {
        sampled = textureSample(albedo_texture, albedo_sampler, input.uv);
    }
    // Authored colours and colour maps are gamma-2 encoded; the reference
    // material shaders decode them with `(2 * colour)^2`.
    let encoded = draw.albedo.rgb * sampled.rgb;
    var albedo = encoded * encoded;
    var surface_alpha = 1.0;
    if has_surface {
        // SurfaceAppearance.AlphaMode:
        // 0 Overlay ignores alpha, 1 Transparency uses it (with an alpha test
        // on the opaque path), 2 TintMask scales the tint, 3 Opaque ignores it.
        if alpha_mode == 2u {
            albedo = albedo * sampled.a;
        } else if alpha_mode == 1u {
            if draw.albedo.w > 0.98 {
                if sampled.a < 0.5 {
                    discard;
                }
            } else {
                surface_alpha = sampled.a;
            }
        }
    } else {
        surface_alpha = sampled.a;
    }
    let opacity = draw.albedo.w * surface_alpha;
    var roughness = draw.material.x;
    var metalness = draw.material.y;
    if has_surface && (map_mask & 2u) != 0u {
        // The reference remaps the roughness map's green channel into
        // [0.089, 1] so a black texel is not a perfect mirror.
        roughness = 0.089 + 0.911 * textureSample(roughness_texture, surface_sampler, input.uv).g;
    } else if has_variant && (map_mask & 2u) != 0u {
        let uv = fract(detile_uv(planar_uv(input.world_position, base_normal, material_scale)));
        roughness = 0.089
            + 0.911 * textureSampleLevel(roughness_texture, surface_sampler, uv, 0.0).g;
    }
    if has_surface && (map_mask & 4u) != 0u {
        metalness = textureSample(metalness_texture, surface_sampler, input.uv).b;
    } else if has_variant && (map_mask & 4u) != 0u {
        let uv = fract(detile_uv(planar_uv(input.world_position, base_normal, material_scale)));
        metalness = textureSampleLevel(metalness_texture, surface_sampler, uv, 0.0).b;
    }
    var specular_balance = 1.0;
    if has_atlas {
        let orm = sample_atlas(
            material_specular,
            material_sampler,
            atlas_layer,
            detile_uv(planar_uv(input.world_position, base_normal, material_scale)),
        );
        specular_balance = mix(0.5, 1.5, orm.r);
        // The ORM atlas stores roughness in green and metalness in blue with
        // the same reference roughness remap used by SurfaceAppearance.
        roughness = clamp(0.089 + 0.911 * orm.g, 0.02, 1.0);
        metalness = clamp(orm.b, 0.0, 1.0);
    }
    roughness = clamp(roughness, 0.02, 1.0);
    metalness = clamp(metalness, 0.0, 1.0);
    let n_dot_v = max(dot(n, v), 1.0e-4);
    var emission = draw.emission.rgb;
    if has_surface && (map_mask & 8u) != 0u {
        let mask = textureSample(emissive_texture, surface_sampler, input.uv).r;
        emission = emission + draw.emissive.rgb * mask * draw.emissive.w;
    } else if has_variant && (map_mask & 8u) != 0u {
        let uv = fract(detile_uv(planar_uv(input.world_position, base_normal, material_scale)));
        let mask = textureSampleLevel(emissive_texture, surface_sampler, uv, 0.0).r;
        emission = emission + draw.emissive.rgb * mask * draw.emissive.w;
    }
    let grid = sample_light_grid(input.world_position, n);
    var shaded = emission;
    if additive {
        shaded = draw.emission.rgb;
    } else if !unlit {
        let sun_direction = normalize(frame.sun_direction.xyz);
        let moon_direction = normalize(frame.moon_direction.xyz);
        let sun_shadow = shadow_factor(input.world_position, n);
        let sun_n_dot_l = dot(n, sun_direction);
        let moon_n_dot_l = max(dot(n, moon_direction), 0.0);
        let specular_enabled = frame.sky_params.w >= 0.5;
        let f0 = mix(vec3<f32>(0.04), albedo, metalness);
        var diffuse_energy = vec3<f32>(0.0);
        var specular_energy = vec3<f32>(0.0);
        if technology == 0 || technology == 2 {
            // Compatibility and Legacy wrap the sun term and draw no specular.
            let wrapped = max(0.0, (sun_n_dot_l + 0.2) / 1.2);
            diffuse_energy = diffuse_energy + frame.sun_radiance.rgb * wrapped * sun_shadow;
        } else {
            let n_dot_l = max(sun_n_dot_l, 0.0);
            diffuse_energy = diffuse_energy + frame.sun_radiance.rgb * n_dot_l * sun_shadow;
            if specular_enabled {
                specular_energy = specular_energy
                    + reference_specular(n, v, sun_direction, f0, roughness, n_dot_l)
                        * frame.sun_radiance.rgb * sun_shadow;
            }
        }
        diffuse_energy = diffuse_energy + frame.moon_radiance.rgb * moon_n_dot_l;
        if specular_enabled {
            specular_energy = specular_energy
                + reference_specular(n, v, moon_direction, f0, roughness, moon_n_dot_l)
                    * frame.moon_radiance.rgb;
        }
        let mode = u32(frame.lighting_params.x + 0.5);
        if frame.cluster_params.w >= 0.5 {
            // Froxel cluster list: every light reachable from this view cell,
            // independent of the old global cap.
            let froxel = froxel_index(input.clip_position.xy, input.world_position);
            let range = cluster_ranges[froxel];
            let first = range.x;
            let count = min(range.y, u32(frame.cluster_depth.w + 0.5));
            for (var k = 0u; k < count; k = k + 1u) {
                let light = lights[cluster_indices[first + k]];
                let radiance = local_light_radiance(light, input.world_position, mode);
                if radiance <= 0.0 {
                    continue;
                }
                // The surface term needs the direction towards the light.
                let direction = -local_light_direction(light, input.world_position);
                let n_dot_l = max(dot(n, direction), 0.0);
                if n_dot_l <= 0.0 {
                    continue;
                }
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
                    + light.color.rgb * radiance * n_dot_l * local_visibility;
                let local_specular = technology == 4 || technology == 5;
                if local_specular && specular_enabled {
                    specular_energy = specular_energy
                        + reference_specular(n, v, direction, f0, roughness, n_dot_l)
                            * light.color.rgb * radiance * local_visibility;
                }
            }
        } else {
            let count = min(frame.light_count.x, 32u);
            for (var i = 0u; i < count; i = i + 1u) {
                let light = lights[i];
                let radiance = local_light_radiance(light, input.world_position, mode);
                if radiance <= 0.0 {
                    continue;
                }
                // The surface term needs the direction towards the light.
                let direction = -local_light_direction(light, input.world_position);
                let n_dot_l = max(dot(n, direction), 0.0);
                if n_dot_l <= 0.0 {
                    continue;
                }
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
                    + light.color.rgb * radiance * n_dot_l * local_visibility;
                let local_specular = technology == 4 || technology == 5;
                if local_specular && specular_enabled {
                    specular_energy = specular_energy
                        + reference_specular(n, v, direction, f0, roughness, n_dot_l)
                            * light.color.rgb * radiance * local_visibility;
                }
            }
        }
        if frame.light_grid_dims.w >= 0.5 {
            diffuse_energy = diffuse_energy + grid.rgb * frame.light_grid_params.x;
        }
        specular_energy = specular_energy * specular_balance;
        // The reference multiplies albedo by the accumulated diffuse light
        // without a 1/pi, and scales only the metal part away.
        let diffuse = albedo * (vec3<f32>(1.0) - vec3<f32>(metalness)) * diffuse_energy;
        // The composite writes one full-resolution openness value per pixel;
        // a disabled frame binds a 1×1 white texture, so this multiply is
        // exactly `ambient * 1.0` and the unoccluded image is unchanged.
        // Only opaque draws are in the depth prepass, so transparent and
        // alpha-tested surfaces keep their open ambient rather than borrowing
        // the openness of whatever stands behind them.
        let ao_sample = textureSampleLevel(
            ambient_occlusion,
            ambient_occlusion_sampler,
            input.clip_position.xy / vec2<f32>(textureDimensions(ambient_occlusion)),
            0.0,
        ).r;
        let in_depth_prepass = draw.albedo.w >= 1.0 && !(has_surface && alpha_mode == 1u);
        let ao = select(1.0, ao_sample, in_depth_prepass);
        let ambient = albedo * (vec3<f32>(1.0) - vec3<f32>(metalness))
            * ambient_irradiance(n, ao, grid.a);
        shaded = diffuse + specular_energy + ambient + emission;
        if specular_enabled {
            let reflected = reflect(-v, n);
            let env = environment_radiance(reflected, sun_direction, moon_direction);
            let response = environment_brdf(f0, roughness, n_dot_v);
            shaded = shaded
                + env * response * frame.atmosphere_params.z * specular_balance;
            let reflectance = clamp(draw.material.z * draw.material.w, 0.0, 1.0);
            shaded = mix(shaded, env, reflectance);
        }
    }
    let distance = length(input.world_position - frame.camera_position.xyz);
    if frame.fog_params.y >= 0.5 {
        let x = max(0.0, distance - frame.fog_params.z);
        let tau = frame.fog_params.w * x / 1000.0;
        let scatter = clamp((1.0 - exp(-tau)) * (1.0 - frame.atmosphere_color.w), 0.0, 1.0);
        let to_fragment = normalize(input.world_position - frame.camera_position.xyz);
        let cos_sun = dot(to_fragment, normalize(frame.sun_direction.xyz));
        let away = 0.5 * (1.0 - max(cos_sun, 0.0));
        let decay_mix = away * clamp(frame.atmosphere_params.x + frame.atmosphere_decay.w, 0.0, 1.0);
        var tint = mix(frame.atmosphere_color.rgb, frame.atmosphere_decay.rgb, decay_mix);
        let haze = 1.0 - exp(-frame.atmosphere_params.x * x / 1000.0);
        tint = mix(tint, frame.atmosphere_color.rgb, haze);
        let glare = frame.atmosphere_decay.w * pow(max(cos_sun, 0.0), 8.0) * scatter;
        shaded = mix(shaded, tint, scatter) + frame.sun_color.rgb * glare * 0.25;
    } else {
        let visibility = fog_visibility(distance, frame.fog_params.x, frame.fog_color.w);
        shaded = apply_fog(shaded, frame.fog_color.rgb, visibility);
    }
    let exposure = frame.camera_position.w;
    return vec4<f32>(shaded * exposure * opacity, opacity);
}
