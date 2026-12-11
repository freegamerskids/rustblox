// Highlight fill and outline composite.
//
// The display target already holds sRGB-encoded pixels from the tonemap. The
// scene-colour target therefore receives the interior fill where the
// silhouette mask is set and the outline ring where the dilated mask extends
// past it. Colours are authored display-referred, so they are written without
// a transfer function; the pipeline blends premultiplied with
// One / OneMinusSrcAlpha, which matches the scene pass. The mask sampler is
// nearest, so a one-pixel outline ring keeps its full authored opacity and is
// not faded by bilinear taps. Highlights are not fogged, exposed or tone
// mapped; they compose after the post chain and before the 2D overlay.

struct HighlightUniforms {
    fill: vec4<f32>,     // rgb
    outline: vec4<f32>,  // rgb
    alpha: vec4<f32>,    // fill opacity, outline opacity, unused, unused
};

@group(0) @binding(0) var<uniform> highlight: HighlightUniforms;
@group(0) @binding(1) var mask_texture: texture_2d<f32>;
@group(0) @binding(2) var outline_texture: texture_2d<f32>;
@group(0) @binding(3) var mask_sampler: sampler;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> FullscreenVertexOutput {
    return fullscreen_vertex(fullscreen_corner(index));
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = position.xy / vec2<f32>(
        max(f32(textureDimensions(mask_texture).x), 1.0),
        max(f32(textureDimensions(mask_texture).y), 1.0),
    );
    let inside = textureSampleLevel(mask_texture, mask_sampler, uv, 0).r;
    if inside >= 0.5 {
        let alpha = clamp(highlight.alpha.x, 0.0, 1.0);
        return vec4<f32>(highlight.fill.rgb * alpha, alpha);
    }
    let ring = textureSampleLevel(outline_texture, mask_sampler, uv, 0).r;
    if ring >= 0.5 {
        let alpha = clamp(highlight.alpha.y, 0.0, 1.0);
        return vec4<f32>(highlight.outline.rgb * alpha, alpha);
    }
    return vec4<f32>(0.0);
}
