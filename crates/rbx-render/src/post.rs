//! CPU-side post-effect parameter math and the display transform.
//!
//! The canonical pass order is fixed by `docs/spec/rendering.md` §3.12.1:
//! depth of field, blur, bloom, sun rays, exposure plus tonemap (including
//! `ColorGradingEffect`), then `ColorCorrectionEffect`. This module owns the
//! numeric formulas; a GPU backend owns the image passes.

use rbx_math::{Color3, Vector2};

use crate::{color_scale, finite_or};

/// The concrete post-effect classes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PostEffectKind {
    /// `DepthOfFieldEffect`.
    DepthOfField,
    /// `BlurEffect`.
    Blur,
    /// `BloomEffect`.
    Bloom,
    /// `SunRaysEffect`.
    SunRays,
    /// `ColorGradingEffect`, applied at the tonemap step.
    ColorGrading,
    /// `ColorCorrectionEffect`, applied after the tonemap.
    ColorCorrection,
}

/// A typed description of one enabled post effect.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PostEffect {
    /// Depth of field.
    DepthOfField(DepthOfField),
    /// The single winning Gaussian blur.
    Blur(Blur),
    /// Bloom.
    Bloom(Bloom),
    /// Sun rays.
    SunRays(SunRays),
    /// Tonemapper preset selection.
    ColorGrading(ColorGrading),
    /// Colour correction.
    ColorCorrection(ColorCorrection),
}

impl PostEffect {
    /// The effect class.
    pub const fn kind(self) -> PostEffectKind {
        match self {
            Self::DepthOfField(_) => PostEffectKind::DepthOfField,
            Self::Blur(_) => PostEffectKind::Blur,
            Self::Bloom(_) => PostEffectKind::Bloom,
            Self::SunRays(_) => PostEffectKind::SunRays,
            Self::ColorGrading(_) => PostEffectKind::ColorGrading,
            Self::ColorCorrection(_) => PostEffectKind::ColorCorrection,
        }
    }

    /// The canonical pass rank, `1` through `6`.
    pub const fn pass_rank(self) -> u8 {
        match self {
            Self::DepthOfField(_) => 1,
            Self::Blur(_) => 2,
            Self::Bloom(_) => 3,
            Self::SunRays(_) => 4,
            Self::ColorGrading(_) => 5,
            Self::ColorCorrection(_) => 6,
        }
    }
}

/// `ColorCorrectionEffect` parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColorCorrection {
    /// Additive brightness shift in `[-1, 1]`.
    pub brightness: f32,
    /// Contrast adjustment in `[-1, 1]`.
    pub contrast: f32,
    /// Saturation adjustment, at least `-1`.
    pub saturation: f32,
    /// Multiplicative RGB tint.
    pub tint: Color3,
    /// Blend factor for an optional colour LUT.
    pub lut_intensity: f32,
}

/// A 3x3 colour matrix with per-channel offsets: the reference's post-curve
/// stage.
///
/// `ImageProcessFS` maps the curve's output with one matrix row per output
/// channel plus an offset. `ColorCorrectionEffect`'s public formula is
/// affine, so a chain of effects folds into one [`DisplayMatrix`] that the
/// display pass applies in the reference's position: after the tone curve and
/// before the sRGB encode. The matrix therefore operates on display-linear
/// values, while the public formula is documented on display-referred sRGB
/// bytes; [`ColorCorrection::apply`] remains the byte-domain mirror.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayMatrix {
    /// One row per output channel; `xyz` is the matrix row and `w` the offset.
    pub rows: [[f32; 4]; 3],
}

impl Default for DisplayMatrix {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl DisplayMatrix {
    /// The identity transform.
    pub const IDENTITY: Self = Self {
        rows: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ],
    };

    /// Applies the matrix to a display-linear value, before the final clamp.
    pub fn apply(self, color: Color3) -> Color3 {
        let channel =
            |row: [f32; 4]| row[0] * color.r + row[1] * color.g + row[2] * color.b + row[3];
        Color3::new(
            channel(self.rows[0]),
            channel(self.rows[1]),
            channel(self.rows[2]),
        )
    }

    /// The transform that applies `self` after `other`.
    pub fn after(self, other: Self) -> Self {
        let mut rows = [[0.0_f32; 4]; 3];
        for (row_index, row) in rows.iter_mut().enumerate() {
            let first = self.rows[row_index];
            for (column, value) in row.iter_mut().enumerate().take(3) {
                *value = first[0] * other.rows[0][column]
                    + first[1] * other.rows[1][column]
                    + first[2] * other.rows[2][column];
            }
            row[3] = first[0] * other.rows[0][3]
                + first[1] * other.rows[1][3]
                + first[2] * other.rows[2][3]
                + first[3];
        }
        Self { rows }
    }

    /// The matrix for one `ColorCorrectionEffect`'s public formula.
    ///
    /// The public formula is
    /// `c1 = Y + (c - Y)(1 + S)`, `c2 = (c1 - 0.5)(1 + C) + 0.5`,
    /// `c3 = c2 * TintColor`, `c4 = clamp(c3 + Brightness, 0, 1)`; the first
    /// three lines are affine and map onto one matrix row set. The clamp
    /// happens once after the composed matrix, as in the reference.
    pub fn from_correction(correction: ColorCorrection) -> Self {
        let saturation = finite_or(correction.saturation, 0.0).max(-1.0);
        let contrast = finite_or(correction.contrast, 0.0).clamp(-1.0, 1.0);
        let brightness = finite_or(correction.brightness, 0.0).clamp(-1.0, 1.0);
        let tint = [
            finite_or(correction.tint.r, 1.0),
            finite_or(correction.tint.g, 1.0),
            finite_or(correction.tint.b, 1.0),
        ];
        let luma = [0.2126_f32, 0.7152, 0.0722];
        let saturate = 1.0 + saturation;
        let contrast_scale = 1.0 + contrast;
        let mut rows = [[0.0_f32; 4]; 3];
        for (row_index, row) in rows.iter_mut().enumerate() {
            for (column, value) in row.iter_mut().enumerate().take(3) {
                let identity = if row_index == column { 1.0 } else { 0.0 };
                *value = contrast_scale
                    * tint[row_index]
                    * (saturate * identity - saturation * luma[column]);
            }
            row[3] = tint[row_index] * (-0.5 * contrast) + brightness;
        }
        Self { rows }
    }

    /// Folds a chain of corrections in order (the first is applied first).
    pub fn from_corrections(corrections: &[ColorCorrection]) -> Self {
        let mut matrix = Self::IDENTITY;
        for correction in corrections {
            matrix = Self::from_correction(*correction).after(matrix);
        }
        matrix
    }
}

impl Default for ColorCorrection {
    fn default() -> Self {
        Self {
            brightness: 0.0,
            contrast: 0.0,
            saturation: 0.0,
            tint: Color3::new(1.0, 1.0, 1.0),
            lut_intensity: 1.0,
        }
    }
}

fn luminance(color: Color3) -> f32 {
    0.2126 * color.r + 0.7152 * color.g + 0.0722 * color.b
}

impl ColorCorrection {
    /// Applies the spec's display-referred formula, without a LUT.
    pub fn apply(self, color: Color3) -> Color3 {
        let brightness = finite_or(self.brightness, 0.0).clamp(-1.0, 1.0);
        let contrast = finite_or(self.contrast, 0.0).clamp(-1.0, 1.0);
        let saturation = finite_or(self.saturation, 0.0).max(-1.0);
        let y = luminance(color);
        let saturate = |channel: f32| y + (channel - y) * (1.0 + saturation);
        let contrast_channel = |channel: f32| (channel - 0.5) * (1.0 + contrast) + 0.5;
        let c1 = Color3::new(saturate(color.r), saturate(color.g), saturate(color.b));
        let c2 = Color3::new(
            contrast_channel(c1.r),
            contrast_channel(c1.g),
            contrast_channel(c1.b),
        );
        let c3 = Color3::new(
            c2.r * finite_or(self.tint.r, 1.0),
            c2.g * finite_or(self.tint.g, 1.0),
            c2.b * finite_or(self.tint.b, 1.0),
        );
        Color3::new(
            (c3.r + brightness).clamp(0.0, 1.0),
            (c3.g + brightness).clamp(0.0, 1.0),
            (c3.b + brightness).clamp(0.0, 1.0),
        )
    }

    /// Applies the formula and then blends toward `lut`, matching
    /// `ColorLutIntensity`.
    pub fn apply_with_lut(self, color: Color3, lut: &ColorLut) -> Color3 {
        let corrected = self.apply(color);
        let intensity = finite_or(self.lut_intensity, 1.0).clamp(0.0, 1.0);
        corrected.lerp(lut.sample(corrected), intensity)
    }
}

/// The side length of the canonical colour LUT cube.
pub const LUT_SIZE: usize = 32;

/// Why [`ColorLut::new`] rejected its entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColorLutError {
    /// The supplied entry count.
    pub actual: usize,
}

impl std::fmt::Display for ColorLutError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "a colour LUT needs {} entries, got {}",
            LUT_SIZE * LUT_SIZE * LUT_SIZE,
            self.actual
        )
    }
}

impl std::error::Error for ColorLutError {}

/// A 32×32×32 RGB colour cube sampled with trilinear filtering.
///
/// Entries are red-major: index `((r * 32) + g) * 32 + b`. The asset
/// encoding is out of scope; a host fills this from a decoded LUT or ignores
/// an unreadable one.
#[derive(Debug, Clone, PartialEq)]
pub struct ColorLut {
    entries: Vec<Color3>,
}

impl ColorLut {
    /// Builds a LUT from exactly `32 * 32 * 32` entries.
    pub fn new(entries: Vec<Color3>) -> Result<Self, ColorLutError> {
        if entries.len() == LUT_SIZE * LUT_SIZE * LUT_SIZE {
            Ok(Self { entries })
        } else {
            Err(ColorLutError {
                actual: entries.len(),
            })
        }
    }

    /// Builds a LUT from a function of normalised `(r, g, b)` coordinates.
    pub fn from_fn(mut sample: impl FnMut(f32, f32, f32) -> Color3) -> Self {
        let denominator = (LUT_SIZE - 1) as f32;
        let mut entries = Vec::with_capacity(LUT_SIZE * LUT_SIZE * LUT_SIZE);
        for r in 0..LUT_SIZE {
            for g in 0..LUT_SIZE {
                for b in 0..LUT_SIZE {
                    entries.push(sample(
                        r as f32 / denominator,
                        g as f32 / denominator,
                        b as f32 / denominator,
                    ));
                }
            }
        }
        Self { entries }
    }

    fn entry(&self, r: usize, g: usize, b: usize) -> Color3 {
        self.entries[(r * LUT_SIZE + g) * LUT_SIZE + b]
    }

    /// Trilinearly samples the cube at display-referred RGB coordinates.
    ///
    /// Coordinates outside `[0, 1]` clamp to the cube edge.
    pub fn sample(&self, color: Color3) -> Color3 {
        let scale = (LUT_SIZE - 1) as f32;
        let x = color.r.clamp(0.0, 1.0) * scale;
        let y = color.g.clamp(0.0, 1.0) * scale;
        let z = color.b.clamp(0.0, 1.0) * scale;
        let x0 = x.floor() as usize;
        let y0 = y.floor() as usize;
        let z0 = z.floor() as usize;
        let x1 = (x0 + 1).min(LUT_SIZE - 1);
        let y1 = (y0 + 1).min(LUT_SIZE - 1);
        let z1 = (z0 + 1).min(LUT_SIZE - 1);
        let fx = x - x0 as f32;
        let fy = y - y0 as f32;
        let fz = z - z0 as f32;
        let c000 = self.entry(x0, y0, z0);
        let c100 = self.entry(x1, y0, z0);
        let c010 = self.entry(x0, y1, z0);
        let c110 = self.entry(x1, y1, z0);
        let c001 = self.entry(x0, y0, z1);
        let c101 = self.entry(x1, y0, z1);
        let c011 = self.entry(x0, y1, z1);
        let c111 = self.entry(x1, y1, z1);
        let lerp = |a: Color3, b: Color3, t: f32| a.lerp(b, t);
        let x00 = lerp(c000, c100, fx);
        let x10 = lerp(c010, c110, fx);
        let x01 = lerp(c001, c101, fx);
        let x11 = lerp(c011, c111, fx);
        let y0_color = lerp(x00, x10, fy);
        let y1_color = lerp(x01, x11, fy);
        y0_color.lerp(y1_color, fz)
    }
}

/// `BloomEffect` parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bloom {
    /// Luminance threshold in `[0, 1]`.
    pub threshold: f32,
    /// Additive strength of the blurred bright pass.
    pub intensity: f32,
    /// Bloom radius in pixels; `0` keeps the colour adjustment without blur.
    pub size: f32,
}

impl Default for Bloom {
    fn default() -> Self {
        Self {
            threshold: 0.95,
            intensity: 0.4,
            size: 24.0,
        }
    }
}

/// The decoded radiance of one stored bloom layer.
///
/// The reference stores bloom as `sqrt(clamp(x * 0.25, 0, 1))`, so one layer
/// can represent at most `4.0`.
pub const BLOOM_LAYER_MAX: f32 = 4.0;

impl Bloom {
    /// The bright-pass knee for one HDR pixel.
    ///
    /// `DownSampleGjoelFS` drives the knee with the maximum channel, not a
    /// luminance: `max(peak - Threshold, 0) / (peak + 0.001)`. The factor is
    /// zero at the threshold and approaches one above it; the `0.001` tail
    /// keeps a black pixel at zero intensity. The factor is *before*
    /// `Intensity`, which the shader folds into the same expression.
    pub fn bright_weight(self, color: Color3) -> f32 {
        let threshold = finite_or(self.threshold, 0.95);
        let peak = finite_or(color.r, 0.0)
            .max(finite_or(color.g, 0.0))
            .max(finite_or(color.b, 0.0))
            .max(0.0);
        (peak - threshold).max(0.0) / (peak + 0.001)
    }

    /// The bright-pass contribution before the Gaussian blur, capped at the
    /// decoded range of one stored bloom layer.
    pub fn bright_pass(self, color: Color3) -> Color3 {
        let scaled = color_scale(color, self.bright_weight(color));
        Color3::new(
            scaled.r.clamp(0.0, BLOOM_LAYER_MAX),
            scaled.g.clamp(0.0, BLOOM_LAYER_MAX),
            scaled.b.clamp(0.0, BLOOM_LAYER_MAX),
        )
    }

    /// The additive bloom term for an already blurred bright pass, capped at
    /// the decoded range of one stored bloom layer.
    pub fn contribution(self, bright_blurred: Color3) -> Color3 {
        let scaled = color_scale(bright_blurred, finite_or(self.intensity, 0.4));
        Color3::new(
            scaled.r.clamp(0.0, BLOOM_LAYER_MAX),
            scaled.g.clamp(0.0, BLOOM_LAYER_MAX),
            scaled.b.clamp(0.0, BLOOM_LAYER_MAX),
        )
    }

    /// The Gaussian sigma used when `size` is above zero.
    pub fn sigma(self) -> f32 {
        finite_or(self.size, 0.0).max(0.0) / 3.0
    }
}

/// `BlurEffect` parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Blur {
    /// Gaussian blur radius in pixels.
    pub size: f32,
}

impl Default for Blur {
    fn default() -> Self {
        Self { size: 24.0 }
    }
}

impl Blur {
    /// The Gaussian sigma, `Size / 3`.
    pub fn sigma(self) -> f32 {
        finite_or(self.size, 0.0).max(0.0) / 3.0
    }

    /// Whether the effect does any work.
    pub fn is_active(self) -> bool {
        finite_or(self.size, 0.0) > 0.0
    }
}

/// A symmetric separable Gaussian kernel.
///
/// `weights[0]` is the centre tap and `weights[i]` is the weight at each of
/// the two taps at offset `i`. The symmetric kernel
/// `weights[0] + 2 * sum(weights[1..])` sums to one.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GaussianKernel {
    /// The kernel radius in pixels.
    pub radius: usize,
    /// Centre-out weights, normalised so the full two-sided kernel sums to 1.
    pub weights: Vec<f32>,
}

impl GaussianKernel {
    /// Whether the kernel has any taps.
    pub fn is_empty(&self) -> bool {
        self.weights.is_empty()
    }
}

/// The canonical blur kernel for a `Size` in pixels.
///
/// `sigma = Size / 3`, `radius = ceil(Size)` and
/// `weights[i] = exp(-i² / (2 sigma²))`, normalised. A non-positive or
/// non-finite size yields an empty kernel.
pub fn gaussian_kernel(size: f32) -> GaussianKernel {
    let size = finite_or(size, 0.0);
    if size <= 0.0 {
        return GaussianKernel::default();
    }
    let sigma = f64::from(size) / 3.0;
    let radius = size.ceil() as usize;
    let mut weights = Vec::with_capacity(radius + 1);
    let mut total = 0.0_f64;
    for i in 0..=radius {
        let weight = (-(i as f64 * i as f64) / (2.0 * sigma * sigma)).exp();
        // The centre tap occurs once; every other tap occurs at both +i and
        // -i, so it contributes twice to the symmetric kernel.
        total += if i == 0 { weight } else { 2.0 * weight };
        weights.push(weight as f32);
    }
    if total > 0.0 {
        for weight in &mut weights {
            *weight = (*weight as f64 / total) as f32;
        }
    }
    GaussianKernel { radius, weights }
}

/// Chooses the single blur to apply: the greatest `Size` wins, ties use the
/// first effect in input (depth-first) order.
pub fn select_blur(effects: &[Blur]) -> Option<Blur> {
    let mut best: Option<Blur> = None;
    for effect in effects {
        if !effect.is_active() {
            continue;
        }
        if best.is_none_or(|current| effect.size > current.size) {
            best = Some(*effect);
        }
    }
    best
}

/// Combines a depth-of-field sigma and a blur sigma in quadrature.
pub fn combine_blur_sigmas(depth_of_field: f32, blur: f32) -> f32 {
    (depth_of_field * depth_of_field + blur * blur).sqrt()
}

/// `SunRaysEffect` parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SunRays {
    /// Opacity of the rays in `[0, 1]`.
    pub intensity: f32,
    /// Angular width in `[0, 1]`.
    pub spread: f32,
}

impl Default for SunRays {
    fn default() -> Self {
        Self {
            intensity: 0.25,
            spread: 1.0,
        }
    }
}

impl SunRays {
    /// `Spread` clamped into `[0, 1]`.
    pub fn spread_clamped(self) -> f32 {
        finite_or(self.spread, 1.0).clamp(0.0, 1.0)
    }

    /// The radial sampling radius in pixels.
    pub fn radius(self, viewport: Vector2) -> f32 {
        self.spread_clamped() * viewport.x.min(viewport.y).max(0.0) * 0.5
    }
}

/// `DepthOfFieldEffect` parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DepthOfField {
    /// Distance from the camera, in studs, that is in focus.
    pub focus_distance: f32,
    /// Half-width of the in-focus band, in studs.
    pub in_focus_radius: f32,
    /// Blur strength for nearer objects.
    pub near_intensity: f32,
    /// Blur strength for farther objects.
    pub far_intensity: f32,
}

impl Default for DepthOfField {
    fn default() -> Self {
        Self {
            focus_distance: 0.05,
            in_focus_radius: 10.0,
            near_intensity: 0.75,
            far_intensity: 0.75,
        }
    }
}

impl DepthOfField {
    /// The per-pixel blur strength `s` at a camera distance in studs.
    pub fn strength(self, distance: f32) -> f32 {
        let distance = finite_or(distance, f32::INFINITY).max(0.0);
        let focus = finite_or(self.focus_distance, 0.05);
        let radius = finite_or(self.in_focus_radius, 10.0).max(0.0);
        let near = finite_or(self.near_intensity, 0.75);
        let far = finite_or(self.far_intensity, 0.75);
        let near_start = focus - radius;
        let far_start = focus + radius;
        if distance < near_start {
            let near_band = near_start.max(0.001);
            let ramp = ((near_start - distance) / near_band).clamp(0.0, 1.0);
            near * ramp
        } else if distance > far_start {
            let falloff = 1.0 - (-(distance - far_start) / focus.max(1.0)).exp();
            far * falloff
        } else {
            0.0
        }
    }

    /// The Gaussian sigma in pixels at a camera distance.
    pub fn blur_sigma(self, distance: f32) -> f32 {
        24.0 * self.strength(distance)
    }
}

/// The per-pixel maximum depth-of-field strength over several effects.
pub fn depth_of_field_strength(effects: &[DepthOfField], distance: f32) -> f32 {
    effects
        .iter()
        .map(|effect| effect.strength(distance))
        .fold(0.0, f32::max)
}

/// `ColorGradingEffect` parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ColorGrading {
    /// The tonemapper preset.
    pub tonemapper_preset: TonemapperPreset,
}

/// Which tonemap curve the scene uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TonemapperPreset {
    /// The per-channel reference display curve in the spec.
    #[default]
    Default,
    /// The flatter Reinhard-like retro curve with slight desaturation.
    Retro,
}

/// `2^ExposureCompensation`, clamped to `[-5, 5]`.
pub fn exposure_scale(compensation: f32) -> f32 {
    2.0_f32.powf(finite_or(compensation, 0.0).clamp(-5.0, 5.0))
}

/// The reference display curve's coefficients (see `reference_tonemap` in
/// `common.wgsl` and `docs/spec/render.md`).
pub(crate) const TONEMAP_CURVE_A: f32 = 2.51;
/// Numerator constant of the reference curve.
pub(crate) const TONEMAP_CURVE_B: f32 = 0.03;
/// Denominator slope of the reference curve.
pub(crate) const TONEMAP_CURVE_C: f32 = 0.59;
/// Denominator constant of the reference curve.
pub(crate) const TONEMAP_CURVE_D: f32 = 0.14;

/// One exposed linear channel through the reference curve, before sRGB
/// encoding.
pub(crate) fn reference_tonemap(x: f32) -> f32 {
    let value = x.max(0.0);
    let numerator = value * (TONEMAP_CURVE_A * value + TONEMAP_CURVE_B);
    let denominator = value * (TONEMAP_CURVE_A * value + TONEMAP_CURVE_C) + TONEMAP_CURVE_D;
    (numerator / denominator).clamp(0.0, 1.0)
}

/// The sRGB transfer function for a linear display value.
pub fn srgb_encode(x: f32) -> f32 {
    if x <= 0.003_130_8 {
        12.92 * x
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    }
}

/// sRGB-encodes all three channels.
pub fn srgb_encode_color(color: Color3) -> Color3 {
    Color3::new(
        srgb_encode(color.r),
        srgb_encode(color.g),
        srgb_encode(color.b),
    )
}

/// One channel of the spec's exposure and tonemap curve, then sRGB encoding.
///
/// The result is display-referred `[0, 1]`. [`tonemap`] applies this curve to
/// every channel independently, matching the reference display pass; a bright
/// saturated colour therefore rolls off towards white as it does in the
/// original client. The `Retro` preset uses `x / (1 + x)` and leaves the
/// `0.15` desaturation to [`tonemap`].
pub fn tonemap_channel(radiance: f32, exposure_compensation: f32, preset: TonemapperPreset) -> f32 {
    let exposed = finite_or(radiance, 0.0).max(0.0) * exposure_scale(exposure_compensation);
    let toned = match preset {
        TonemapperPreset::Default => reference_tonemap(exposed),
        TonemapperPreset::Retro => exposed / (1.0 + exposed),
    };
    srgb_encode(toned.clamp(0.0, 1.0))
}

/// Applies exposure, the tonemap preset and sRGB encoding.
///
/// Every channel passes through the curve independently, as in the reference
/// display pass (`ImageProcessFS`). `Retro` uses the same per-channel mapping
/// and then mixes 15% luminance for its documented slight desaturation. The
/// colour matrix is the identity, so this mirrors a frame with no active
/// `ColorCorrectionEffect`; [`tonemap_with_matrix`] is the whole operator.
pub fn tonemap(color: Color3, exposure_compensation: f32, preset: TonemapperPreset) -> Color3 {
    tonemap_with_matrix(
        color,
        exposure_compensation,
        preset,
        DisplayMatrix::IDENTITY,
    )
}

/// Applies exposure, the tonemap preset, the post-curve colour matrix and
/// sRGB encoding.
///
/// This is the whole display pass in `ImageProcessFS`'s order: curve, then
/// matrix plus offsets (the `ColorCorrectionEffect` chain), then the display
/// encode. The matrix sees the curve's output, which is display-linear, and
/// the result is clamped once afterwards, exactly as the reference's dithered
/// display variant clamps after its matrix.
pub fn tonemap_with_matrix(
    color: Color3,
    exposure_compensation: f32,
    preset: TonemapperPreset,
    matrix: DisplayMatrix,
) -> Color3 {
    let display = tonemap_display_linear(color, exposure_compensation, preset);
    let corrected = matrix.apply(display);
    Color3::new(
        srgb_encode(corrected.r.clamp(0.0, 1.0)),
        srgb_encode(corrected.g.clamp(0.0, 1.0)),
        srgb_encode(corrected.b.clamp(0.0, 1.0)),
    )
}

/// The curve's output for one colour, display-linear and bounded to `[0, 1]`.
fn tonemap_display_linear(
    color: Color3,
    exposure_compensation: f32,
    preset: TonemapperPreset,
) -> Color3 {
    let scale = exposure_scale(exposure_compensation);
    let exposed = [
        finite_or(color.r, 0.0).max(0.0) * scale,
        finite_or(color.g, 0.0).max(0.0) * scale,
        finite_or(color.b, 0.0).max(0.0) * scale,
    ];
    let mut toned = match preset {
        TonemapperPreset::Default => exposed.map(reference_tonemap),
        TonemapperPreset::Retro => exposed.map(|channel| channel / (1.0 + channel)),
    };
    if preset == TonemapperPreset::Retro {
        let grey = 0.2126 * toned[0] + 0.7152 * toned[1] + 0.0722 * toned[2];
        toned = toned.map(|channel| grey + (channel - grey) * (1.0 - 0.15));
    }
    Color3::new(
        toned[0].clamp(0.0, 1.0),
        toned[1].clamp(0.0, 1.0),
        toned[2].clamp(0.0, 1.0),
    )
}

#[cfg(test)]
mod tests {
    use super::{Bloom, ColorCorrection, DepthOfField, TonemapperPreset, tonemap, tonemap_channel};
    use rbx_math::Color3;

    fn srgb_decode(value: f32) -> f32 {
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    }

    #[test]
    fn tonemap_matches_the_reference_curve_per_channel() {
        let color = Color3::new(1.0, 0.2, 0.1);
        for exposure in [-3.0_f32, -1.0, 0.0, 1.0, 3.0] {
            let scale = super::exposure_scale(exposure);
            let toned = tonemap(color, exposure, TonemapperPreset::Default);
            let linear = [
                srgb_decode(toned.r),
                srgb_decode(toned.g),
                srgb_decode(toned.b),
            ];
            for (index, channel) in [color.r, color.g, color.b].iter().enumerate() {
                let expected = super::reference_tonemap(channel * scale);
                assert!(
                    (linear[index] - expected).abs() < 1.0e-5,
                    "exposure {exposure} channel {index} is {} not {expected}",
                    linear[index]
                );
            }
            // Independent per-channel curves desaturate an overbright colour:
            // the darker channels approach the brightest one as exposure rises.
            if exposure >= 1.0 {
                assert!(
                    linear[1] / linear[0] > color.g / color.r,
                    "exposure {exposure} should roll the green channel towards the red one: {linear:?}"
                );
            }
        }
    }

    #[test]
    fn default_effects_match_the_spec() {
        let bloom = Bloom::default();
        assert_eq!(
            (bloom.threshold, bloom.intensity, bloom.size),
            (0.95, 0.4, 24.0)
        );
        let dof = DepthOfField::default();
        assert_eq!((dof.focus_distance, dof.in_focus_radius), (0.05, 10.0));
        assert_eq!(ColorCorrection::default().lut_intensity, 1.0);
    }

    #[test]
    fn tonemap_is_monotonic_and_display_bounded() {
        let dark = tonemap_channel(0.0, 0.0, TonemapperPreset::Default);
        let mid = tonemap_channel(0.5, 0.0, TonemapperPreset::Default);
        let bright = tonemap_channel(10.0, 0.0, TonemapperPreset::Default);
        assert_eq!(dark, 0.0);
        assert!(mid > dark && bright > mid);
        assert!(bright <= 1.0);
        assert!(
            (tonemap_channel(0.5, 1.0, TonemapperPreset::Default)
                - tonemap_channel(1.0, 0.0, TonemapperPreset::Default))
            .abs()
                < 1e-6
        );
    }

    #[test]
    fn color_lut_sample_is_identity_at_cube_corners() {
        let lut = super::ColorLut::from_fn(Color3::new);
        let white = lut.sample(Color3::new(1.0, 1.0, 1.0));
        assert!((white.r - 1.0).abs() < 1e-6 && (white.g - 1.0).abs() < 1e-6);
    }

    #[test]
    fn display_matrix_reproduces_the_public_correction_formula() {
        let corrections = [
            ColorCorrection::default(),
            ColorCorrection {
                saturation: 2.0,
                ..ColorCorrection::default()
            },
            ColorCorrection {
                contrast: 0.8,
                brightness: 0.1,
                ..ColorCorrection::default()
            },
            ColorCorrection {
                saturation: -1.0,
                contrast: -0.5,
                brightness: -0.25,
                tint: Color3::new(1.2, 0.8, 0.6),
                ..ColorCorrection::default()
            },
        ];
        let colors = [
            Color3::new(0.0, 0.0, 0.0),
            Color3::new(0.25, 0.5, 0.75),
            Color3::new(1.0, 0.0, 0.2),
            Color3::new(0.1, 0.9, 0.4),
        ];
        for correction in corrections {
            let matrix = super::DisplayMatrix::from_correction(correction);
            for color in colors {
                let through_matrix = matrix.apply(color);
                let through_formula = correction.apply(color);
                for (a, b) in [
                    (through_matrix.r, through_formula.r),
                    (through_matrix.g, through_formula.g),
                    (through_matrix.b, through_formula.b),
                ] {
                    assert!(
                        (a.clamp(0.0, 1.0) - b).abs() < 1e-5,
                        "{correction:?} on {color:?}: matrix {a} vs formula {b}"
                    );
                }
            }
        }
    }

    #[test]
    fn display_matrix_composes_in_chain_order() {
        let first = ColorCorrection {
            saturation: 1.5,
            ..ColorCorrection::default()
        };
        let second = ColorCorrection {
            contrast: 0.6,
            tint: Color3::new(0.9, 1.1, 1.0),
            ..ColorCorrection::default()
        };
        let composed = super::DisplayMatrix::from_corrections(&[first, second]);
        let sequential = super::DisplayMatrix::from_correction(second)
            .apply(super::DisplayMatrix::from_correction(first).apply(Color3::new(0.2, 0.6, 0.9)));
        let through = composed.apply(Color3::new(0.2, 0.6, 0.9));
        assert!((through.r - sequential.r).abs() < 1e-6);
        assert!((through.g - sequential.g).abs() < 1e-6);
        assert!((through.b - sequential.b).abs() < 1e-6);
    }

    #[test]
    fn bloom_bright_knee_matches_the_reference_curve() {
        let bloom = Bloom::default();
        assert_eq!(bloom.bright_weight(Color3::new(0.0, 0.0, 0.0)), 0.0);
        assert_eq!(bloom.bright_weight(Color3::new(0.95, 0.0, 0.0)), 0.0);
        // The maximum channel drives the knee, not the luminance.
        let red = bloom.bright_weight(Color3::new(2.0, 0.0, 0.0));
        assert!((red - (2.0 - 0.95) / 2.001).abs() < 1e-6);
        let green = Color3::new(0.0, 2.0, 0.0);
        assert_eq!(bloom.bright_weight(green), red);
        // Threshold zero still gives zero weight at zero radiance.
        let open = Bloom {
            threshold: 0.0,
            ..bloom
        };
        assert_eq!(open.bright_weight(Color3::new(0.0, 0.0, 0.0)), 0.0);
        // A bright pixel approaches one.
        assert!(bloom.bright_weight(Color3::new(100.0, 100.0, 100.0)) > 0.99);
    }

    #[test]
    fn tonemap_applies_the_matrix_after_the_curve() {
        let color = Color3::new(1.0, 0.2, 0.1);
        let matrix = super::DisplayMatrix::from_correction(ColorCorrection {
            saturation: 2.0,
            contrast: 0.5,
            ..ColorCorrection::default()
        });
        let through = super::tonemap_with_matrix(color, 0.0, TonemapperPreset::Default, matrix);
        let curve = super::tonemap(color, 0.0, TonemapperPreset::Default);
        let curve_linear = Color3::new(
            srgb_decode(curve.r),
            srgb_decode(curve.g),
            srgb_decode(curve.b),
        );
        let expected = matrix.apply(curve_linear);
        assert!((srgb_decode(through.r) - expected.r.clamp(0.0, 1.0)).abs() < 1e-5);
        assert!((srgb_decode(through.g) - expected.g.clamp(0.0, 1.0)).abs() < 1e-5);
        assert!((srgb_decode(through.b) - expected.b.clamp(0.0, 1.0)).abs() < 1e-5);
        // The identity matrix is the neutral display pass.
        let neutral = super::tonemap_with_matrix(
            color,
            0.0,
            TonemapperPreset::Default,
            super::DisplayMatrix::IDENTITY,
        );
        assert_eq!(neutral, curve);
    }
}
