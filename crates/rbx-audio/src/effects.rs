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
}
