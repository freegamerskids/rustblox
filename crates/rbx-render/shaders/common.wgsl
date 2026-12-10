// Shared WGSL helpers for the rustblox GPU backend.
//
// These functions are authored from the formulas in docs/spec/rendering.md.
// The file is a snippet: the backend prepends it to every pass module, and it
// also validates as a standalone WGSL module.

struct FullscreenVertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

// The clip-space corner of a single triangle that covers the whole quad.
// Entry points take `@builtin(vertex_index)` themselves; a builtin may only
// appear on an entry-point parameter.
fn fullscreen_corner(index: u32) -> vec2<f32> {
    var corners = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    return corners[index];
}

fn fullscreen_vertex(corner: vec2<f32>) -> FullscreenVertexOutput {
    var output: FullscreenVertexOutput;
    output.position = vec4<f32>(corner, 0.0, 1.0);
    output.uv = vec2<f32>(
        corner.x * 0.5 + 0.5,
        1.0 - (corner.y * 0.5 + 0.5),
    );
    return output;
}

// The spec's display-referred sRGB transfer functions.
fn srgb_encode(x: f32) -> f32 {
    let v = clamp(x, 0.0, 1.0);
    if v <= 0.0031308 {
        return 12.92 * v;
    }
    return 1.055 * pow(v, 1.0 / 2.4) - 0.055;
}

fn srgb_decode(x: f32) -> f32 {
    let v = clamp(x, 0.0, 1.0);
    if v <= 0.04045 {
        return v / 12.92;
    }
    return pow((v + 0.055) / 1.055, 2.4);
}

fn luminance(color: vec3<f32>) -> f32 {
    return dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn hash21(seed: vec2<f32>) -> f32 {
    return fract(sin(dot(seed, vec2<f32>(127.1, 311.7))) * 43758.5453);
}

// The canonical procedural sky from spec section 3.13: a zenith, horizon and
// ground blend plus a deterministic star field and sun/moon discs.
fn sky_gradient(direction: vec3<f32>) -> vec3<f32> {
    let zenith = vec3<f32>(0.15, 0.32, 0.75);
    let horizon = vec3<f32>(0.68, 0.78, 0.92);
    let ground = vec3<f32>(0.22, 0.22, 0.24);
    if direction.y >= 0.0 {
        return mix(horizon, zenith, smoothstep(0.0, 0.5, direction.y));
    }
    return mix(horizon, ground, smoothstep(0.0, 0.25, -direction.y));
}

// A deterministic, uniformly distributed star sheet. `StarCount` is not part
// of the render snapshot; the backend uses the documented default density.
fn star_sheet(direction: vec3<f32>, fade: f32) -> f32 {
    let spherical = vec2<f32>(
        atan2(direction.z, direction.x),
        asin(clamp(direction.y, -1.0, 1.0)),
    );
    let uv = spherical * vec2<f32>(95.493, 47.746);
    let cell = floor(uv);
    let local = fract(uv) - vec2<f32>(0.5);
    let star = step(0.985, hash21(cell));
    let falloff = 1.0 - smoothstep(0.0, 0.22, length(local));
    return star * falloff * fade;
}

fn procedural_sky(
    direction: vec3<f32>,
    sun_direction: vec3<f32>,
    moon_direction: vec3<f32>,
    sun_color: vec3<f32>,
    sun_visibility: f32,
    moon_visibility: f32,
    sun_cos_radius: f32,
    moon_cos_radius: f32,
) -> vec3<f32> {
    let dir = normalize(direction);
    var color = sky_gradient(dir);
    let star_fade = clamp(-sun_direction.y / 0.1, 0.0, 1.0);
    color += vec3<f32>(0.85, 0.88, 1.0) * star_sheet(dir, star_fade);
    let sun_cos = dot(dir, sun_direction);
    let moon_cos = dot(dir, moon_direction);
    color += sun_color * (0.10 * pow(max(sun_cos, 0.0), 32.0)) * sun_visibility;
    if sun_cos > sun_cos_radius {
        let edge = smoothstep(sun_cos_radius, sun_cos_radius + 0.002, sun_cos);
        color = mix(color, sun_color * 4.0, edge * sun_visibility);
    }
    if moon_cos > moon_cos_radius {
        let edge = smoothstep(moon_cos_radius, moon_cos_radius + 0.002, moon_cos);
        color = mix(color, vec3<f32>(0.80, 0.82, 0.90) * 1.2, edge * moon_visibility);
    }
    return color;
}
