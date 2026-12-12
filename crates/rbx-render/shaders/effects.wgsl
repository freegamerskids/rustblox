// Effects pass: particle billboards and beam/trail ribbons.
//
// Authored for rustblox from docs/spec/effects.md sections 3.6.4 and 3.6.6.
// The vertex shader applies the camera-space `ZOffset` as a view-depth bias so
// the quad's projected position and size are unchanged. The fragment shader
// composites the base (or flipbook crossfade) sample with the optional Warp,
// Detail and AlphaErosion layers, applies scene lighting scaled by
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
    water_params: vec4<f32>,
    sky_orientation: mat3x3<f32>,
    sky_celestial: vec4<f32>,        // star count, celestial bodies, sky faces, sprite mask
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
@group(0) @binding(4) var shadow_transmittance: texture_2d<f32>;
@group(0) @binding(5) var shadow_transmittance_sampler: sampler;
@group(1) @binding(0) var<uniform> effect: EffectUniforms;
@group(2) @binding(0) var base_texture: texture_2d<f32>;
@group(2) @binding(1) var base_sampler: sampler;
@group(2) @binding(2) var detail_texture: texture_2d<f32>;
@group(2) @binding(3) var detail_sampler: sampler;
@group(2) @binding(4) var warp_texture: texture_2d<f32>;
@group(2) @binding(5) var warp_sampler: sampler;

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) params: vec4<f32>,
    @location(5) uv_next: vec2<f32>,
    @location(6) blend: f32,
    @location(7) layer0: vec4<f32>,   // erosion, detail size, detail squash, detail rotation
    @location(8) layer1: vec4<f32>,   // detail scroll xy, detail warp strength, unused
    @location(9) layer2: vec4<f32>,   // warp size, warp squash, warp rotation, base warp strength
    @location(10) layer3: vec4<f32>,  // warp scroll xy, detail enabled, warp enabled
    @location(11) frame_rect: vec4<f32>, // u0, v0, u1, v1 of the flipbook frame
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
    @location(7) layer0: vec4<f32>,
    @location(8) layer1: vec4<f32>,
    @location(9) layer2: vec4<f32>,
    @location(10) layer3: vec4<f32>,
    @location(11) frame_rect: vec4<f32>,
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
    output.layer0 = input.layer0;
    output.layer1 = input.layer1;
    output.layer2 = input.layer2;
    output.layer3 = input.layer3;
    output.frame_rect = input.frame_rect;
    return output;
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
        let outdoor = max(frame.outdoor_ambient.rgb, frame.ambient.rgb);
        ambient = select(outdoor, frame.ambient.rgb, frame.outdoor_ambient.w < 0.5) * frame.ambient.w;
    }
    // EnvironmentDiffuseScale sky ambient, and the reference ambient cap.
    ambient = ambient + sky_irradiance(normal) * frame.atmosphere_params.y;
    return min(ambient, vec3<f32>(frame.lighting_params.w)) + shift;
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

// The squash formula of effects.md 3.6.2: positive narrows horizontally and
// heightens vertically, negative widens and flattens.
fn squash_scales(squash: f32) -> vec2<f32> {
    if squash >= 0.0 {
        return vec2<f32>(1.0 / (1.0 + squash), 1.0 + squash);
    }
    return vec2<f32>(1.0 - squash, 1.0 / (1.0 - squash));
}

// Layer UV of effects.md 3.6.6. The size floor keeps a zero scale finite.
fn layer_uv(local_uv: vec2<f32>, size: f32, squash: f32, rotation: f32, scroll: vec2<f32>) -> vec2<f32> {
    let scale = max(size, 0.001) * squash_scales(squash);
    let angle = radians(rotation);
    let sin_angle = sin(angle);
    let cos_angle = cos(angle);
    let centred = local_uv - vec2<f32>(0.5);
    let rotated = vec2<f32>(
        centred.x * cos_angle - centred.y * sin_angle,
        centred.x * sin_angle + centred.y * cos_angle,
    );
    return rotated / scale + vec2<f32>(0.5) + scroll;
}

fn erode_alpha(alpha: f32, erosion: f32) -> f32 {
    let e = clamp(erosion, 0.0, 1.0);
    if e >= 1.0 {
        return 0.0;
    }
    return clamp((alpha - e) / (1.0 - e), 0.0, 1.0);
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let rect_min = input.frame_rect.xy;
    let rect_size = max(input.frame_rect.zw - input.frame_rect.xy, vec2<f32>(1.0e-5));
    let local_uv = clamp((input.uv - rect_min) / rect_size, vec2<f32>(0.0), vec2<f32>(1.0));
    var base_uv = input.uv;
    var base_uv_next = input.uv_next;
    var detail_delta = vec2<f32>(0.0);
    let warp_on = input.layer3.w >= 0.5;
    let detail_on = input.layer3.z >= 0.5;
    if warp_on {
        let warp_uv = layer_uv(
            local_uv,
            input.layer2.x,
            input.layer2.y,
            input.layer2.z,
            input.layer3.xy,
        );
        let field = textureSample(warp_texture, warp_sampler, warp_uv).rg;
        let delta_base = (field - vec2<f32>(0.5)) * 0.2 * input.layer2.w;
        // Convert the frame-local delta back to the atlas.
        base_uv = base_uv + delta_base * rect_size;
        base_uv_next = base_uv_next + delta_base * rect_size;
        detail_delta = (field - vec2<f32>(0.5)) * 0.2 * input.layer1.z;
    }
    let current = textureSample(base_texture, base_sampler, base_uv);
    let next = textureSample(base_texture, base_sampler, base_uv_next);
    var texel = mix(current, next, input.blend);
    texel.a = erode_alpha(texel.a, input.layer0.x);
    if detail_on {
        let detail_uv = layer_uv(
            local_uv,
            input.layer0.y,
            input.layer0.z,
            input.layer0.w,
            input.layer1.xy,
        ) + detail_delta;
        let detail_sample = textureSample(detail_texture, detail_sampler, detail_uv);
        // combined.rgb = base.rgb * lerp(1, detail.rgb, detail.a).
        texel = vec4<f32>(
            texel.rgb * mix(vec3<f32>(1.0), detail_sample.rgb, detail_sample.a),
            texel.a * detail_sample.a,
        );
    }
    let coverage = clamp(input.color.a * texel.a, 0.0, 1.0);
    let influence = clamp(input.params.y, 0.0, 1.0);
    let brightness = clamp(input.params.z, 0.0, 10000.0);
    let bright = max(0.0, 1.0 + (brightness - 1.0) * (1.0 - influence));
    let raw_normal = input.normal;
    let normal = select(vec3<f32>(0.0, 1.0, 0.0), normalize(raw_normal), dot(raw_normal, raw_normal) > 1.0e-8);
    let lit = mix(vec3<f32>(1.0), scene_light(input.world_position, normal), influence) * bright;
    // The reference particle shader decodes the authored colour and texture
    // with the same gamma-2 square as the material shaders.
    let encoded = input.color.rgb * texel.rgb;
    let rgb = encoded * encoded * lit;
    let emission = clamp(input.params.x, 0.0, 1.0);
    // The reference particle pass fades both colour and coverage with the fog
    // factor instead of tinting them towards the fog colour.
    let distance = length(input.world_position - frame.camera_position.xyz);
    let visibility = fog_visibility(distance, frame.fog_params.x, frame.fog_color.w);
    let exposure = frame.camera_position.w;
    return vec4<f32>(
        rgb * coverage * visibility * exposure,
        coverage * (1.0 - emission) * visibility,
    );
}
