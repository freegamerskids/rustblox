// Bloom generation for the reference's layer model.
//
// The reference chain is `DownSampleGjoelFS` (bright pass at half resolution),
// `DownSampleGjoelMipFS` (mip downsample), `Blur1FS`..`Blur7FS` (separable
// Gaussian at half-integer tap offsets), `UpSampleTentFS` (tent accumulation)
// and the `sqrt(4x^2)` layer composition of `FXCompositingFS` /
// `ImageProcessBloomFS`. See `docs/spec/render.md` section 2.14.
//
// Our mip targets are `Rgba16Float` but hold the same sqrt-encoded values the
// reference stores in `Rgba8`: the bright pass writes `sqrt(clamp(x * 0.25))`,
// the mip, blur and upsample passes operate on those stored values, and the
// tonemap decodes the result (`4 * x^2`) with the same 4.0 ceiling.
//
// Modes: 0 bright + downsample, 1 mip downsample, 2 Gaussian blur,
// 3 tent upsample (drawn with additive blending into the destination level).

struct BloomUniforms {
    // mode, threshold, intensity (bright), sigma (blur)
    params: vec4<f32>,
    // source texel x, source texel y (bright/downsample/blur) or destination
    // texel x, y (upsample)
    texel: vec4<f32>,
    // upsample weight, blur horizontal flag, unused, unused
    misc: vec4<f32>,
};

@group(0) @binding(0) var<uniform> bloom: BloomUniforms;
@group(0) @binding(1) var source: texture_2d<f32>;
@group(0) @binding(2) var source_sampler: sampler;

// The tent upsample accumulates levels with weight 0.5; the bright pass is
// divided by the sum of the pyramid weights (1 + 0.5 + 0.25 + 0.125) so that
// `BloomEffect.Intensity` keeps its meaning as an average strength.
const BLOOM_PYRAMID_NORMALISATION: f32 = 1.875;
// The reference's bright-pass knee has a 0.001 tail so that a black pixel
// yields zero instead of a division by zero.
const BLOOM_KNEE_TAIL: f32 = 0.001;
// The reference's 9-tap downsample grid uses a 0.75-texel cross and
// 0.7051227-texel diagonals (`DownSampleGjoel8UVVS`).
const GJOEL_AXIS: f32 = 0.75;
const GJOEL_DIAGONAL: f32 = 0.7051227;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> FullscreenVertexOutput {
    return fullscreen_vertex(fullscreen_corner(index));
}

// NaN samples are sanitised to zero so a malformed radiance value cannot
// poison every pixel of a blurred level.
fn finite_or_zero(value: f32) -> f32 {
    return select(0.0, value, value == value);
}

fn sample_sanitised(uv: vec2<f32>) -> vec3<f32> {
    let color = textureSampleLevel(source, source_sampler, uv, 0.0).rgb;
    return vec3<f32>(
        finite_or_zero(color.r),
        finite_or_zero(color.g),
        finite_or_zero(color.b),
    );
}

// The reference's storage window: an encoded value of 1 decodes to 4.
fn encode_layer(color: vec3<f32>) -> vec3<f32> {
    return sqrt(clamp(color * 0.25, vec3<f32>(0.0), vec3<f32>(1.0)));
}

// `DownSampleGjoelFS`: the nine samples of the rotated 2x2 grid, averaged.
// `DownSampleGjoelMipFS` uses the same grid with no knee on the stored,
// sqrt-encoded values of the previous level.
fn gjoel_average(uv: vec2<f32>) -> vec3<f32> {
    let axis = bloom.texel.xy * GJOEL_AXIS;
    let diagonal = bloom.texel.xy * GJOEL_DIAGONAL;
    var sum = sample_sanitised(uv);
    sum = sum + sample_sanitised(uv + vec2<f32>(axis.x, 0.0));
    sum = sum + sample_sanitised(uv - vec2<f32>(axis.x, 0.0));
    sum = sum + sample_sanitised(uv + vec2<f32>(0.0, axis.y));
    sum = sum + sample_sanitised(uv - vec2<f32>(0.0, axis.y));
    sum = sum + sample_sanitised(uv + diagonal);
    sum = sum + sample_sanitised(uv - diagonal);
    sum = sum + sample_sanitised(uv + vec2<f32>(diagonal.x, -diagonal.y));
    sum = sum + sample_sanitised(uv - vec2<f32>(diagonal.x, -diagonal.y));
    return sum * (1.0 / 9.0);
}

// `DownSampleGjoelFS`'s threshold knee: the maximum channel drives a factor
// that is zero at the threshold and approaches the intensity above it.
fn bright_weight(color: vec3<f32>, threshold: f32) -> f32 {
    let peak = max(max(color.r, color.g), color.b);
    return max(peak - threshold, 0.0) / (peak + BLOOM_KNEE_TAIL);
}

// `Blur1FS`..`Blur7FS`: taps at 1.5, 3.5, ... source texels along one axis
// with `exp(-d^2 / (2 sigma^2))`; the reference selects the tap count from the
// radius, capped at seven pairs (`Blur7FS`).
fn separable_blur(uv: vec2<f32>) -> vec3<f32> {
    let sigma = max(bloom.params.w, 0.01);
    let pairs = i32(clamp(ceil(1.5 * sigma), 1.0, 7.0));
    let direction = select(
        vec2<f32>(bloom.texel.x, 0.0),
        vec2<f32>(0.0, bloom.texel.y),
        bloom.misc.y > 0.5,
    );
    let denominator = 2.0 * sigma * sigma;
    var color = sample_sanitised(uv);
    var total = 1.0;
    for (var i = 0; i < pairs; i = i + 1) {
        let distance = f32(i) * 2.0 + 1.5;
        let weight = exp(-(distance * distance) / denominator);
        color = color
            + (sample_sanitised(uv + direction * distance)
                + sample_sanitised(uv - direction * distance)) * weight;
        total = total + 2.0 * weight;
    }
    return color / total;
}

// `UpSampleTentFS`: the separable (1, 2, 1) tent over the destination texel
// grid, scaled by the per-level weight.
fn tent_upsample(uv: vec2<f32>) -> vec3<f32> {
    let texel = bloom.texel.xy;
    var sum = vec3<f32>(0.0);
    for (var j = -1; j <= 1; j = j + 1) {
        let wy = 2.0 - abs(f32(j));
        for (var i = -1; i <= 1; i = i + 1) {
            let wx = 2.0 - abs(f32(i));
            sum = sum + sample_sanitised(uv + vec2<f32>(f32(i), f32(j)) * texel) * (wx * wy);
        }
    }
    return sum * (0.0625 * bloom.misc.x);
}

@fragment
fn fs_main(input: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let mode = u32(bloom.params.x + 0.5);
    if mode == 0u {
        let average = gjoel_average(input.uv);
        let intensity = bloom.params.z / BLOOM_PYRAMID_NORMALISATION;
        let bright = average * bright_weight(average, bloom.params.y) * intensity;
        return vec4<f32>(encode_layer(bright), 1.0);
    }
    if mode == 1u {
        return vec4<f32>(gjoel_average(input.uv), 1.0);
    }
    if mode == 2u {
        return vec4<f32>(separable_blur(input.uv), 1.0);
    }
    return vec4<f32>(tent_upsample(input.uv), 1.0);
}
