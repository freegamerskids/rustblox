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
};

struct DrawUniforms {
    model: mat4x4<f32>,
    normal_matrix: mat3x3<f32>,
    albedo: vec4<f32>,       // rgb white, w opacity
    material: vec4<f32>,     // roughness, metalness, reflectance, reflection response
    emission: vec4<f32>,
    emissive: vec4<f32>,
    flags: vec4<u32>,        // x water
};

@group(0) @binding(0) var<uniform> frame: FrameUniforms;
@group(0) @binding(1) var<storage, read> lights: array<LocalLight>;
@group(0) @binding(2) var shadow_map: texture_depth_2d;
@group(0) @binding(3) var shadow_sampler: sampler;
@group(0) @binding(4) var shadow_transmittance: texture_2d<f32>;
@group(0) @binding(5) var shadow_transmittance_sampler: sampler;
@group(1) @binding(0) var<uniform> draw: DrawUniforms;

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec3<f32>,
};

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) color: vec3<f32>,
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

fn ambient_irradiance(normal: vec3<f32>) -> vec3<f32> {
    let technology = i32(frame.lighting_params.z + 0.5);
    let shift = frame.lighting_params.y
        * (frame.color_shift_top.rgb * max(normal.y, 0.0)
            + frame.color_shift_bottom.rgb * max(-normal.y, 0.0))
        * 0.25;
    var ambient: vec3<f32>;
    if technology == 0 || technology == 2 {
        ambient = frame.ambient.rgb * frame.ambient.w;
    } else {
        let base = select(
            max(frame.outdoor_ambient.rgb, frame.ambient.rgb),
            frame.ambient.rgb,
            frame.outdoor_ambient.w < 0.5,
        );
        ambient = base * frame.ambient.w;
    }
    ambient = ambient + sky_irradiance(normal) * frame.atmosphere_params.y;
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

@fragment
fn fs_main(input: VertexOutput, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    let n = normalize(select(input.world_normal, -input.world_normal, !front_facing));
    let v = normalize(frame.camera_position.xyz - input.world_position);
    // Terrain palette colours are gamma-2 encoded like part colours.
    let albedo = input.color * input.color;
    var diffuse_energy = vec3<f32>(0.0);
    let sun_shadow = shadow_factor(input.world_position, n);
    let sun_direction = normalize(frame.sun_direction.xyz);
    let sun_n_dot_l = max(dot(n, sun_direction), 0.0);
    diffuse_energy = diffuse_energy + frame.sun_radiance.rgb * sun_n_dot_l * sun_shadow;
    let moon_direction = normalize(frame.moon_direction.xyz);
    diffuse_energy = diffuse_energy + frame.moon_radiance.rgb * max(dot(n, moon_direction), 0.0);
    let count = min(frame.light_count.x, 32u);
    for (var i = 0u; i < count; i = i + 1u) {
        let light = lights[i];
        let radiance = local_radiance(light, input.world_position);
        if radiance <= 0.0 {
            continue;
        }
        let direction = normalize(input.world_position - light.position.xyz + vec3<f32>(0.0, 0.0, 1.0e-6));
        diffuse_energy = diffuse_energy + light.color.rgb * radiance * max(dot(n, direction), 0.0);
    }
    let diffuse = albedo * (1.0 - draw.material.y) * diffuse_energy;
    var shaded = diffuse + albedo * (1.0 - draw.material.y) * ambient_irradiance(n);
    if draw.flags.x != 0u {
        // The reference water Fresnel: strong reflection at grazing angles,
        // about 0.3 looking straight down, scaled by WaterReflectance.
        let fresnel = clamp(0.78 - 2.5 * abs(dot(n, v)), 0.0, 1.0) + 0.3;
        let reflected = procedural_sky(
            reflect(-v, n),
            sun_direction,
            moon_direction,
            frame.sun_color.rgb,
            frame.sun_direction.w,
            frame.moon_direction.w,
            frame.sky_params.x,
            frame.sky_params.y,
        );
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
