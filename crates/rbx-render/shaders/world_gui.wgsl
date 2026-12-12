// World-space GUI quads.
//
// Each item is one camera-facing billboard quad or one part-face rectangle
// sampling an offscreen GUI canvas. The pass runs after the display transform,
// so the canvas texels are already sRGB-encoded exactly like the 2D overlay.
// Canvas content is premultiplied; the fragment stage multiplies RGB by the
// item's brightness/light tint and leaves alpha unchanged.
//
// Non-`AlwaysOnTop` items compare their projected depth against the scene's
// depth buffer with a small tolerance. `AlwaysOnTop` items skip the test. The
// canvas is rendered from the layer's 2D draw list into an `Rgba8Unorm`
// texture by the overlay pass, which is why sampling returns display-encoded
// values that blend directly into the encoded display target.

struct WorldGuiUniforms {
    view_proj: mat4x4<f32>,
    target_size: vec2<f32>,
    depth_epsilon: f32,
    _pad: f32,
};

@group(0) @binding(0) var<uniform> uniforms: WorldGuiUniforms;
@group(1) @binding(0) var scene_depth: texture_depth_2d;
@group(2) @binding(0) var canvas: texture_2d<f32>;
@group(2) @binding(1) var canvas_sampler: sampler;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) tint: vec4<f32>,
    @location(3) params: vec2<f32>,
};

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) tint: vec4<f32>,
    @location(2) @interpolate(flat) params: vec2<f32>,
};

@vertex
fn vs_main(input: VertexIn) -> VertexOut {
    var output: VertexOut;
    output.clip = uniforms.view_proj * vec4<f32>(input.position, 1.0);
    output.uv = input.uv;
    output.tint = input.tint;
    output.params = input.params;
    return output;
}

@fragment
fn fs_main(input: VertexOut) -> @location(0) vec4<f32> {
    let sampled = textureSample(canvas, canvas_sampler, input.uv);
    if input.params.x > 0.5 {
        let pixel = vec2<i32>(input.clip.xy);
        let scene = textureLoad(scene_depth, pixel, 0);
        if input.clip.z - input.params.y > scene + uniforms.depth_epsilon {
            discard;
        }
    }
    return vec4<f32>(sampled.rgb * input.tint.rgb, sampled.a);
}
