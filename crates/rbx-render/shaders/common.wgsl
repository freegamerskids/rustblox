// Shared WGSL helpers for the rustblox GPU backend.
//
// These functions are authored for rustblox from the formulas in
// docs/spec/rendering.md. The display transform, fog and shadow helpers follow
// the pass structure of the pinned client's shader pack that the owner keeps
// as a rendering reference; docs/spec/render.md records which reference pass
// each one is modelled on. The file is a snippet: the backend prepends it to
// every pass module, and it also validates as a standalone WGSL module.

struct FullscreenVertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

// The clip-space corner of a single triangle that covers the whole quad.
// Entry points take `@builtin(vertex_index)` themselves; a builtin may only
// appear on an entry-point parameter.
fn fullscreen_corner(index: u32) -> vec2<f32> {
    var corners = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    return corners[index];
}

fn fullscreen_vertex(corner: vec2<f32>) -> FullscreenVertexOutput {
    var output: FullscreenVertexOutput;
    output.position = vec4<f32>(corner, 0.0, 1.0);
    output.uv = vec2<f32>(
        corner.x * 0.5 + 0.5,
        1.0 - (corner.y * 0.5 + 0.5),
    );
    return output;
}

// The spec's display-referred sRGB transfer functions.
fn srgb_encode(x: f32) -> f32 {
    let v = clamp(x, 0.0, 1.0);
    if v <= 0.0031308 {
        return 12.92 * v;
    }
    return 1.055 * pow(v, 1.0 / 2.4) - 0.055;
}

fn srgb_decode(x: f32) -> f32 {
    let v = clamp(x, 0.0, 1.0);
    if v <= 0.04045 {
        return v / 12.92;
    }
    return pow((v + 0.055) / 1.055, 2.4);
}

fn luminance(color: vec3<f32>) -> f32 {
    return dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// ---------------------------------------------------------------------------
// Display transform
// ---------------------------------------------------------------------------

// The reference display pass (ImageProcessFS) maps each exposed linear channel
// with `x * (a*x + b) / (x * (a*x + c) + d) * scale`. The parameters below are
// rustblox's values in that family, fitted to the ACES approximation: the
// reference exposes them as runtime constants.
const TONEMAP_CURVE_A: f32 = 2.51;
const TONEMAP_CURVE_B: f32 = 0.03;
const TONEMAP_CURVE_C: f32 = 0.59;
const TONEMAP_CURVE_D: f32 = 0.14;
const TONEMAP_CURVE_SCALE: f32 = 1.0;

// One exposed linear channel through the reference curve, clamped to the
// display range. Every channel is mapped independently, so an overbright
// saturated colour rolls off towards white as it does in the reference.
fn reference_tonemap(x: f32) -> f32 {
    let value = max(x, 0.0);
    let numerator = value * (TONEMAP_CURVE_A * value + TONEMAP_CURVE_B);
    let denominator =
        value * (TONEMAP_CURVE_A * value + TONEMAP_CURVE_C) + TONEMAP_CURVE_D;
    return clamp(numerator / denominator * TONEMAP_CURVE_SCALE, 0.0, 1.0);
}

// ---------------------------------------------------------------------------
// Fog
// ---------------------------------------------------------------------------

// The reference fog factor is `clamp(exp2(scale * distance + start) - tail, 0,
// 1)`, with the colour mixed towards the fog colour by that factor. The tail
// keeps the far end at exactly zero when the coefficients below place it
// there; the normalisation makes the factor exactly one at FogStart.
const FOG_TAIL: f32 = 0.0625;

fn fog_visibility(distance: f32, scale: f32, start: f32) -> f32 {
    let raw = exp2(scale * max(distance, 0.0) + start) - FOG_TAIL;
    return clamp(raw / (1.0 - FOG_TAIL), 0.0, 1.0);
}

fn apply_fog(color: vec3<f32>, fog_color: vec3<f32>, visibility: f32) -> vec3<f32> {
    return mix(fog_color, color, visibility);
}

// ---------------------------------------------------------------------------
// Sun shadow moments
// ---------------------------------------------------------------------------

// The reference shadow pass stores exponential moments of the light-space
// depth (ShadowEvsm*) and reconstructs visibility with the Chebyshev bound.
// The backend accumulates the moments over its filter footprint and applies
// the same bound. `EVSM_POSITIVE_EXPONENT` stands in for the reference's
// `evsmPosExp` runtime global.
const EVSM_POSITIVE_EXPONENT: f32 = 8.0;

fn evsm_moment(depth: f32) -> f32 {
    return exp2(EVSM_POSITIVE_EXPONENT * clamp(depth, 0.0, 1.0));
}

// `mean` is the average moment and `squared_mean` the average of squared
// moments over the filter footprint. A receiver closer to the light than the
// average blocker is fully lit; beyond it the variance bound fades smoothly
// instead of stepping between discrete taps.
fn evsm_visibility(mean: f32, squared_mean: f32, depth: f32) -> f32 {
    let variance = max(squared_mean - mean * mean, 0.0);
    let delta = depth - mean;
    if delta <= 1.0e-6 {
        return 1.0;
    }
    return clamp(variance / (variance + delta * delta), 0.0, 1.0);
}

// ---------------------------------------------------------------------------
// Local-light shadow moments
// ---------------------------------------------------------------------------

// A local shadow map stores the positive EVSM moments of the light-space NDC
// depth, like the reference's `ShadowEvsmHBlurDFS_*` / `ShadowEvsmVBlurLFS_*`
// chain. The depth is remapped to [-1, 1] before the warp, and the exponent
// matches `LOCAL_EVSM_POSITIVE_EXPONENT` in rbx-render's local_shadow module.
// The moment and its square stay inside the Rg16Float range.
const LOCAL_EVSM_WARP: f32 = 7.0;

// The reference resets the Chebyshev bound with `(p - 0.2) * 1.25`, which
// removes most light bleeding through the blurred moments.
const LOCAL_SHADOW_REMAP_BIAS: f32 = 0.2;
const LOCAL_SHADOW_REMAP_SCALE: f32 = 1.25;
// Receiver-relative variance floor, `(warp * bias * moment)^2`.
const LOCAL_SHADOW_VARIANCE_BIAS: f32 = 0.006;

fn local_evsm_moment(depth: f32) -> f32 {
    return exp2(LOCAL_EVSM_WARP * (2.0 * clamp(depth, 0.0, 1.0) - 1.0));
}

// The face order shared with the CPU: +X, -X, +Y, -Y, +Z, -Z.
fn local_shadow_face(direction: vec3<f32>) -> u32 {
    let absolute = abs(direction);
    if absolute.x >= absolute.y && absolute.x >= absolute.z {
        return select(1u, 0u, direction.x >= 0.0);
    }
    if absolute.y >= absolute.z {
        return select(3u, 2u, direction.y >= 0.0);
    }
    return select(5u, 4u, direction.z >= 0.0);
}

fn local_evsm_visibility(mean: f32, squared_mean: f32, receiver: f32) -> f32 {
    if receiver <= mean {
        return 1.0;
    }
    let variance = max(squared_mean - mean * mean, 0.0);
    let floor = LOCAL_EVSM_WARP * LOCAL_SHADOW_VARIANCE_BIAS * receiver;
    let bounded = max(variance, floor * floor);
    let delta = receiver - mean;
    let probability = bounded / (bounded + delta * delta);
    return clamp(
        (probability - LOCAL_SHADOW_REMAP_BIAS) * LOCAL_SHADOW_REMAP_SCALE,
        0.0,
        1.0,
    );
}

// ---------------------------------------------------------------------------
// Surface lighting
// ---------------------------------------------------------------------------

// Schlick's Fresnel term for a reflectance at normal incidence.
fn fresnel_schlick(f0: vec3<f32>, cosine: f32) -> vec3<f32> {
    let factor = pow(clamp(1.0 - cosine, 0.0, 1.0), 5.0);
    return f0 + (vec3<f32>(1.0) - f0) * factor;
}

// The reference's specular response for one light (DefaultUnified*FS): a GGX
// distribution with the mobile visibility approximation, without the 1/pi
// that would otherwise scale the whole term. `n_dot_l` is the clamped
// geometric term; `roughness` is the perceptual roughness.
fn reference_specular(
    normal: vec3<f32>,
    view: vec3<f32>,
    light: vec3<f32>,
    f0: vec3<f32>,
    roughness: f32,
    n_dot_l: f32,
) -> vec3<f32> {
    if n_dot_l <= 0.0 {
        return vec3<f32>(0.0);
    }
    let half = normalize(view + light);
    let n_dot_h = max(dot(normal, half), 1.0e-4);
    let l_dot_h = clamp(dot(light, half), 0.0, 1.0);
    let n_dot_v = max(dot(normal, view), 1.0e-4);
    let alpha = roughness * roughness;
    let alpha_squared = alpha * alpha;
    let denominator = n_dot_h * n_dot_h * (alpha_squared - 1.0) + 1.0;
    let fresnel = fresnel_schlick(f0, l_dot_h);
    let visibility = (alpha_squared + alpha_squared * alpha_squared)
        / ((denominator * denominator * (l_dot_h * 3.0 + 0.5)) * (n_dot_v * 0.75 + 0.25));
    return fresnel * visibility * n_dot_l;
}

// The reference's environment BRDF: the Karis analytic fit of the split-sum
// specular response, used by every unified material shader for the probe.
fn environment_brdf(f0: vec3<f32>, roughness: f32, n_dot_v: f32) -> vec3<f32> {
    let coefficients = vec4<f32>(-1.0, -0.0275, -0.572, 0.022) * roughness
        + vec4<f32>(1.0, 0.0425, 1.04, -0.04);
    let response = min(
        coefficients.x * coefficients.x,
        exp2(-9.28 * max(n_dot_v, 1.0e-4)),
    ) * coefficients.x + coefficients.y;
    let scale_bias = vec2<f32>(-1.04, 1.04) * response + coefficients.zw;
    return (f0 * scale_bias.x + vec3<f32>(scale_bias.y))
        / vec3<f32>(scale_bias.x + scale_bias.y);
}

fn hash21(seed: vec2<f32>) -> f32 {
    return fract(sin(dot(seed, vec2<f32>(127.1, 311.7))) * 43758.5453);
}

// The canonical procedural sky from spec section 3.13: a zenith, horizon and
// ground blend plus a deterministic star field and sun/moon discs.
fn sky_gradient(direction: vec3<f32>) -> vec3<f32> {
    let zenith = vec3<f32>(0.15, 0.32, 0.75);
    let horizon = vec3<f32>(0.68, 0.78, 0.92);
    let ground = vec3<f32>(0.22, 0.22, 0.24);
    if direction.y >= 0.0 {
        return mix(horizon, zenith, smoothstep(0.0, 0.5, direction.y));
    }
    return mix(horizon, ground, smoothstep(0.0, 0.25, -direction.y));
}

// The diffuse sky irradiance used by EnvironmentDiffuseScale. The reference
// samples an ambient cube built from the skybox; the procedural fallback uses
// its own gradient in the surface normal direction, which has the same
// hemispheric shape.
fn sky_irradiance(direction: vec3<f32>) -> vec3<f32> {
    return sky_gradient(normalize(direction));
}

// A deterministic, uniformly distributed star sheet. The star count selects
// the density threshold over the sheet's 45000 cells; `fade` follows the sun
// elevation so stars appear after sunset.
fn star_sheet(direction: vec3<f32>, fade: f32, count: f32) -> f32 {
    let spherical = vec2<f32>(
        atan2(direction.z, direction.x),
        asin(clamp(direction.y, -1.0, 1.0)),
    );
    let uv = spherical * vec2<f32>(95.493, 47.746);
    let cell = floor(uv);
    let local = fract(uv) - vec2<f32>(0.5);
    let threshold = clamp(1.0 - count / 45000.0, 0.0, 1.0);
    let star = step(threshold, hash21(cell));
    let falloff = 1.0 - smoothstep(0.0, 0.22, length(local));
    return star * falloff * fade;
}

fn procedural_sky(
    direction: vec3<f32>,
    sun_direction: vec3<f32>,
    moon_direction: vec3<f32>,
    sun_color: vec3<f32>,
    sun_visibility: f32,
    moon_visibility: f32,
    sun_cos_radius: f32,
    moon_cos_radius: f32,
    star_count: f32,
    celestial_bodies: f32,
) -> vec3<f32> {
    let dir = normalize(direction);
    var color = sky_gradient(dir);
    if celestial_bodies > 0.5 {
        let star_fade = clamp(-sun_direction.y / 0.1, 0.0, 1.0);
        color += vec3<f32>(0.85, 0.88, 1.0) * star_sheet(dir, star_fade, star_count);
    }
    let sun_cos = dot(dir, sun_direction);
    let moon_cos = dot(dir, moon_direction);
    color += sun_color * (0.10 * pow(max(sun_cos, 0.0), 32.0)) * sun_visibility;
    if sun_cos > sun_cos_radius && celestial_bodies > 0.5 {
        let edge = smoothstep(sun_cos_radius, sun_cos_radius + 0.002, sun_cos);
        color = mix(color, sun_color * 4.0, edge * sun_visibility);
    }
    if moon_cos > moon_cos_radius && celestial_bodies > 0.5 {
        let edge = smoothstep(moon_cos_radius, moon_cos_radius + 0.002, moon_cos);
        color = mix(color, vec3<f32>(0.80, 0.82, 0.90) * 1.2, edge * moon_visibility);
    }
    return color;
}

// ---------------------------------------------------------------------------
// Material texture atlas
// ---------------------------------------------------------------------------

// These constants match rbx-render's material_texture module and
// docs/spec/render.md. The atlas stores one square tile per material in an
// 8x8 grid; the shader insets its sample by half a texel so linear filtering
// never bleeds across tiles.
const MATERIAL_ATLAS_TILE_SIZE: f32 = 128.0;

/// The two world axes sampled by the dominant normal axis. Material maps use
/// this single planar projection: it keeps the material path to one sample
/// per map (the reference's tiled path is similarly a planar projection with
/// detiling) and avoids visible stretching on axis-aligned faces.
fn planar_uv(world: vec3<f32>, normal: vec3<f32>, studs: f32) -> vec2<f32> {
    let scale = max(studs, 0.05);
    let absolute = abs(normal);
    if absolute.y >= absolute.x && absolute.y >= absolute.z {
        return world.xz / scale;
    }
    if absolute.x >= absolute.z {
        return world.zy / scale;
    }
    return world.xy / scale;
}

fn sample_atlas(
    atlas: texture_2d_array<f32>,
    atlas_sampler: sampler,
    layer: f32,
    uv: vec2<f32>,
) -> vec4<f32> {
    // Every material is its own array layer, so mips never blend into a
    // neighbouring material the way a packed 2D atlas does.
    let inset = 0.5 / MATERIAL_ATLAS_TILE_SIZE;
    let inner = fract(uv) * (1.0 - 2.0 * inset) + inset;
    // Use the gradient of the *unwrapped* tile coordinate (continuous across
    // the fract seam) so the sampler picks the mip.
    let ddx = dpdx(uv) * (1.0 - 2.0 * inset);
    let ddy = dpdy(uv) * (1.0 - 2.0 * inset);
    let index = u32(clamp(floor(layer + 0.5), 0.0, 63.0));
    return textureSampleGrad(atlas, atlas_sampler, inner, index, ddx, ddy);
}

fn sample_planar_atlas(
    atlas: texture_2d_array<f32>,
    atlas_sampler: sampler,
    layer: f32,
    world: vec3<f32>,
    normal: vec3<f32>,
    studs: f32,
) -> vec3<f32> {
    return sample_atlas(atlas, atlas_sampler, layer, planar_uv(world, normal, studs)).rgb;
}

fn sample_planar_plain(
    image: texture_2d<f32>,
    image_sampler: sampler,
    world: vec3<f32>,
    normal: vec3<f32>,
    studs: f32,
) -> vec3<f32> {
    let uv = fract(planar_uv(world, normal, studs));
    return textureSampleLevel(image, image_sampler, uv, 0.0).rgb;
}

fn planar_atlas_normal(
    atlas: texture_2d_array<f32>,
    atlas_sampler: sampler,
    layer: f32,
    world: vec3<f32>,
    normal: vec3<f32>,
    studs: f32,
) -> vec3<f32> {
    let sample = sample_atlas(atlas, atlas_sampler, layer, planar_uv(world, normal, studs)).rgb
        * 2.0 - 1.0;
    let absolute = abs(normal);
    if absolute.y >= absolute.x && absolute.y >= absolute.z {
        return normalize(vec3<f32>(sample.x, sample.z * sign(normal.y), sample.y));
    }
    if absolute.x >= absolute.z {
        return normalize(vec3<f32>(sample.z * sign(normal.x), sample.y, sample.x));
    }
    return normalize(vec3<f32>(sample.x, sample.y, sample.z * sign(normal.z)));
}

fn planar_plain_normal(
    image: texture_2d<f32>,
    image_sampler: sampler,
    world: vec3<f32>,
    normal: vec3<f32>,
    studs: f32,
) -> vec3<f32> {
    let uv = fract(planar_uv(world, normal, studs));
    let sample = textureSampleLevel(image, image_sampler, uv, 0.0).rgb * 2.0 - 1.0;
    let absolute = abs(normal);
    if absolute.y >= absolute.x && absolute.y >= absolute.z {
        return normalize(vec3<f32>(sample.x, sample.z * sign(normal.y), sample.y));
    }
    if absolute.x >= absolute.z {
        return normalize(vec3<f32>(sample.z * sign(normal.x), sample.y, sample.x));
    }
    return normalize(vec3<f32>(sample.x, sample.y, sample.z * sign(normal.z)));
}
