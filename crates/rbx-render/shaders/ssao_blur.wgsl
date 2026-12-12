// SSAO separable blur.
//
// Reference: `SSAOBlurXFS` and `SSAOBlurYFS`. Both passes walk seven taps at
// one texel each and weight tap `i` by `exp(-2 i² / 9)` (a Gaussian with
// sigma 1.5). A tap only joins the average when its stored linear depth is
// within `clamp(depth * 0.064, 0.00008, 0.008)` of the centre's (in the
// normalised 1/500-stud depth units), so the blur never crosses a depth
// edge. The pass keeps the centre depth in the second channel for the
// composite.

struct SsaoBlurUniforms {
    params: vec4<f32>, // xy: one-texel step along the blur axis
};

@group(0) @binding(0) var<uniform> ssao: SsaoBlurUniforms;
@group(0) @binding(1) var ao_map: texture_2d<f32>;
@group(0) @binding(2) var ao_sampler: sampler;

@fragment
fn fs_main(input: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let centre = textureSampleLevel(ao_map, ao_sampler, input.uv, 0.0);
    let tolerance = clamp(centre.y * 0.064, 0.00008, 0.008);
    var sum = 0.0;
    var total = 0.0;
    for (var i = -3; i <= 3; i = i + 1) {
        let tap = f32(i);
        let weight = exp(-(tap * tap) * 0.22222222);
        let sample = textureSampleLevel(ao_map, ao_sampler, input.uv + ssao.params.xy * tap, 0.0);
        let matched = select(0.0, 1.0, abs(sample.y - centre.y) < tolerance);
        sum = sum + sample.x * weight * matched;
        total = total + weight * matched;
    }
    return vec4<f32>(sum / max(total, 1.0e-6), centre.y, 0.0, 1.0);
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> FullscreenVertexOutput {
    return fullscreen_vertex(fullscreen_corner(index));
}
