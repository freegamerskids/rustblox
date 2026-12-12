// Sky background: a six-face cubemap at infinity, or the procedural gradient
// when no faces are available, plus the sun, moon and star sheet.
//
// The reference SkyFS/SkyVS pair draws the six faces as geometry tinted by a
// top/bottom gradient; the advanced AdvSkyFS pass samples a face and mixes it
// with the atmosphere gradient. This pass evaluates the same cubemap by view
// direction, exposes SkyboxOrientation, and applies the Sky properties
// (CelestialBodiesShown, StarCount, SunAngularSize, MoonAngularSize,
// SunTextureId, MoonTextureId). docs/spec/render.md records the mapping.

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

@group(0) @binding(0) var<uniform> frame: FrameUniforms;
@group(0) @binding(6) var env_cube: texture_cube<f32>;
@group(0) @binding(7) var sky_sampler: sampler;
@group(0) @binding(8) var sun_texture: texture_2d<f32>;
@group(0) @binding(9) var moon_texture: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> FullscreenVertexOutput {
    return fullscreen_vertex(fullscreen_corner(index));
}

// The tangent-plane sprite coordinates of a celestial body's disc.
fn sprite_uv(direction: vec3<f32>, center: vec3<f32>, cos_radius: f32) -> vec2<f32> {
    let hint = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(center.y) < 0.99);
    let right = normalize(cross(hint, center));
    let up = cross(center, right);
    let tangent = sqrt(max(1.0 - cos_radius * cos_radius, 1.0e-6)) / max(cos_radius, 1.0e-4);
    return vec2<f32>(
        0.5 + 0.5 * dot(direction, right) / tangent,
        0.5 - 0.5 * dot(direction, up) / tangent,
    );
}

fn inside_unit(uv: vec2<f32>) -> bool {
    return uv.x >= 0.0 && uv.x <= 1.0 && uv.y >= 0.0 && uv.y <= 1.0;
}

fn sun_sprite(direction: vec3<f32>, has_texture: bool) -> vec3<f32> {
    let center = normalize(frame.sun_direction.xyz);
    let visibility = frame.sun_direction.w * frame.sky_celestial.y;
    if visibility <= 0.0 || center.y <= -0.1045 {
        return vec3<f32>(0.0);
    }
    let cosine = dot(direction, center);
    if cosine <= frame.sky_params.x {
        return vec3<f32>(0.0);
    }
    if has_texture {
        let uv = sprite_uv(direction, center, frame.sky_params.x);
        if inside_unit(uv) {
            let sample = textureSampleLevel(sun_texture, sky_sampler, uv, 0.0);
            let decoded = sample.rgb * sample.rgb;
            let alpha = clamp(max(sample.r, max(sample.g, sample.b)), 0.0, 1.0);
            return decoded * frame.sun_color.rgb * 2.0 * alpha * visibility;
        }
    }
    let edge = smoothstep(frame.sky_params.x, frame.sky_params.x + 0.002, cosine);
    return frame.sun_color.rgb * 2.0 * edge * visibility;
}

fn moon_sprite(direction: vec3<f32>, has_texture: bool) -> vec3<f32> {
    let center = normalize(frame.moon_direction.xyz);
    let visibility = frame.moon_direction.w * frame.sky_celestial.y;
    if visibility <= 0.0 || center.y <= -0.1045 {
        return vec3<f32>(0.0);
    }
    let cosine = dot(direction, center);
    if cosine <= frame.sky_params.y {
        return vec3<f32>(0.0);
    }
    if has_texture {
        let uv = sprite_uv(direction, center, frame.sky_params.y);
        if inside_unit(uv) {
            let sample = textureSampleLevel(moon_texture, sky_sampler, uv, 0.0);
            let decoded = sample.rgb * sample.rgb;
            let alpha = clamp(max(sample.r, max(sample.g, sample.b)), 0.0, 1.0);
            return decoded * 1.4 * alpha * visibility;
        }
    }
    let edge = smoothstep(frame.sky_params.y, frame.sky_params.y + 0.002, cosine);
    return vec3<f32>(0.80, 0.82, 0.90) * 1.2 * edge * visibility;
}

@fragment
fn fs_main(input: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let ndc = vec2<f32>(input.uv.x * 2.0 - 1.0, 1.0 - input.uv.y * 2.0);
    let near_clip = vec4<f32>(ndc, 0.0, 1.0);
    let far_clip = vec4<f32>(ndc, 1.0, 1.0);
    let near_world = frame.inv_view_proj * near_clip;
    let far_world = frame.inv_view_proj * far_clip;
    let origin = near_world.xyz / near_world.w;
    let far_point = far_world.xyz / far_world.w;
    let direction = normalize(far_point - origin);
    let sun_direction = normalize(frame.sun_direction.xyz);
    let moon_direction = normalize(frame.moon_direction.xyz);
    let sprite_mask = u32(frame.sky_celestial.w + 0.5);
    let has_faces = frame.sky_celestial.z >= 0.5;
    var color: vec3<f32>;
    if has_faces {
        let rotated = normalize(frame.sky_orientation * direction);
        let sample = textureSampleLevel(env_cube, sky_sampler, rotated, 0.0).rgb;
        // The face images are gamma-2 encoded, like the reference sky shader's
        // `(2 * colour)^2` decode.
        color = sample * sample;
        if frame.sky_celestial.y >= 0.5 {
            let star_fade = clamp(-sun_direction.y / 0.1, 0.0, 1.0);
            color += vec3<f32>(0.85, 0.88, 1.0)
                * star_sheet(rotated, star_fade, frame.sky_celestial.x);
            color += sun_sprite(direction, (sprite_mask & 1u) != 0u);
            color += moon_sprite(direction, (sprite_mask & 2u) != 0u);
        }
    } else {
        color = procedural_sky(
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
    // Atmosphere veils the horizon; the hardness of the transition follows
    // Offset, and Haze scales the veil.
    if frame.fog_params.y >= 0.5 && frame.atmosphere_params.x > 0.0 {
        let horizon = 1.0 - clamp(abs(direction.y) * 3.0, 0.0, 1.0);
        let veil = clamp(
            frame.atmosphere_params.x * horizon * (1.0 - frame.atmosphere_color.w),
            0.0,
            0.85,
        );
        color = mix(color, frame.atmosphere_color.rgb, veil);
        let sun_cos = max(dot(direction, sun_direction), 0.0);
        color += frame.sun_color.rgb * frame.atmosphere_decay.w
            * pow(sun_cos, 32.0) * 0.4;
    }
    // The reference sky pass scales the skybox by the frame exposure.
    return vec4<f32>(color * frame.camera_position.w, 1.0);
}
