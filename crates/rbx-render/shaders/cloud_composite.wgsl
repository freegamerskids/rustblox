// Cloud composite: upsample the half-resolution cloud target with the
// reference CloudsCompFS 3x3 tent filter and blend it over the sky.
//
// The cloud target holds a premultiplied linear radiance in rgb and coverage
// in a. `CloudsCompFS` stores sqrt-encoded colours because the reference scene
// target uses its sqrt HDR convention; rustblox targets are already
// `Rgba16Float` linear, so this pass writes the premultiplied values straight
// into the scene with a `one, one-minus-src-alpha` blend. It runs directly
// after the sky draw and before any geometry, so clouds never cover a part.

@group(1) @binding(0) var cloud_texture: texture_2d<f32>;
@group(1) @binding(1) var cloud_sampler: sampler;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> FullscreenVertexOutput {
    return fullscreen_vertex(fullscreen_corner(index));
}

@fragment
fn fs_main(input: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let texel = 1.0 / vec2<f32>(textureDimensions(cloud_texture));
    // Weights 1 2 1 / 2 4 2 / 1 2 1 over 16, matching the reference
    // composite and its 4/2/1 edge and corner taps.
    var sum = vec4<f32>(0.0);
    for (var y = -1; y <= 1; y = y + 1) {
        for (var x = -1; x <= 1; x = x + 1) {
            let offset = vec2<f32>(f32(x), f32(y)) * texel;
            let weight = f32((2 - abs(x)) * (2 - abs(y)));
            sum += textureSampleLevel(cloud_texture, cloud_sampler, input.uv + offset, 0.0)
                * weight;
        }
    }
    return sum * (1.0 / 16.0);
}
