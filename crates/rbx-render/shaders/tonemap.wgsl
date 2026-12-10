// Exposure, tonemap, sRGB display encoding and the ColorCorrectionEffect
// chain, in the spec's fixed order.

struct Correction {
    params: vec4<f32>, // saturation, contrast, brightness, unused
    tint: vec4<f32>,   // rgb
};

struct TonemapUniforms {
    params: vec4<f32>, // exposure scale, preset (0 default, 1 retro), correction count, unused
    corrections: array<Correction, 32>,
};

@group(0) @binding(0) var<uniform> tonemap_params: TonemapUniforms;
@group(0) @binding(1) var scene_color: texture_2d<f32>;
@group(0) @binding(2) var bloom_color: texture_2d<f32>;
@group(0) @binding(3) var rays_color: texture_2d<f32>;
@group(0) @binding(4) var color_sampler: sampler;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> FullscreenVertexOutput {
    return fullscreen_vertex(fullscreen_corner(index));
}

fn aces_curve(x: f32) -> f32 {
    return (x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14);
}

fn apply_correction(color: vec3<f32>, correction: Correction) -> vec3<f32> {
    let y = luminance(color);
    let saturation = correction.params.x;
    let contrast = correction.params.y;
    let brightness = correction.params.z;
    let c1 = vec3<f32>(y) + (color - vec3<f32>(y)) * (1.0 + saturation);
    let c2 = (c1 - vec3<f32>(0.5)) * (1.0 + contrast) + vec3<f32>(0.5);
    let c3 = c2 * correction.tint.rgb;
    return clamp(c3 + vec3<f32>(brightness), vec3<f32>(0.0), vec3<f32>(1.0));
}

@fragment
fn fs_main(input: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let scene = textureSampleLevel(scene_color, color_sampler, input.uv, 0.0).rgb;
    let bloom = textureSampleLevel(bloom_color, color_sampler, input.uv, 0.0).rgb;
    let rays = textureSampleLevel(rays_color, color_sampler, input.uv, 0.0).rgb;
    let exposed = max(scene + bloom + rays, vec3<f32>(0.0)) * tonemap_params.params.x;
    var toned = vec3<f32>(0.0);
    if tonemap_params.params.y >= 0.5 {
        let curved = vec3<f32>(
            clamp(exposed.r / (1.0 + exposed.r), 0.0, 1.0),
            clamp(exposed.g / (1.0 + exposed.g), 0.0, 1.0),
            clamp(exposed.b / (1.0 + exposed.b), 0.0, 1.0),
        );
        let grey = luminance(curved);
        toned = mix(vec3<f32>(grey), curved, 1.0 - 0.15);
    } else {
        toned = vec3<f32>(
            aces_curve(exposed.r),
            aces_curve(exposed.g),
            aces_curve(exposed.b),
        );
    }
    toned = clamp(toned, vec3<f32>(0.0), vec3<f32>(1.0));
    var display = vec3<f32>(
        srgb_encode(toned.r),
        srgb_encode(toned.g),
        srgb_encode(toned.b),
    );
    let count = min(u32(tonemap_params.params.z + 0.5), 32u);
    for (var i = 0u; i < count; i = i + 1u) {
        display = apply_correction(display, tonemap_params.corrections[i]);
    }
    return vec4<f32>(display, 1.0);
}
