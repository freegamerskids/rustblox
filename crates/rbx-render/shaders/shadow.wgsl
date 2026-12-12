// Sun shadow depth pass: a depth-only orthographic projection centred on the
// camera Focus point, covering the spec's 512-stud cube. Opaque and
// partially transparent casters both write depth; the companion
// `shadow_transmit.wgsl` pass stores each caster's transmittance.

struct ShadowUniforms {
    light_view_proj: mat4x4<f32>,
};

struct DrawUniforms {
    model: mat4x4<f32>,
    normal_matrix: mat3x3<f32>,
    albedo: vec4<f32>,
    material: vec4<f32>,
    emission: vec4<f32>,
    emissive: vec4<f32>,
    flags: vec4<u32>,
    texture_params: vec4<f32>,  // x material tile, y studs per tile, z uv mode, w unused
};

@group(0) @binding(0) var<uniform> shadow: ShadowUniforms;
@group(1) @binding(0) var<uniform> draw: DrawUniforms;

struct VertexInput {
    @location(0) position: vec3<f32>,
};

@vertex
fn vs_main(input: VertexInput) -> @builtin(position) vec4<f32> {
    return shadow.light_view_proj * draw.model * vec4<f32>(input.position, 1.0);
}
