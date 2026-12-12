// SSAO depth pyramid level.
//
// Reference: `SSAODepthDownFS` repeated over a mip chain. `SSAOFS` reads its
// depth texture with an explicit LOD derived from the kernel radius, so each
// coarser level must stay conservative: this pass keeps the minimum of the
// 2x2 block one level down.

struct SsaoMipUniforms {
    params: vec4<f32>, // unused; keeps the fullscreen uniform slot uniform across passes
};

@group(0) @binding(0) var<uniform> ssao: SsaoMipUniforms;
@group(0) @binding(1) var source: texture_2d<f32>;
@group(0) @binding(2) var source_sampler: sampler;

@fragment
fn fs_main(input: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let texel = 1.0 / vec2<f32>(textureDimensions(source));
    let uv = input.uv;
    let a = textureSampleLevel(source, source_sampler, uv + texel * vec2<f32>(-0.5, -0.5), 0.0).r;
    let b = textureSampleLevel(source, source_sampler, uv + texel * vec2<f32>(0.5, -0.5), 0.0).r;
    let c = textureSampleLevel(source, source_sampler, uv + texel * vec2<f32>(-0.5, 0.5), 0.0).r;
    let d = textureSampleLevel(source, source_sampler, uv + texel * vec2<f32>(0.5, 0.5), 0.0).r;
    return vec4<f32>(min(min(a, b), min(c, d)), 0.0, 0.0, 1.0);
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> FullscreenVertexOutput {
    return fullscreen_vertex(fullscreen_corner(index));
}
