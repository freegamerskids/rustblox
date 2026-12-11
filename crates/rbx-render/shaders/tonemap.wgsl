// Exposure, tonemap, sRGB display encoding and the ColorCorrectionEffect
// chain, in the spec's fixed order. The curve is the reference display pass
// (ImageProcessFS), applied per channel as the reference does.

struct Correction {
    params: vec4<f32>, // saturation, contrast, brightness, unused
    tint: vec4<f32>,   // rgb
};

struct TonemapUniforms {
    params: vec4<f32>, // unused (exposure is in the scene radiance), preset (0 default, 1 retro), correction count, unused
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
    var toned: vec3<f32>;
    if tonemap_params.params.y >= 0.5 {
        toned = exposed / (vec3<f32>(1.0) + exposed);
        let grey = luminance(toned);
        toned = mix(vec3<f32>(grey), toned, 1.0 - 0.15);
    } else {
        toned = vec3<f32>(
            reference_tonemap(exposed.r),
            reference_tonemap(exposed.g),
            reference_tonemap(exposed.b),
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
