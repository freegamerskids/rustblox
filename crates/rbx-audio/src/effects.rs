//! Documented effect gains and the legacy effect chain.
//!
//! The public reference fixes the steady-state equations of the compressor,
//! limiter, gate and equalizer only. The remaining effects keep their
//! documented parameters, ranges and bypass semantics; their transfer
//! functions are implementation-defined and pass the signal through unchanged
//! in this mixer.

use rbx_math::NumberRange;

use crate::error::{AudioError, AudioResult, clamp_checked};
use crate::math::db_to_amplitude;

/// Fixed low/mid crossover of the legacy equalizer, in hertz.
pub const LEGACY_EQ_LOW_MID_HZ: f32 = 400.0;
/// Fixed mid/high crossover of the legacy equalizer, in hertz.
pub const LEGACY_EQ_MID_HIGH_HZ: f32 = 4000.0;

/// A compressor's steady-state parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CompressorParams {
    /// Level in dB above which gain reduction starts.
    pub threshold_db: f32,
    /// Input-to-output dB ratio above the threshold, at least 1.
    pub ratio: f32,
    /// Seconds over which reduction engages.
    pub attack_s: f32,
    /// Seconds over which reduction disengages.
    pub release_s: f32,
    /// Output gain in dB applied at every level.
    pub makeup_db: f32,
}

impl Default for CompressorParams {
    fn default() -> Self {
        Self {
            threshold_db: -40.0,
            ratio: 40.0,
            attack_s: 0.1,
            release_s: 0.1,
            makeup_db: 0.0,
        }
    }
}

impl CompressorParams {
    /// Builds parameters after clamping each field to its documented range.
    ///
    /// NaN is rejected.
    pub fn new(
        threshold_db: f32,
        ratio: f32,
        attack_s: f32,
        release_s: f32,
        makeup_db: f32,
    ) -> AudioResult<Self> {
        Ok(Self {
            threshold_db: clamp_checked(threshold_db, -60.0, 0.0)?,
            ratio: clamp_checked(ratio, 1.0, 50.0)?,
            attack_s: clamp_checked(attack_s, 0.000_1, 0.5)?,
            release_s: clamp_checked(release_s, 0.01, 5.0)?,
            makeup_db: clamp_checked(makeup_db, -30.0, 30.0)?,
        })
    }

    /// The gain in dB this compressor applies to an input level in dB.
    ///
    /// `M` below the threshold, and `(T + (x - T) / R) - x + M` above it.
    #[must_use]
    pub fn gain_db(&self, input_db: f32) -> f32 {
        if input_db.is_nan() {
            return 0.0;
        }
        if input_db <= self.threshold_db {
            self.makeup_db
        } else {
            let ratio = self.ratio.max(1.0);
            (self.threshold_db + (input_db - self.threshold_db) / ratio) - input_db + self.makeup_db
        }
    }

    /// The linear amplitude gain this compressor applies to an input level in
    /// dB.
    #[must_use]
    pub fn gain(&self, input_db: f32) -> f32 {
        db_to_amplitude(self.gain_db(input_db))
    }
}

/// A limiter's parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LimiterParams {
    /// The maximum output level in dB.
    pub max_level_db: f32,
    /// Seconds over which the limiter recovers after the input falls below
    /// the limit.
    pub release_s: f32,
}

impl Default for LimiterParams {
    fn default() -> Self {
        Self {
            max_level_db: 0.0,
            release_s: 0.01,
        }
    }
}

impl LimiterParams {
    /// Builds parameters after clamping each field to its documented range.
    pub fn new(max_level_db: f32, release_s: f32) -> AudioResult<Self> {
        Ok(Self {
            max_level_db: clamp_checked(max_level_db, -12.0, 0.0)?,
            release_s: clamp_checked(release_s, 0.001, 1.0)?,
        })
    }

    /// The gain in dB this limiter applies to an input level in dB:
    /// `min(0, max_level - x)`.
    #[must_use]
    pub fn gain_db(&self, input_db: f32) -> f32 {
        if input_db.is_nan() {
            return 0.0;
        }
        (self.max_level_db - input_db).min(0.0)
    }

    /// The linear amplitude gain this limiter applies to an input level.
    #[must_use]
    pub fn gain(&self, input_db: f32) -> f32 {
        db_to_amplitude(self.gain_db(input_db))
    }
}

/// A gate's parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GateParams {
    /// Low and high thresholds in dB, providing hysteresis.
    pub threshold_db: NumberRange,
    /// Seconds to open once the input exceeds the high threshold.
    pub attack_s: f32,
    /// Seconds to close once the input falls below the low threshold.
    pub release_s: f32,
}

impl Default for GateParams {
    fn default() -> Self {
        Self {
            threshold_db: NumberRange::try_new(-36.0, -24.0)
                .unwrap_or_else(|_| NumberRange::default()),
            attack_s: 0.01,
            release_s: 0.1,
        }
    }
}

impl GateParams {
    /// Builds parameters after clamping the attack and release times.
    ///
    /// The threshold range must be ordered and its endpoints must lie in
    /// `-80..=30`; otherwise the write is rejected.
    pub fn new(threshold_db: NumberRange, attack_s: f32, release_s: f32) -> AudioResult<Self> {
        for endpoint in [threshold_db.min(), threshold_db.max()] {
            if endpoint.is_nan() || !(-80.0..=30.0).contains(&endpoint) {
                return Err(AudioError::ParameterOutOfRange);
            }
        }
        Ok(Self {
            threshold_db,
            attack_s: clamp_checked(attack_s, 0.001, 5.0)?,
            release_s: clamp_checked(release_s, 0.001, 5.0)?,
        })
    }
}

/// A stateful gate with hysteresis and linear attack/release ramps.
#[derive(Debug, Clone)]
pub struct Gate {
    params: GateParams,
    open: bool,
    gain: f32,
}

impl Gate {
    /// Builds a gate in the closed state with gain 0.
    #[must_use]
    pub fn new(params: GateParams) -> Self {
        Self {
            params,
            open: false,
            gain: 0.0,
        }
    }

    /// The current parameters.
    #[must_use]
    pub const fn params(&self) -> GateParams {
        self.params
    }

    /// Whether the gate is holding open.
    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.open
    }

    /// The current gain in `0..=1`.
    #[must_use]
    pub const fn gain(&self) -> f32 {
        self.gain
    }

    /// Feeds one input level in dB and advances the gate by `dt` seconds.
    ///
    /// The gain ramps linearly towards 1 while open and towards 0 while
    /// closed. Levels between the two thresholds keep the current state.
    pub fn process(&mut self, input_db: f32, dt: f32) -> f32 {
        if !input_db.is_nan() {
            if input_db > self.params.threshold_db.max() {
                self.open = true;
            } else if input_db < self.params.threshold_db.min() {
                self.open = false;
            }
        }
        let target = if self.open { 1.0 } else { 0.0 };
        if dt.is_finite() && dt > 0.0 {
            let time = if self.open {
                self.params.attack_s
            } else {
                self.params.release_s
            };
            let rate = if time > 0.0 {
                1.0 / time
            } else {
                f32::INFINITY
            };
            let step = rate * dt;
            if target > self.gain {
                self.gain = (self.gain + step).min(1.0);
            } else if target < self.gain {
                self.gain = (self.gain - step).max(0.0);
            }
        }
        self.gain
    }
}

/// One equalizer band.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EqualizerBand {
    /// Frequencies below the low/mid crossover.
    Low,
    /// Frequencies between the two crossovers.
    Mid,
    /// Frequencies above the mid/high crossover.
    High,
}

/// A three-band equalizer's parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EqualizerParams {
    /// Low-band gain in dB.
    pub low_gain_db: f32,
    /// Mid-band gain in dB.
    pub mid_gain_db: f32,
    /// High-band gain in dB.
    pub high_gain_db: f32,
    /// The low/mid and mid/high crossover frequencies.
    pub mid_range: NumberRange,
}

impl Default for EqualizerParams {
    fn default() -> Self {
        Self {
            low_gain_db: 0.0,
            mid_gain_db: 0.0,
            high_gain_db: 0.0,
            mid_range: NumberRange::try_new(LEGACY_EQ_LOW_MID_HZ, LEGACY_EQ_MID_HIGH_HZ)
                .unwrap_or_else(|_| NumberRange::default()),
        }
    }
}

impl EqualizerParams {
    /// Builds the legacy equalizer's fixed 400 Hz / 4000 Hz crossover.
    #[must_use]
    pub fn legacy(low_gain_db: f32, mid_gain_db: f32, high_gain_db: f32) -> Self {
        Self {
            low_gain_db,
            mid_gain_db,
            high_gain_db,
            mid_range: NumberRange::try_new(LEGACY_EQ_LOW_MID_HZ, LEGACY_EQ_MID_HIGH_HZ)
                .unwrap_or_else(|_| NumberRange::default()),
        }
    }

    /// Builds advanced parameters after clamping gains to `-80..=10` dB and
    /// rejecting a reversed or non-positive crossover range.
    pub fn new(
        low_gain_db: f32,
        mid_gain_db: f32,
        high_gain_db: f32,
        mid_range: NumberRange,
    ) -> AudioResult<Self> {
        if !mid_range.min().is_finite()
            || !mid_range.max().is_finite()
            || mid_range.min() <= 0.0
            || mid_range.max() < mid_range.min()
        {
            return Err(AudioError::ParameterOutOfRange);
        }
        Ok(Self {
            low_gain_db: clamp_checked(low_gain_db, -80.0, 10.0)?,
            mid_gain_db: clamp_checked(mid_gain_db, -80.0, 10.0)?,
            high_gain_db: clamp_checked(high_gain_db, -80.0, 10.0)?,
            mid_range,
        })
    }

    /// The gain in dB of one band.
    #[must_use]
    pub const fn band_gain_db(&self, band: EqualizerBand) -> f32 {
        match band {
            EqualizerBand::Low => self.low_gain_db,
            EqualizerBand::Mid => self.mid_gain_db,
            EqualizerBand::High => self.high_gain_db,
        }
    }

    /// The linear amplitude gain of one band.
    #[must_use]
    pub fn band_gain(&self, band: EqualizerBand) -> f32 {
        db_to_amplitude(self.band_gain_db(band))
    }
}

/// A stateful per-channel three-band equalizer.
///
/// The exact band edges and filter slopes are not public, so the split uses
/// one-pole low-pass sections at the two crossovers: the low band is the
/// signal below the lower crossover, the high band the residue above the upper
/// crossover, and the mid band the rest. Each band is scaled by its linear
/// gain.
#[derive(Debug, Clone)]
pub struct EqualizerProcessor {
    params: EqualizerParams,
    low: Vec<f32>,
    high: Vec<f32>,
    low_alpha: f32,
    high_alpha: f32,
}

impl EqualizerProcessor {
    /// Builds a processor for `channels` interleaved channels at `sample_rate`
    /// hertz.
    pub fn new(params: EqualizerParams, sample_rate: f32, channels: usize) -> Self {
        let low_cutoff = params.mid_range.min().max(1.0);
        let high_cutoff = params.mid_range.max().max(low_cutoff + 1.0);
        let sample_rate = sample_rate.max(high_cutoff * 2.0 + 1.0);
        Self {
            params,
            low: vec![0.0; channels.max(1)],
            high: vec![0.0; channels.max(1)],
            low_alpha: one_pole_alpha(low_cutoff, sample_rate),
            high_alpha: one_pole_alpha(high_cutoff, sample_rate),
        }
    }

    /// The current parameters.
    #[must_use]
    pub const fn params(&self) -> EqualizerParams {
        self.params
    }

    /// Replaces the parameters. Existing filter state is kept.
    pub fn set_params(&mut self, params: EqualizerParams) {
        self.params = params;
    }

    /// Processes one interleaved sample for `channel`, in place.
    pub fn process_sample(&mut self, channel: usize, sample: f32) -> f32 {
        let index = channel % self.low.len();
        let low = self.low[index] + self.low_alpha * (sample - self.low[index]);
        self.low[index] = low;
        let high = self.high[index] + self.high_alpha * (sample - self.high[index]);
        self.high[index] = high;
        let high_band = sample - high;
        let mid_band = sample - low - high_band;
        low * self.params.band_gain(EqualizerBand::Low)
            + mid_band * self.params.band_gain(EqualizerBand::Mid)
            + high_band * self.params.band_gain(EqualizerBand::High)
    }
}

/// The one-pole coefficient for `cutoff` hertz at `sample_rate` hertz.
fn one_pole_alpha(cutoff: f32, sample_rate: f32) -> f32 {
    let alpha = 1.0 - (-2.0 * std::f32::consts::PI * cutoff / sample_rate).exp();
    alpha.clamp(0.0, 1.0)
}

/// The shape of an `AudioFilter`'s frequency response.
///
/// The names follow `Enum.AudioFilterType`. `Lowpass6` is a one-pole
/// (6 dB/octave) section; the 12, 24 and 48 dB variants are one, two and four
/// cascaded biquad sections sharing the same Q, so the cascade's response is
/// the single section's magnitude raised to that power. `docs/spec/audio.md`
/// records that cascading choice because the public reference does not fix
/// the per-section Qs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FilterKind {
    /// A peaking bell around `Frequency`.
    Peak,
    /// A low shelf with `Gain` applied below `Frequency`.
    LowShelf,
    /// A high shelf with `Gain` applied above `Frequency`.
    HighShelf,
    /// One-pole lowpass.
    Lowpass6,
    /// One biquad lowpass.
    Lowpass12,
    /// Two cascaded lowpass biquads.
    Lowpass24,
    /// Four cascaded lowpass biquads.
    Lowpass48,
    /// One biquad highpass.
    Highpass12,
    /// Two cascaded highpass biquads.
    Highpass24,
    /// Four cascaded highpass biquads.
    Highpass48,
    /// A constant-zero-dB-peak bandpass.
    Bandpass,
    /// A notch.
    Notch,
}

impl FilterKind {
    /// The number of biquad sections the kind cascades, or 0 for the
    /// one-pole lowpass.
    #[must_use]
    pub const fn biquad_sections(self) -> usize {
        match self {
            Self::Lowpass6 => 0,
            Self::Lowpass12 | Self::Highpass12 | Self::Bandpass | Self::Notch => 1,
            Self::Lowpass24 | Self::Highpass24 => 2,
            Self::Lowpass48 | Self::Highpass48 => 4,
            Self::Peak | Self::LowShelf | Self::HighShelf => 1,
        }
    }
}

/// The parameters of an `AudioFilter`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FilterParams {
    /// The response shape.
    pub kind: FilterKind,
    /// The corner, centre or shelf frequency in hertz.
    pub frequency_hz: f32,
    /// The biquad quality factor.
    pub q: f32,
    /// The shelf or peak gain in dB. Ignored by the pass and notch types.
    pub gain_db: f32,
}

impl Default for FilterParams {
    fn default() -> Self {
        Self {
            kind: FilterKind::Peak,
            frequency_hz: 1_000.0,
            q: std::f32::consts::FRAC_1_SQRT_2,
            gain_db: 0.0,
        }
    }
}

impl FilterParams {
    /// Builds parameters after clamping each field to its documented range.
    ///
    /// Frequencies are clamped to 20..=20,000 Hz, Q to 0.1..=10 and the shelf
    /// gain to -60..=60 dB. NaN is rejected.
    pub fn new(kind: FilterKind, frequency_hz: f32, q: f32, gain_db: f32) -> AudioResult<Self> {
        Ok(Self {
            kind,
            frequency_hz: clamp_checked(frequency_hz, 20.0, 20_000.0)?,
            q: clamp_checked(q, 0.1, 10.0)?,
            gain_db: clamp_checked(gain_db, -60.0, 60.0)?,
        })
    }

    /// The filter's amplitude response at `frequency_hz`.
    ///
    /// This is `|H(e^{j 2 pi f / fs})|` of the same coefficients the processor
    /// runs, so [`Self::gain_at_db`] paints exactly the response a script
    /// hears.
    #[must_use]
    pub fn gain_at(self, frequency_hz: f32, sample_rate: f32) -> f32 {
        if !frequency_hz.is_finite() || !sample_rate.is_finite() || sample_rate <= 0.0 {
            return 0.0;
        }
        let frequency = frequency_hz.clamp(0.0, sample_rate / 2.0);
        let omega = std::f64::consts::TAU * f64::from(frequency) / f64::from(sample_rate);
        let mut magnitude = if self.kind == FilterKind::Lowpass6 {
            one_pole_magnitude(self.frequency_hz, sample_rate, omega)
        } else {
            let section = BiquadSection::design(
                self.kind,
                self.frequency_hz,
                self.q,
                self.gain_db,
                sample_rate,
            );
            section
                .magnitude(omega)
                .powi(self.kind.biquad_sections() as i32)
        };
        if !magnitude.is_finite() || magnitude < 0.0 {
            magnitude = 0.0;
        }
        magnitude as f32
    }

    /// The filter's amplitude response at `frequency_hz` in decibels.
    ///
    /// A magnitude below the 32-bit float floor reports -120 dB rather than
    /// negative infinity.
    #[must_use]
    pub fn gain_at_db(self, frequency_hz: f32, sample_rate: f32) -> f32 {
        let amplitude = self.gain_at(frequency_hz, sample_rate);
        if amplitude <= 1e-6 {
            -120.0
        } else {
            20.0 * amplitude.log10()
        }
    }
}

/// One normalised biquad section (`a0` divided out).
#[derive(Debug, Clone, Copy, PartialEq)]
struct BiquadSection {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

impl BiquadSection {
    /// Designs an RBJ-cookbook section at `sample_rate`.
    fn design(kind: FilterKind, frequency: f32, q: f32, gain_db: f32, sample_rate: f32) -> Self {
        let sample_rate = sample_rate.max(1.0);
        let frequency = frequency.clamp(1.0, sample_rate / 2.0 - 1.0);
        let omega = std::f64::consts::TAU * f64::from(frequency) / f64::from(sample_rate);
        let (sin, cos) = omega.sin_cos();
        let q = f64::from(q.max(1e-4));
        let alpha = sin / (2.0 * q);
        let (b0, b1, b2, a0, a1, a2) = match kind {
            FilterKind::Peak => {
                let a = 10f64.powf(f64::from(gain_db) / 40.0);
                (
                    1.0 + alpha * a,
                    -2.0 * cos,
                    1.0 - alpha * a,
                    1.0 + alpha / a,
                    -2.0 * cos,
                    1.0 - alpha / a,
                )
            }
            FilterKind::LowShelf => {
                let a = 10f64.powf(f64::from(gain_db) / 40.0);
                let sqrt_a = a.sqrt();
                let common = 2.0 * sqrt_a * alpha;
                (
                    a * ((a + 1.0) - (a - 1.0) * cos + common),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                    a * ((a + 1.0) - (a - 1.0) * cos - common),
                    (a + 1.0) + (a - 1.0) * cos + common,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                    (a + 1.0) + (a - 1.0) * cos - common,
                )
            }
            FilterKind::HighShelf => {
                let a = 10f64.powf(f64::from(gain_db) / 40.0);
                let sqrt_a = a.sqrt();
                let common = 2.0 * sqrt_a * alpha;
                (
                    a * ((a + 1.0) + (a - 1.0) * cos + common),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                    a * ((a + 1.0) + (a - 1.0) * cos - common),
                    (a + 1.0) - (a - 1.0) * cos + common,
                    2.0 * ((a - 1.0) - (a + 1.0) * cos),
                    (a + 1.0) - (a - 1.0) * cos - common,
                )
            }
            FilterKind::Lowpass12 | FilterKind::Lowpass24 | FilterKind::Lowpass48 => (
                (1.0 - cos) / 2.0,
                1.0 - cos,
                (1.0 - cos) / 2.0,
                1.0 + alpha,
                -2.0 * cos,
                1.0 - alpha,
            ),
            FilterKind::Highpass12 | FilterKind::Highpass24 | FilterKind::Highpass48 => (
                (1.0 + cos) / 2.0,
                -(1.0 + cos),
                (1.0 + cos) / 2.0,
                1.0 + alpha,
                -2.0 * cos,
                1.0 - alpha,
            ),
            FilterKind::Bandpass => (alpha, 0.0, -alpha, 1.0 + alpha, -2.0 * cos, 1.0 - alpha),
            FilterKind::Notch => (1.0, -2.0 * cos, 1.0, 1.0 + alpha, -2.0 * cos, 1.0 - alpha),
            // The one-pole type has no biquad form; it is only reached through
            // `design` when a caller asks for a section of a kind that has
            // none, so return a pass-through section.
            FilterKind::Lowpass6 => (1.0, 0.0, 0.0, 1.0, 0.0, 0.0),
        };
        let a0 = if a0.abs() < 1e-12 { 1.0 } else { a0 };
        Self {
            b0: (b0 / a0) as f32,
            b1: (b1 / a0) as f32,
            b2: (b2 / a0) as f32,
            a1: (a1 / a0) as f32,
            a2: (a2 / a0) as f32,
        }
    }

    /// The section's magnitude response at normalised angular frequency
    /// `omega`.
    fn magnitude(self, omega: f64) -> f64 {
        let (sin1, cos1) = omega.sin_cos();
        let (sin2, cos2) = (2.0 * omega).sin_cos();
        let numerator_re =
            f64::from(self.b0) + f64::from(self.b1) * cos1 + f64::from(self.b2) * cos2;
        let numerator_im = -(f64::from(self.b1) * sin1 + f64::from(self.b2) * sin2);
        let denominator_re = 1.0 + f64::from(self.a1) * cos1 + f64::from(self.a2) * cos2;
        let denominator_im = -(f64::from(self.a1) * sin1 + f64::from(self.a2) * sin2);
        let numerator = (numerator_re * numerator_re + numerator_im * numerator_im).sqrt();
        let denominator =
            (denominator_re * denominator_re + denominator_im * denominator_im).sqrt();
        if denominator <= 1e-12 {
            0.0
        } else {
            numerator / denominator
        }
    }

    /// Runs one sample through the section in direct form II transposed.
    fn process(&self, state: &mut BiquadState, sample: f32) -> f32 {
        let output = self.b0 * sample + state.z1;
        state.z1 = self.b1 * sample - self.a1 * output + state.z2;
        state.z2 = self.b2 * sample - self.a2 * output;
        output
    }
}

/// The two delay taps of a biquad section.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct BiquadState {
    z1: f32,
    z2: f32,
}

/// The one-pole lowpass magnitude at `omega`.
fn one_pole_magnitude(frequency: f32, sample_rate: f32, omega: f64) -> f64 {
    let alpha = f64::from(one_pole_alpha(frequency, sample_rate));
    if alpha <= 0.0 {
        return 0.0;
    }
    // H(z) = alpha / (1 - (1 - alpha) z^-1).
    let pole = 1.0 - alpha;
    let denominator_re = 1.0 - pole * omega.cos();
    let denominator_im = pole * omega.sin();
    alpha / (denominator_re * denominator_re + denominator_im * denominator_im).sqrt()
}

/// The stateful processor of one `AudioFilter` node.
#[derive(Debug, Clone)]
pub struct FilterProcessor {
    params: FilterParams,
    sample_rate: f32,
    sections: [BiquadSection; 4],
    section_count: usize,
    one_pole_alpha: Option<f32>,
    channel_state: Vec<ChannelState>,
}

/// The filter state of one interleaved channel.
#[derive(Debug, Clone, Default)]
struct ChannelState {
    sections: [BiquadState; 4],
    one_pole: f32,
}

impl FilterProcessor {
    /// Builds a processor for `channels` interleaved channels.
    pub fn new(params: FilterParams, sample_rate: f32, channels: usize) -> Self {
        let sample_rate = if sample_rate.is_finite() && sample_rate > 0.0 {
            sample_rate
        } else {
            48_000.0
        };
        let count = params.kind.biquad_sections();
        let section = BiquadSection::design(
            params.kind,
            params.frequency_hz,
            params.q,
            params.gain_db,
            sample_rate,
        );
        Self {
            params,
            sample_rate,
            sections: [section; 4],
            section_count: count,
            one_pole_alpha: (params.kind == FilterKind::Lowpass6)
                .then(|| one_pole_alpha(params.frequency_hz, sample_rate)),
            channel_state: vec![ChannelState::default(); channels.max(1)],
        }
    }

    /// The current parameters.
    #[must_use]
    pub const fn params(&self) -> FilterParams {
        self.params
    }

    /// Replaces the parameters, resetting the filter state.
    ///
    /// Every field changes the response, so the delay taps from the previous
    /// coefficients cannot be reused.
    pub fn set_params(&mut self, params: FilterParams) {
        if params == self.params {
            return;
        }
        let channels = self.channel_state.len();
        let sample_rate = self.sample_rate;
        *self = Self::new(params, sample_rate, channels);
    }

    /// Processes one interleaved sample for `channel`, in place.
    pub fn process_sample(&mut self, channel: usize, sample: f32) -> f32 {
        let index = channel % self.channel_state.len();
        let state = &mut self.channel_state[index];
        if let Some(alpha) = self.one_pole_alpha {
            state.one_pole += alpha * (sample - state.one_pole);
            return state.one_pole;
        }
        let mut output = sample;
        for section in 0..self.section_count {
            output = self.sections[section].process(&mut state.sections[section], output);
        }
        output
    }
}

/// The parameters of one legacy `SoundEffect` subclass.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LegacyEffectKind {
    /// `ChorusSoundEffect`.
    Chorus {
        /// Modulation depth.
        depth: f32,
        /// Wet/dry mix.
        mix: f32,
        /// Modulation rate in hertz.
        rate: f32,
    },
    /// `CompressorSoundEffect`.
    Compressor {
        /// Attack time in seconds.
        attack: f32,
        /// Output gain in dB.
        gain_makeup: f32,
        /// Compression ratio.
        ratio: f32,
        /// Release time in seconds.
        release: f32,
        /// Threshold in dB.
        threshold: f32,
    },
    /// `DistortionSoundEffect`.
    Distortion {
        /// Amount of clipping.
        level: f32,
    },
    /// `EchoSoundEffect`.
    Echo {
        /// Delay time in seconds.
        delay: f32,
        /// Dry level in dB.
        dry_level: f32,
        /// Feedback fraction.
        feedback: f32,
        /// Wet level in dB.
        wet_level: f32,
    },
    /// `EqualizerSoundEffect`.
    Equalizer {
        /// High-band gain in dB.
        high_gain: f32,
        /// Low-band gain in dB.
        low_gain: f32,
        /// Mid-band gain in dB.
        mid_gain: f32,
    },
    /// `FlangeSoundEffect`.
    Flange {
        /// Modulation depth.
        depth: f32,
        /// Wet/dry mix.
        mix: f32,
        /// Modulation rate in hertz.
        rate: f32,
    },
    /// `PitchShiftSoundEffect`.
    PitchShift {
        /// Octave multiplier.
        octave: f32,
    },
    /// `ReverbSoundEffect`.
    Reverb {
        /// Decay time in seconds.
        decay_time: f32,
        /// Reflection density.
        density: f32,
        /// Reflection diffusion.
        diffusion: f32,
        /// Dry level in dB.
        dry_level: f32,
        /// Wet level in dB.
        wet_level: f32,
    },
    /// `TremoloSoundEffect`.
    Tremolo {
        /// Modulation depth.
        depth: f32,
        /// Waveform duty cycle.
        duty: f32,
        /// Modulation frequency in hertz.
        frequency: f32,
    },
}

impl LegacyEffectKind {
    /// The class's default parameters.
    #[must_use]
    pub fn default_for_class(class: LegacyEffectClass) -> Self {
        match class {
            LegacyEffectClass::Chorus => Self::Chorus {
                depth: 0.15,
                mix: 0.5,
                rate: 0.5,
            },
            LegacyEffectClass::Compressor => Self::Compressor {
                attack: 0.1,
                gain_makeup: 0.0,
                ratio: 40.0,
                release: 0.1,
                threshold: -40.0,
            },
            LegacyEffectClass::Distortion => Self::Distortion { level: 0.75 },
            LegacyEffectClass::Echo => Self::Echo {
                delay: 1.0,
                dry_level: 0.0,
                feedback: 0.5,
                wet_level: 0.0,
            },
            LegacyEffectClass::Equalizer => Self::Equalizer {
                high_gain: 0.0,
                low_gain: -20.0,
                mid_gain: -10.0,
            },
            LegacyEffectClass::Flange => Self::Flange {
                depth: 0.45,
                mix: 0.85,
                rate: 5.0,
            },
            LegacyEffectClass::PitchShift => Self::PitchShift { octave: 1.25 },
            LegacyEffectClass::Reverb => Self::Reverb {
                decay_time: 1.5,
                density: 1.0,
                diffusion: 1.0,
                dry_level: -6.0,
                wet_level: 0.0,
            },
            LegacyEffectClass::Tremolo => Self::Tremolo {
                depth: 1.0,
                duty: 0.5,
                frequency: 5.0,
            },
        }
    }
}

/// The nine legacy `SoundEffect` subclasses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LegacyEffectClass {
    /// `ChorusSoundEffect`.
    Chorus,
    /// `CompressorSoundEffect`.
    Compressor,
    /// `DistortionSoundEffect`.
    Distortion,
    /// `EchoSoundEffect`.
    Echo,
    /// `EqualizerSoundEffect`.
    Equalizer,
    /// `FlangeSoundEffect`.
    Flange,
    /// `PitchShiftSoundEffect`.
    PitchShift,
    /// `ReverbSoundEffect`.
    Reverb,
    /// `TremoloSoundEffect`.
    Tremolo,
}

/// One legacy effect attached to a `Sound` or `SoundGroup`.
#[derive(Debug, Clone, PartialEq)]
pub struct LegacyEffect {
    /// The effect class and its parameters.
    pub kind: LegacyEffectKind,
    /// `SoundEffect.Enabled`; false bypasses the effect.
    pub enabled: bool,
    /// `SoundEffect.Priority`; higher applies earlier. All built-in base
    /// priorities are 0, so ties keep child-list order.
    pub priority: i32,
}

impl LegacyEffect {
    /// Builds an enabled effect with priority 0.
    #[must_use]
    pub fn new(kind: LegacyEffectKind) -> Self {
        Self {
            kind,
            enabled: true,
            priority: 0,
        }
    }

    /// Builds an effect of a class with its documented defaults.
    #[must_use]
    pub fn with_defaults(class: LegacyEffectClass) -> Self {
        Self::new(LegacyEffectKind::default_for_class(class))
    }

    /// Orders the enabled effects of one node: higher `Priority` first, ties
    /// in child-list order. Returns the indices into `effects`.
    #[must_use]
    pub fn processing_order(effects: &[Self]) -> Vec<usize> {
        let mut order: Vec<usize> = (0..effects.len())
            .filter(|&index| effects[index].enabled)
            .collect();
        order.sort_by(|&a, &b| effects[b].priority.cmp(&effects[a].priority));
        order
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(actual: f32, expected: f32) {
        assert!((actual - expected).abs() < 1e-6, "{actual} != {expected}");
    }

    fn approx_db(actual_db: f32, expected_amplitude: f32) {
        approx(db_to_amplitude(actual_db), expected_amplitude);
    }

    #[test]
    fn t13_compressor() {
        let base = CompressorParams {
            threshold_db: -20.0,
            ratio: 4.0,
            attack_s: 0.1,
            release_s: 0.1,
            makeup_db: 0.0,
        };
        // The table's gain column.
        approx_db(base.gain_db(-4.0), 0.251_189);
        approx_db(base.gain_db(-30.0), 1.0);
        // The resulting output levels.
        approx_db(base.gain_db(-4.0) + -4.0, 0.158_489);
        approx_db(base.gain_db(-30.0) + -30.0, 0.031_623);
        let makeup = CompressorParams {
            makeup_db: 6.0,
            ..base
        };
        approx_db(makeup.gain_db(-4.0), 0.501_187);
        approx_db(makeup.gain_db(-30.0), 1.995_262);
        approx_db(makeup.gain_db(-4.0) + -4.0, 0.316_228);
        approx_db(makeup.gain_db(-30.0) + -30.0, 0.063_096);
        let unity = CompressorParams { ratio: 1.0, ..base };
        approx_db(unity.gain_db(-4.0), 1.0);
        approx_db(unity.gain_db(-4.0) + -4.0, 0.630_957);
    }

    #[test]
    fn t13_limiter() {
        let limiter = LimiterParams::default();
        approx(limiter.gain(6.0), 0.501_187);
        approx(limiter.gain(-6.0), 1.0);
    }

    #[test]
    fn t13_equalizer_gains() {
        approx(
            EqualizerParams::legacy(-6.0, 0.0, 0.0).band_gain(EqualizerBand::Low),
            0.501_187,
        );
        approx(
            EqualizerParams::legacy(6.0, 0.0, 0.0).band_gain(EqualizerBand::Low),
            1.995_262,
        );
        approx(
            EqualizerParams::legacy(0.0, 0.0, 0.0).band_gain(EqualizerBand::Mid),
            1.0,
        );
    }

    #[test]
    fn t13_gate_hysteresis() {
        let mut gate = Gate::new(GateParams {
            threshold_db: NumberRange::try_new(-36.0, -24.0).unwrap(),
            attack_s: 0.01,
            release_s: 0.1,
        });
        assert_eq!(gate.gain(), 0.0);
        gate.process(-20.0, 0.01);
        approx(gate.gain(), 1.0);
        gate.process(-30.0, 0.01);
        approx(gate.gain(), 1.0);
        gate.process(-40.0, 0.1);
        approx(gate.gain(), 0.0);
    }

    #[test]
    fn legacy_effect_defaults_and_order() {
        let mut effects = [
            LegacyEffect::with_defaults(LegacyEffectClass::Tremolo),
            LegacyEffect::with_defaults(LegacyEffectClass::Chorus),
            LegacyEffect::with_defaults(LegacyEffectClass::Echo),
        ];
        effects[1].priority = 5;
        effects[2].priority = 10;
        assert_eq!(LegacyEffect::processing_order(&effects), [2, 1, 0]);
        effects[0].enabled = false;
        assert_eq!(LegacyEffect::processing_order(&effects), [2, 1]);
        let compressor = LegacyEffect::with_defaults(LegacyEffectClass::Compressor);
        assert!(matches!(
            compressor.kind,
            LegacyEffectKind::Compressor {
                threshold: -40.0,
                ..
            }
        ));
        let equalizer = LegacyEffect::with_defaults(LegacyEffectClass::Equalizer);
        assert!(matches!(
            equalizer.kind,
            LegacyEffectKind::Equalizer {
                low_gain: -20.0,
                mid_gain: -10.0,
                high_gain: 0.0,
            }
        ));
    }

    #[test]
    fn filter_parameters_validate_and_clamp() {
        let params = FilterParams::new(FilterKind::Lowpass12, 1_000.0, 0.707, 0.0).unwrap();
        assert_eq!(params.frequency_hz, 1_000.0);
        // Out-of-range fields clamp to the documented limits.
        let clamped = FilterParams::new(FilterKind::Peak, 1.0, 100.0, 200.0).unwrap();
        assert_eq!(clamped.frequency_hz, 20.0);
        assert_eq!(clamped.q, 10.0);
        assert_eq!(clamped.gain_db, 60.0);
        assert!(FilterParams::new(FilterKind::Peak, f32::NAN, 1.0, 0.0).is_err());
    }

    #[test]
    fn lowpass_response_falls_off_with_order() {
        let rate = 48_000.0;
        let first = FilterParams::new(FilterKind::Lowpass12, 1_000.0, 0.707, 0.0).unwrap();
        // A Butterworth biquad lowpass (Q = 0.707) is flat at DC and -3 dB at
        // its corner.
        assert!(first.gain_at_db(0.0, rate).abs() < 0.01);
        assert!((first.gain_at_db(1_000.0, rate) + 3.0).abs() < 0.5);
        // One octave above the corner it is roughly 9 dB lower.
        let octave = first.gain_at_db(2_000.0, rate) - first.gain_at_db(1_000.0, rate);
        assert!((-11.5..=-8.0).contains(&octave), "octave slope {octave}");
        // Cascades multiply in dB: the 48 dB type is four times the 12 dB one.
        let fourth = FilterParams::new(FilterKind::Lowpass48, 1_000.0, 0.707, 0.0).unwrap();
        assert!(
            (fourth.gain_at_db(4_000.0, rate) - 4.0 * first.gain_at_db(4_000.0, rate)).abs() < 1e-3
        );
        // The 6 dB type keeps the same corner but rolls off more gently.
        let gentle = FilterParams::new(FilterKind::Lowpass6, 1_000.0, 0.707, 0.0).unwrap();
        assert!((gentle.gain_at_db(1_000.0, rate) + 3.0).abs() < 0.5);
    }

    #[test]
    fn peak_and_notch_read_their_gain_at_the_centre() {
        let rate = 48_000.0;
        let peak = FilterParams::new(FilterKind::Peak, 2_000.0, 1.0, 12.0).unwrap();
        let centre = peak.gain_at_db(2_000.0, rate);
        assert!((centre - 12.0).abs() < 0.1, "peak centre {centre}");
        assert!(peak.gain_at_db(20.0, rate).abs() < 0.01);
        let notch = FilterParams::new(FilterKind::Notch, 2_000.0, 1.0, 0.0).unwrap();
        assert!(notch.gain_at_db(2_000.0, rate) <= -60.0);
        assert!(notch.gain_at_db(20.0, rate).abs() < 0.1);
    }

    #[test]
    fn filter_processor_removes_high_frequencies() {
        let rate = 48_000.0f32;
        let params = FilterParams::new(FilterKind::Lowpass12, 500.0, 0.707, 0.0).unwrap();
        let mut processor = FilterProcessor::new(params, rate, 1);
        let mut energy = 0.0f64;
        let frames = 4_800;
        for frame in 0..frames {
            let sample = (std::f32::consts::TAU * 6_000.0 * frame as f32 / rate).sin();
            let output = processor.process_sample(0, sample);
            // Skip the filter's settling time.
            if frame > 480 {
                energy += f64::from(output) * f64::from(output);
            }
        }
        let rms = (energy / (frames - 481) as f64).sqrt();
        assert!(rms < 0.05, "6 kHz through a 500 Hz lowpass: {rms}");
        // The same filter passes a tone below its corner.
        let mut processor = FilterProcessor::new(params, rate, 1);
        let mut energy = 0.0f64;
        for frame in 0..frames {
            let sample = (std::f32::consts::TAU * 100.0 * frame as f32 / rate).sin();
            let output = processor.process_sample(0, sample);
            if frame > 480 {
                energy += f64::from(output) * f64::from(output);
            }
        }
        let rms = (energy / (frames - 481) as f64).sqrt();
        assert!(rms > 0.6, "100 Hz through a 500 Hz lowpass: {rms}");
    }

    #[test]
    fn filter_processor_rebuilds_on_parameter_change() {
        let rate = 48_000.0;
        let mut processor = FilterProcessor::new(FilterParams::default(), rate, 2);
        assert_eq!(processor.params(), FilterParams::default());
        let changed = FilterParams::new(FilterKind::Highpass24, 300.0, 0.5, 3.0).unwrap();
        processor.set_params(changed);
        assert_eq!(processor.params(), changed);
        assert!(processor.process_sample(1, 1.0).is_finite());
    }
}
