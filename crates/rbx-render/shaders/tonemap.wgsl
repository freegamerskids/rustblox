// Exposure, the reference tone curve, the post-curve 3x3 colour matrix, sRGB
// display encoding and the layer composite, in the reference's order.
//
// `ImageProcessFS` decodes its sqrt-encoded input, maps each channel with the
// rational curve, then applies a 3x3 matrix with per-channel offsets before
// the display encode. `ColorCorrectionEffect` maps onto that matrix; the
// matrix rows and offsets arrive pre-composed on the CPU (see
// `post::DisplayMatrix`). The matrix sees the curve's output, which is
// display-linear: the reference's swapchain performs the sRGB encode after
// this shader, and rustblox performs it here, immediately after the matrix.
//
// The reference composes up to three sqrt-encoded layers with
// `sqrt((4a^2 + 4b^2 + c^2) * 0.25)` (`FXCompositingFS`) and decodes them
// again before the curve (`ImageProcessBloomFS`). The bloom layer keeps the
// reference's storage window, so it is capped at the 4.0 that an encoded
// value of 1 decodes to; the float scene and sun-ray targets are not.

struct TonemapUniforms {
    // exposure (already applied to the scene radiance), preset, unused, unused
    params: vec4<f32>,
    // One row per output channel; xyz are the matrix row and w the offset.
    matrix: array<vec4<f32>, 3>,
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

fn matrix_row(index: u32) -> vec4<f32> {
    return tonemap_params.matrix[index];
}

@fragment
fn fs_main(input: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let scene = textureSampleLevel(scene_color, color_sampler, input.uv, 0.0).rgb;
    // The bloom layer is stored sqrt-encoded, as in the reference: the
    // encoded value 1 decodes to 4, so the layer is capped at 4.0 radiance.
    let bloom_stored = clamp(
        textureSampleLevel(bloom_color, color_sampler, input.uv, 0.0).rgb,
        vec3<f32>(0.0),
        vec3<f32>(1.0),
    );
    let bloom = bloom_stored * bloom_stored * 4.0;
    // The third `FXCompositingFS` layer is stored linearly with a weight; our
    // sun-ray target keeps that role.
    let rays = clamp(textureSampleLevel(rays_color, color_sampler, input.uv, 0.0).rgb,
        vec3<f32>(0.0), vec3<f32>(4.0));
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
    // The reference `ImageProcessFS` applies one matrix plus offsets here and
    // clamps once (the dithering variant clamps explicitly after the matrix).
    let corrected = vec3<f32>(
        dot(toned, matrix_row(0u).xyz) + matrix_row(0u).w,
        dot(toned, matrix_row(1u).xyz) + matrix_row(1u).w,
        dot(toned, matrix_row(2u).xyz) + matrix_row(2u).w,
    );
    let display_linear = clamp(corrected, vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(
        srgb_encode(display_linear.r),
        srgb_encode(display_linear.g),
        srgb_encode(display_linear.b),
        1.0,
    );
}
