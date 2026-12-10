// Bloom bright pass and separable Gaussian blur.

struct BloomUniforms {
    params: vec4<f32>,     // mode (0 bright, 1 blur), threshold, intensity, sigma
    texel_dir: vec4<f32>,  // direction x, direction y, 1 / width, 1 / height
};

@group(0) @binding(0) var<uniform> bloom: BloomUniforms;
@group(0) @binding(1) var source: texture_2d<f32>;
@group(0) @binding(2) var source_sampler: sampler;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> FullscreenVertexOutput {
    return fullscreen_vertex(fullscreen_corner(index));
}

fn bright_weight(color: vec3<f32>, threshold: f32) -> f32 {
    let y = luminance(color);
    if threshold >= 1.0 {
        return select(0.0, 1.0, y >= 1.0 - 1.0e-6);
    }
    return max(0.0, 1.0 - threshold / max(y, 1.0e-6));
}

@fragment
fn fs_main(input: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let mode = u32(bloom.params.x + 0.5);
    if mode == 0u {
        let color = textureSampleLevel(source, source_sampler, input.uv, 0.0).rgb;
        let weight = bright_weight(color, bloom.params.y);
        return vec4<f32>(color * weight * bloom.params.z, 1.0);
    }
    let sigma = bloom.params.w;
    if sigma < 0.01 {
        return textureSampleLevel(source, source_sampler, input.uv, 0.0);
    }
    let radius = i32(clamp(ceil(min(3.0 * sigma, 32.0)), 1.0, 32.0));
    let direction = bloom.texel_dir.xy * bloom.texel_dir.zw;
    var color = vec3<f32>(0.0);
    var total = 0.0;
    for (var i = -radius; i <= radius; i = i + 1) {
        let offset = f32(i);
        let weight = exp(-(offset * offset) / (2.0 * sigma * sigma));
        color = color + textureSampleLevel(source, source_sampler, input.uv + direction * offset, 0.0).rgb * weight;
        total = total + weight;
    }
    return vec4<f32>(color / total, 1.0);
}
