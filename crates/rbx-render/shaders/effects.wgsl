// Effects pass: particle billboards and beam/trail ribbons.
//
// Authored for rustblox from docs/spec/effects.md section 3.6.4. The vertex
// shader applies the camera-space `ZOffset` as a view-depth bias so the quad's
// projected position and size are unchanged. The fragment shader samples the
// base or flipbook crossfade frame, applies scene lighting scaled by
// `LightInfluence` and `Brightness`, and returns premultiplied colour whose
// destination coverage encodes `LightEmission`:
//
//   dst.rgb = rgb * alpha + dst.rgb * (1 - alpha * (1 - e))
//
// The pipeline's source factor is One and its destination factor is
// OneMinusSrcAlpha, so the alpha channel carries `alpha * (1 - e)`.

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

struct EffectUniforms {
    view: mat4x4<f32>,
    proj: mat4x4<f32>,
    camera_position: vec4<f32>,
    near_far: vec4<f32>,
};

@group(0) @binding(0) var<uniform> frame: FrameUniforms;
@group(0) @binding(1) var<storage, read> lights: array<LocalLight>;
@group(0) @binding(2) var shadow_map: texture_depth_2d;
@group(0) @binding(3) var shadow_sampler: sampler;
@group(1) @binding(0) var<uniform> effect: EffectUniforms;
@group(2) @binding(0) var base_texture: texture_2d<f32>;
@group(2) @binding(1) var base_sampler: sampler;

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) params: vec4<f32>,
    @location(5) uv_next: vec2<f32>,
    @location(6) blend: f32,
};

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) uv_next: vec2<f32>,
    @location(4) color: vec4<f32>,
    @location(5) params: vec4<f32>,
    @location(6) blend: f32,
};

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {
    let world = vec4<f32>(input.position, 1.0);
    var view = effect.view * world;
    // ZOffset is a camera-space depth bias in studs, positive toward the
    // camera. The view basis looks down -Z, so moving toward the camera adds
    // to view.z; the near plane is the most negative accepted depth. It
    // changes depth only, never the projected position or size.
    let near = max(effect.near_far.x, 0.001);
    view.z = min(view.z + input.params.w, -near);
    var output: VertexOutput;
    output.clip_position = effect.proj * view;
    output.world_position = input.position;
    output.normal = input.normal;
    output.uv = input.uv;
    output.uv_next = input.uv_next;
    output.color = input.color;
    output.params = input.params;
    output.blend = clamp(input.blend, 0.0, 1.0);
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
    let outdoor = max(frame.outdoor_ambient.rgb, frame.ambient.rgb);
    let base = select(outdoor, frame.ambient.rgb, frame.outdoor_ambient.w < 0.5);
    return base * frame.ambient.w + shift;
}

fn falloff(mode: u32, range: f32, distance: f32) -> f32 {
    let r = clamp(range, 0.0, 120.0);
    if r <= 0.0 || distance >= r {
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

fn local_lights(point: vec3<f32>) -> vec3<f32> {
    let count = min(arrayLength(&lights), frame.light_count.x);
    var total = vec3<f32>(0.0);
    for (var index = 0u; index < count; index = index + 1u) {
        let light = lights[index];
        let kind = u32(light.color.w + 0.5);
        let origin = select(light.position.xyz, light.corner.xyz, kind == 2u);
        let offset = point - origin;
        let distance = length(offset);
        if distance <= 1.0e-5 {
            continue;
        }
        let direction = offset / distance;
        var cone = 1.0;
        if kind == 1u {
            let half_angle = radians(clamp(light.axis.w, 0.0, 180.0) * 0.5);
            let cos_half = cos(half_angle);
            let denominator = 1.0 - cos_half;
            let cos_theta = dot(direction, normalize(light.axis.xyz));
            if denominator > 1.0e-4 {
                let t = clamp((cos_theta - cos_half) / denominator, 0.0, 1.0);
                cone = t * t * (3.0 - 2.0 * t);
            } else {
                cone = select(0.0, 1.0, cos_theta >= cos_half);
            }
        }
        total = total + light.color.rgb * falloff(u32(frame.lighting_params.x + 0.5), light.position.w, distance) * cone;
    }
    return total;
}

fn scene_light(position: vec3<f32>, normal: vec3<f32>) -> vec3<f32> {
    let technology = i32(frame.lighting_params.z + 0.5);
    var light = ambient_irradiance(normal);
    let sun_direction = normalize(frame.sun_direction.xyz);
    let sun_dot = dot(normal, sun_direction);
    if technology == 0 || technology == 2 {
        let wrapped = max((sun_dot + 0.2) / 1.2, 0.0);
        light = light + frame.sun_radiance.rgb * wrapped * frame.sun_direction.w;
    } else {
        light = light + frame.sun_radiance.rgb * max(sun_dot, 0.0) * frame.sun_direction.w;
    }
    let moon_direction = normalize(frame.moon_direction.xyz);
    light = light + frame.moon_radiance.rgb * max(dot(normal, moon_direction), 0.0) * frame.moon_direction.w;
    light = light + local_lights(position);
    return max(light, vec3<f32>(0.0));
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let current = textureSample(base_texture, base_sampler, input.uv);
    let next = textureSample(base_texture, base_sampler, input.uv_next);
    let texel = mix(current, next, input.blend);
    let coverage = clamp(input.color.a * texel.a, 0.0, 1.0);
    let influence = clamp(input.params.y, 0.0, 1.0);
    let brightness = clamp(input.params.z, 0.0, 10000.0);
    let bright = max(0.0, 1.0 + (brightness - 1.0) * (1.0 - influence));
    let raw_normal = input.normal;
    let normal = select(vec3<f32>(0.0, 1.0, 0.0), normalize(raw_normal), dot(raw_normal, raw_normal) > 1.0e-8);
    let lit = mix(vec3<f32>(1.0), scene_light(input.world_position, normal), influence) * bright;
    let rgb = input.color.rgb * texel.rgb * lit;
    let emission = clamp(input.params.x, 0.0, 1.0);
    return vec4<f32>(rgb * coverage, coverage * (1.0 - emission));
}
