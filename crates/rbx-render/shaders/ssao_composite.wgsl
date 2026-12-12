// SSAO composite.
//
// Reference: `SSAOCompositVS`/`SSAOCompositFS`. The vertex pass hands the
// fragment five sample points: the centre plus four neighbours two
// half-resolution texels out along the screen axes. A neighbour joins the
// average when its stored depth is within 0.0008 (0.4 studs) of the
// full-resolution geometry depth. When the centre's AO depth disagrees with
// that geometry depth by more than 0.00004 (0.02 studs) the neighbour
// average replaces the bilinear centre sample; otherwise the centre value is
// kept. Sky stays fully open.

struct SsaoCompositeUniforms {
    params: vec4<f32>, // xy: 1 / half-resolution size, z: neighbour depth match, w: centre disagreement
    depth: vec4<f32>,  // x: near plane, y: far plane, z: depth scale, w: deepest geometry value
};

@group(0) @binding(0) var<uniform> ssao: SsaoCompositeUniforms;
@group(0) @binding(1) var ao_map: texture_2d<f32>;
@group(0) @binding(2) var ao_sampler: sampler;
@group(0) @binding(3) var depth_texture: texture_depth_2d;
@group(0) @binding(4) var depth_sampler: sampler;

fn normalised_depth(raw: f32) -> f32 {
    if raw >= 1.0 {
        return 1.0;
    }
    let near = ssao.depth.x;
    let far = ssao.depth.y;
    let view = near * far / max(far - raw * (far - near), 1.0e-6);
    return min(view * ssao.depth.z, ssao.depth.w);
}

@fragment
fn fs_main(input: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let uv = input.uv;
    let centre = textureSampleLevel(ao_map, ao_sampler, uv, 0.0);
    let step = ssao.params.xy * 2.0;
    let left = textureSampleLevel(ao_map, ao_sampler, uv - vec2<f32>(step.x, 0.0), 0.0);
    let right = textureSampleLevel(ao_map, ao_sampler, uv + vec2<f32>(step.x, 0.0), 0.0);
    let down = textureSampleLevel(ao_map, ao_sampler, uv - vec2<f32>(0.0, step.y), 0.0);
    let up = textureSampleLevel(ao_map, ao_sampler, uv + vec2<f32>(0.0, step.y), 0.0);
    let raw = textureSampleLevel(depth_texture, depth_sampler, uv, 0);
    let geometry = normalised_depth(raw);
    let weights = vec4<f32>(
        select(0.0, 1.0, abs(left.y - geometry) < ssao.params.z),
        select(0.0, 1.0, abs(right.y - geometry) < ssao.params.z),
        select(0.0, 1.0, abs(down.y - geometry) < ssao.params.z),
        select(0.0, 1.0, abs(up.y - geometry) < ssao.params.z),
    );
    let count = dot(weights, vec4<f32>(1.0));
    let neighbour = dot(vec4<f32>(left.x, right.x, down.x, up.x), weights) / max(count, 1.0);
    var occlusion = centre.x;
    if count > 0.5 && abs(centre.y - geometry) * count > ssao.params.w {
        occlusion = neighbour;
    }
    if raw >= 1.0 {
        occlusion = 1.0;
    }
    return vec4<f32>(occlusion, 0.0, 0.0, 1.0);
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> FullscreenVertexOutput {
    return fullscreen_vertex(fullscreen_corner(index));
}
