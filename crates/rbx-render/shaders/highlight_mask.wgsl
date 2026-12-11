// Highlight silhouette mask pass.
//
// Every drawn part of a Highlight target rasterises into a single-channel
// mask. The pipeline's depth state selects the highlight DepthMode:
// AlwaysOnTop compares Always, Occluded compares LessEqual against the scene
// depth loaded from the main pass. The mask writes no depth.

struct DrawUniforms {
    model: mat4x4<f32>,
    normal_matrix: mat3x3<f32>,
    albedo: vec4<f32>,
    material: vec4<f32>,
    emission: vec4<f32>,
    emissive: vec4<f32>,
    flags: vec4<u32>,
};

struct MaskFrame {
    view_proj: mat4x4<f32>,
};

@group(0) @binding(0) var<uniform> frame: MaskFrame;
@group(1) @binding(0) var<uniform> draw: DrawUniforms;

struct VertexInput {
    @location(0) position: vec3<f32>,
};

@vertex
fn vs_main(input: VertexInput) -> @builtin(position) vec4<f32> {
    return frame.view_proj * draw.model * vec4<f32>(input.position, 1.0);
}

@fragment
fn fs_main() -> @location(0) f32 {
    return 1.0;
}
