// Sun shadow transmittance pass.
//
// Every caster rasterises into the single-channel transmittance target with a
// multiply blend and no depth test, clear to 1. The fragment writes the
// caster's transmittance (`1 - opacity`), so an opaque caster zeroes the
// texel and overlapping transparent casters multiply. The scene and terrain
// shaders multiply the shadowed fraction by this value, which is how a
// partially transparent caster attenuates the sun shadow.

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

struct ShadowUniforms {
    light_view_proj: mat4x4<f32>,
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

@fragment
fn fs_main() -> @location(0) f32 {
    return clamp(1.0 - draw.albedo.w, 0.0, 1.0);
}
