// SSAO depth downsample.
//
// Reference: `SSAODepthDownFS`. The reference samples four points around the
// destination texel and keeps the smallest depth. This pass does the same
// over the 2x2 full-resolution footprint and converts the raw depth to the
// reference's normalised linear depth: `min(view_depth * 0.002, 0.998)`,
// with the cleared sky at exactly 1.0 so the occlusion pass can skip it.
//
// The chain samples coarser mip levels for large kernel radii, exactly like
// the reference's `textureLod` on its downsampled depth texture.

struct SsaoDepthUniforms {
    params: vec4<f32>, // xy: 1 / full-resolution size
    depth: vec4<f32>,  // x: near plane, y: far plane, z: depth scale, w: deepest geometry value
};

@group(0) @binding(0) var<uniform> ssao: SsaoDepthUniforms;
@group(0) @binding(1) var depth_texture: texture_depth_2d;
@group(0) @binding(2) var depth_sampler: sampler;

fn normalised_depth(raw: f32) -> f32 {
    if raw >= 1.0 {
        return 1.0;
    }
    let near = ssao.depth.x;
    let far = ssao.depth.y;
    let view = near * far / max(far - raw * (far - near), 1.0e-6);
    return min(view * ssao.depth.z, ssao.depth.w);
}

@fragment
fn fs_main(input: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let texel = ssao.params.xy;
    let uv = input.uv;
    let a = textureSampleLevel(depth_texture, depth_sampler, uv + texel * vec2<f32>(-0.5, -0.5), 0);
    let b = textureSampleLevel(depth_texture, depth_sampler, uv + texel * vec2<f32>(0.5, -0.5), 0);
    let c = textureSampleLevel(depth_texture, depth_sampler, uv + texel * vec2<f32>(-0.5, 0.5), 0);
    let d = textureSampleLevel(depth_texture, depth_sampler, uv + texel * vec2<f32>(0.5, 0.5), 0);
    let value = min(
        min(normalised_depth(a), normalised_depth(b)),
        min(normalised_depth(c), normalised_depth(d)),
    );
    return vec4<f32>(value, 0.0, 0.0, 1.0);
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> FullscreenVertexOutput {
    return fullscreen_vertex(fullscreen_corner(index));
}
