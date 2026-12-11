// Highlight outline dilation.
//
// A separable maximum filter over the silhouette mask. The horizontal pass
// writes the intermediate target and the vertical pass writes the final
// dilation, so a radius of `LineThickness` pixels costs `2 * radius + 1`
// samples per pass instead of a square kernel. The uniform's direction is
// `(1, 0)` or `(0, 1)` in texel units.

struct DilateUniforms {
    texel: vec4<f32>,   // 1/width, 1/height, unused, unused
    params: vec4<f32>,  // direction x, direction y, radius in pixels, unused
};

@group(0) @binding(0) var<uniform> dilate: DilateUniforms;
@group(0) @binding(1) var mask_texture: texture_2d<f32>;
@group(0) @binding(2) var mask_sampler: sampler;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> FullscreenVertexOutput {
    return fullscreen_vertex(fullscreen_corner(index));
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) f32 {
    let uv = position.xy * dilate.texel.xy;
    let radius = min(i32(dilate.params.z + 0.5), 16);
    let step = dilate.params.xy * dilate.texel.xy;
    var maximum = 0.0;
    for (var offset = -radius; offset <= radius; offset = offset + 1) {
        let coordinate = uv + step * f32(offset);
        maximum = max(maximum, textureSampleLevel(mask_texture, mask_sampler, coordinate, 0).r);
    }
    return maximum;
}
