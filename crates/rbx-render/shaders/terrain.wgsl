// Terrain mesh pass: solid and water surfaces.
//
// This shader is authored for rustblox from docs/spec/terrain.md and the
// lighting model of docs/spec/rendering.md. Each vertex carries the material
// colour produced from the terrain palette, so the fixed palette and any
// `SetMaterialColor` edit reach the GPU without a per-draw colour table.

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
    camera_position: vec4<f32>,
    sun_direction: vec4<f32>,
    moon_direction: vec4<f32>,
    sun_radiance: vec4<f32>,
    moon_radiance: vec4<f32>,
    sun_color: vec4<f32>,
    ambient: vec4<f32>,
    outdoor_ambient: vec4<f32>,
    color_shift_top: vec4<f32>,
    color_shift_bottom: vec4<f32>,
    fog_color: vec4<f32>,
    fog_params: vec4<f32>,
    atmosphere_color: vec4<f32>,
    atmosphere_decay: vec4<f32>,
    atmosphere_params: vec4<f32>,
    shadow_params: vec4<f32>,
    light_view_proj: mat4x4<f32>,
    light_count: vec4<u32>,
    lighting_params: vec4<f32>,
    sky_params: vec4<f32>,
};

struct DrawUniforms {
    model: mat4x4<f32>,
    normal_matrix: mat3x3<f32>,
    albedo: vec4<f32>,       // rgb white, w opacity
    material: vec4<f32>,     // roughness, metalness, reflectance, reflection response
    emission: vec4<f32>,
    flags: vec4<u32>,
};

@group(0) @binding(0) var<uniform> frame: FrameUniforms;
@group(0) @binding(1) var<storage, read> lights: array<LocalLight>;
@group(0) @binding(2) var shadow_map: texture_depth_2d;
@group(0) @binding(3) var shadow_sampler: sampler;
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

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {
    let world = draw.model * vec4<f32>(input.position, 1.0);
    var output: VertexOutput;
    output.clip_position = frame.view_proj * world;
    output.world_position = world.xyz;
    output.world_normal = normalize(draw.normal_matrix * input.normal);
    output.color = input.color;
    return output;
}

fn ambient_irradiance(normal: vec3<f32>) -> vec3<f32> {
    let technology = i32(frame.lighting_params.z + 0.5);
    let shift = frame.lighting_params.y
        * (frame.color_shift_top.rgb * max(normal.y, 0.0)
            + frame.color_shift_bottom.rgb * max(-normal.y, 0.0))
        * 0.25;
    if technology == 0 || technology == 2 {
        return frame.ambient.rgb + shift;
    }
    let base = select(
        max(frame.outdoor_ambient.rgb, frame.ambient.rgb),
        frame.ambient.rgb,
        frame.outdoor_ambient.w < 0.5,
    );
    return base * frame.ambient.w + shift;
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
    let albedo = input.color;
    let n_dot_v = max(dot(n, v), 1.0e-4);
    var diffuse_energy = vec3<f32>(0.0);
    let sun_direction = normalize(frame.sun_direction.xyz);
    let sun_n_dot_l = max(dot(n, sun_direction), 0.0);
    diffuse_energy = diffuse_energy + frame.sun_radiance.rgb * sun_n_dot_l;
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
    var shaded = albedo * ((1.0 - draw.material.y) / 3.14159265) * diffuse_energy
        + albedo * (1.0 - draw.material.y) * ambient_irradiance(n);
    // Water adds a Fresnel-weighted sky tint; the roughness/metalness pair
    // distinguishes it from the solid palette surface.
    if draw.flags.x != 0u {
        let fresnel = pow(1.0 - n_dot_v, 5.0);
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
        shaded = mix(shaded, reflected, fresnel * 0.35);
    }
    let distance = length(input.world_position - frame.camera_position.xyz);
    if frame.fog_params.y >= 0.5 {
        let x = max(0.0, distance - frame.fog_params.z);
        let tau = frame.fog_params.w * x / 1000.0;
        let scatter = clamp((1.0 - exp(-tau)) * (1.0 - frame.atmosphere_color.w), 0.0, 1.0);
        shaded = mix(shaded, frame.atmosphere_color.rgb, scatter);
    } else {
        let fog = clamp(
            (distance - frame.fog_color.w) / max(frame.fog_params.x - frame.fog_color.w, 1.0e-6),
            0.0,
            1.0,
        );
        shaded = mix(shaded, frame.fog_color.rgb, fog);
    }
    let opacity = draw.albedo.w;
    return vec4<f32>(shaded * opacity, opacity);
}
