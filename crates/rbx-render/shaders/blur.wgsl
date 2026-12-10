// Depth-of-field and Gaussian blur pass.
//
// Each pass computes the per-pixel blur strength from the depth buffer and
// mixes the depth-of-field and BlurEffect sigmas in quadrature. The two
// passes are a separable Gaussian along the direction in `params.xy`.

struct BlurUniforms {
    inv_view_proj: mat4x4<f32>,
    camera_position: vec4<f32>,   // xyz
    params: vec4<f32>,            // direction x, direction y, constant sigma, use depth-of-field
    texel: vec4<f32>,             // 1 / width, 1 / height
    dof_count: vec4<f32>,         // x number of depth-of-field effects
    dof_effects: array<vec4<f32>, 8>, // focus distance, in-focus radius, near intensity, far intensity
};

@group(0) @binding(0) var<uniform> blur: BlurUniforms;
@group(0) @binding(1) var source: texture_2d<f32>;
@group(0) @binding(2) var source_sampler: sampler;
@group(0) @binding(3) var depth_texture: texture_depth_2d;

fn dof_strength(distance: f32) -> f32 {
    var strength = 0.0;
    let count = min(u32(blur.dof_count.x + 0.5), 8u);
    for (var i = 0u; i < count; i = i + 1u) {
        let effect = blur.dof_effects[i];
        let focus = effect.x;
        let radius = max(effect.y, 0.0);
        let near = effect.z;
        let far = effect.w;
        let near_start = focus - radius;
        let far_start = focus + radius;
        var value = 0.0;
        if distance < near_start {
            let near_band = max(near_start, 0.001);
            value = near * clamp((near_start - distance) / near_band, 0.0, 1.0);
        } else if distance > far_start {
            value = far * (1.0 - exp(-(distance - far_start) / max(focus, 1.0)));
        }
        strength = max(strength, value);
    }
    return strength;
}

fn distance_at_depth(depth: f32) -> f32 {
    let ndc = vec2<f32>(0.0, 0.0);
    let clip = vec4<f32>(ndc, depth, 1.0);
    let world = blur.inv_view_proj * clip;
    let position = world.xyz / max(world.w, 1.0e-6);
    return length(position - blur.camera_position.xyz);
}

fn sigma_for(uv: vec2<f32>) -> f32 {
    var sigma = blur.params.z;
    if blur.params.w >= 0.5 {
        let dimensions = vec2<i32>(
            i32(round(1.0 / max(blur.texel.x, 1.0e-6))),
            i32(round(1.0 / max(blur.texel.y, 1.0e-6))),
        );
        let pixel = vec2<i32>(clamp(uv * vec2<f32>(dimensions), vec2<f32>(0.0), vec2<f32>(dimensions) - vec2<f32>(1.0)));
        let depth = textureLoad(depth_texture, pixel, 0);
        let dof_sigma = 24.0 * dof_strength(distance_at_depth(depth));
        sigma = sqrt(sigma * sigma + dof_sigma * dof_sigma);
    }
    return sigma;
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> FullscreenVertexOutput {
    return fullscreen_vertex(fullscreen_corner(index));
}

@fragment
fn fs_main(input: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    var sigma = sigma_for(input.uv);
    if blur.params.w < 0.5 && blur.params.z <= 0.01 {
        return vec4<f32>(textureSampleLevel(source, source_sampler, input.uv, 0.0).rgb, sigma);
    }
    if sigma < 0.01 {
        return vec4<f32>(textureSampleLevel(source, source_sampler, input.uv, 0.0).rgb, sigma);
    }
    let radius = i32(clamp(ceil(min(3.0 * sigma, 32.0)), 1.0, 32.0));
    let direction = blur.params.xy * blur.texel.xy;
    var color = vec3<f32>(0.0);
    var total = 0.0;
    for (var i = -radius; i <= radius; i = i + 1) {
        let offset = f32(i);
        let weight = exp(-(offset * offset) / (2.0 * sigma * sigma));
        color = color + textureSampleLevel(source, source_sampler, input.uv + direction * offset, 0.0).rgb * weight;
        total = total + weight;
    }
    return vec4<f32>(color / total, sigma);
}
