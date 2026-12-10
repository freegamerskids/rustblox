// Sun rays: a radial halo around the screen-space sun, occluded by opaque
// geometry through the depth buffer.

struct SunRaysUniforms {
    sun_screen: vec4<f32>, // xyz uv of the sun, w intensity
    params: vec4<f32>,     // width, height, radius in pixels, unused
    sun_color: vec4<f32>,  // rgb
};

@group(0) @binding(0) var<uniform> rays: SunRaysUniforms;
@group(0) @binding(1) var depth_texture: texture_depth_2d;
@group(0) @binding(2) var depth_sampler: sampler;

fn sky_depth(depth: f32) -> f32 {
    return select(0.0, 1.0, depth >= 0.99999);
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> FullscreenVertexOutput {
    return fullscreen_vertex(fullscreen_corner(index));
}

@fragment
fn fs_main(input: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    if rays.sun_screen.w <= 0.0 {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    let dimensions = vec2<f32>(max(rays.params.x, 1.0), max(rays.params.y, 1.0));
    let radius = rays.params.z;
    var total = 0.0;
    for (var i = 0u; i < 32u; i = i + 1u) {
        let angle = f32(i) * 6.2831853 / 32.0;
        let direction = vec2<f32>(cos(angle), sin(angle)) / dimensions;
        var visible = 0.0;
        for (var s = 1u; s <= 8u; s = s + 1u) {
            let distance = radius * f32(s) / 8.0;
            let offset = direction * distance;
            let uv = rays.sun_screen.xy + offset;
            if uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 {
                continue;
            }
            let pixel = vec2<i32>(uv * dimensions);
            let depth = textureLoad(depth_texture, pixel, 0);
            let weight = exp(-distance / max(radius, 1.0));
            visible = visible + weight * sky_depth(depth);
        }
        total = total + visible;
    }
    let coverage = total / (32.0 * 8.0);
    return vec4<f32>(rays.sun_color.rgb * rays.sun_screen.w * coverage, 1.0);
}
