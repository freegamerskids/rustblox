// Local-light EVSM blur.
//
// One pass per face. The horizontal step reads the light's depth layer and
// warps every tap into the positive EVSM moment pair, exactly the structure
// of the reference's `ShadowEvsmHBlurDFS_*`; the vertical step blurs the
// moment pair into a second moments texture, like `ShadowEvsmVBlurLFS_*`.
// The lighting shaders reconstruct visibility from the blurred pair.
//
// The pass writes one layer of an Rg16Float array. Both source textures are
// bound on every run; `params.w` selects the depth source (0) or the moments
// source (1).

struct BlurUniforms {
    params: vec4<f32>,  // direction.xy in texels, radius in texels, source mode
    texel: vec4<f32>,   // 1/w, 1/h, w, h
    layer: vec4<u32>,   // texture-array layer
};

@group(0) @binding(0) var<uniform> blur: BlurUniforms;
@group(0) @binding(1) var depth_map: texture_depth_2d_array;
@group(0) @binding(2) var moments_map: texture_2d_array<f32>;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(fullscreen_corner(index), 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let coord = vec2<i32>(floor(position.xy));
    let size = vec2<i32>(i32(blur.texel.z), i32(blur.texel.w));
    let last = size - vec2<i32>(1);
    let layer = i32(blur.layer.x);
    let radius = i32(round(max(blur.params.z, 1.0)));
    let sigma = max(f32(radius) * 0.5, 0.75);
    let direction = vec2<i32>(
        i32(round(blur.params.x)),
        i32(round(blur.params.y)),
    );
    let warps_depth = blur.params.w < 0.5;
    var moments = vec2<f32>(0.0);
    var weight_sum = 0.0;
    for (var step = -radius; step <= radius; step = step + 1) {
        let tap = clamp(coord + direction * step, vec2<i32>(0), last);
        var sample: vec2<f32>;
        if warps_depth {
            let moment = local_evsm_moment(textureLoad(depth_map, tap, layer, 0));
            sample = vec2<f32>(moment, moment * moment);
        } else {
            sample = textureLoad(moments_map, tap, layer, 0).xy;
        }
        let weight = exp(-0.5 * f32(step * step) / (sigma * sigma));
        moments = moments + sample * weight;
        weight_sum = weight_sum + weight;
    }
    return vec4<f32>(moments / max(weight_sum, 1.0e-6), 0.0, 1.0);
}
