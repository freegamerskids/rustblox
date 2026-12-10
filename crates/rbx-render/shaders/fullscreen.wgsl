// Copy or additive-composite a texture. Used for the final blit to a host
// target and for accumulating post-effect contributions.

struct FullscreenUniforms {
    params: vec4<f32>, // mode: 0 encoded copy, 1 linear copy (decode sRGB)
};

@group(0) @binding(0) var<uniform> fullscreen: FullscreenUniforms;
@group(0) @binding(1) var source: texture_2d<f32>;
@group(0) @binding(2) var source_sampler: sampler;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> FullscreenVertexOutput {
    return fullscreen_vertex(fullscreen_corner(index));
}

@fragment
fn fs_main(input: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let color = textureSampleLevel(source, source_sampler, input.uv, 0.0);
    if fullscreen.params.x >= 0.5 {
        return vec4<f32>(
            srgb_decode(color.r),
            srgb_decode(color.g),
            srgb_decode(color.b),
            color.a,
        );
    }
    return color;
}
