// SSAO depth prepass.
//
// Reference: `SSAOFS` reads the full-resolution geometry depth map
// (`geomMapTexture.x`) that the reference renderer fills before lighting.
// This pass produces the depth side of that map from the scene's own
// view-projection so the occlusion chain can run before the lit pass.
// Depth only: the fixed-function depth state writes the visible surface.

struct FramePrefix {
    view_proj: mat4x4<f32>,
};

struct DrawPrefix {
    model: mat4x4<f32>,
};

@group(0) @binding(0) var<uniform> frame: FramePrefix;
@group(1) @binding(0) var<uniform> draw: DrawPrefix;

struct VertexInput {
    @location(0) position: vec3<f32>,
};

@vertex
fn vs_main(input: VertexInput) -> @builtin(position) vec4<f32> {
    return frame.view_proj * draw.model * vec4<f32>(input.position, 1.0);
}
