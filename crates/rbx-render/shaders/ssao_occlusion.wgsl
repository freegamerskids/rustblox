// SSAO occlusion pass.
//
// Reference: `SSAOFS`. The reference chain walks eight directions at 45°
// steps with two opposite taps per ring, rings at 0.1..0.8 of the kernel
// radius and a per-pixel rotation from its random map. The radius is
// `radius_uv / depth`, clamped to 10..100 texels, and large radii read a
// coarser depth mip with `log2(0.1 * radius_texels) - 2`. It stores
// (occlusion, depth) so the blur and composite keep a depth for their edge
// stops.
//
// Depth test. The reference turns a tap's depth difference into a soft score
// with `125 / sqrt(1 - r²)` (saturating at `0.004 * sqrt(1 - r²)` in its
// 1/500-stud units, which is `2 * sqrt(1 - r²)` studs) and gates the ring by
// the nearer tap; its packed geometry map carries a per-pixel mask that
// suppresses the resulting grazing-angle darkening. rustblox has no packed
// G-buffer, so the pair's mean depth is compared instead: on any plane the
// two opposite taps average back to the centre depth (depth is convex away
// from the camera, so the mean is never nearer), and only a tap pair whose
// mean is genuinely in front of the centre counts as occluded. This keeps
// the reference's kernel, radius projection and depth tolerance while
// leaving a flat plane exactly open.
//
// Taps more than 499 studs away read the pyramid's 0.998 clamp and sky reads
// 1.0; the reference skips the sky centre (`depth > 0.99`) for the same
// reason.

struct SsaoOcclusionUniforms {
    radius: vec4<f32>, // xy: UV radius per unit normalised depth (perspective), zw: UV radius (orthographic)
    params: vec4<f32>, // x: perspective, y: minimum radius in texels, z: maximum radius in texels, w: maximum mip
    texel: vec4<f32>,  // xy: 1 / half-resolution size
    kernel: vec4<f32>, // x: direction count, y: occlusion strength
};

@group(0) @binding(0) var<uniform> ssao: SsaoOcclusionUniforms;
@group(0) @binding(1) var depth_pyramid: texture_2d<f32>;
@group(0) @binding(2) var depth_sampler: sampler;

// A hash without sine: stable across adapters and repeatable frame to frame.
fn rotation(value: vec2<f32>) -> f32 {
    var p = fract(value * vec2<f32>(0.1031, 0.1030));
    p = p + vec2<f32>(dot(p, p.yx + vec2<f32>(33.33, 33.33)));
    return fract((p.x + p.y) * p.x);
}

@fragment
fn fs_main(input: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let uv = input.uv;
    let centre = textureSampleLevel(depth_pyramid, depth_sampler, uv, 0.0).r;
    // The reference treats anything past its deepest geometry value as sky.
    if centre > 0.99 {
        return vec4<f32>(1.0, centre, 0.0, 1.0);
    }
    var radius = ssao.radius.zw;
    if ssao.params.x >= 0.5 {
        radius = ssao.radius.xy / max(centre, 1.0e-3);
    }
    radius = clamp(radius, ssao.texel.xy * ssao.params.y, ssao.texel.xy * ssao.params.z);
    let texel_radius = length(radius / ssao.texel.xy);
    let lod = clamp(log2(max(0.1 * texel_radius, 1.0e-4)) - 2.0, 0.0, ssao.params.w);
    let directions = u32(ssao.kernel.x + 0.5);
    let angle = rotation(floor(input.position.xy / 4.0)) * 6.28318530718;
    let step = 6.28318530718 / f32(max(directions, 1u));
    var occluded = 0.0;
    for (var i = 0u; i < directions; i = i + 1u) {
        let index = f32(i);
        let ring = (index + 1.0) * 0.1;
        let direction = vec2<f32>(cos(index * step + angle), sin(index * step + angle));
        let offset = direction * ring * radius;
        let left = textureSampleLevel(depth_pyramid, depth_sampler, uv + offset, lod).r;
        let right = textureSampleLevel(depth_pyramid, depth_sampler, uv - offset, lod).r;
        // 0.004 * sqrt(1 - r²) is the reference's saturation difference in
        // its 1/500-stud units: 2 studs at the ring nearest the centre.
        let tolerance = 0.004 * sqrt(max(1.0 - ring * ring, 1.0e-4));
        occluded = occluded + clamp((centre - 0.5 * (left + right)) / tolerance, 0.0, 1.0);
    }
    let openness = clamp(1.0 - ssao.kernel.y * occluded / f32(max(directions, 1u)), 0.0, 1.0);
    return vec4<f32>(openness, centre, 0.0, 1.0);
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> FullscreenVertexOutput {
    return fullscreen_vertex(fullscreen_corner(index));
}
