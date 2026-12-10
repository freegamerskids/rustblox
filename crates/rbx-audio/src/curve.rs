//! Distance and angle attenuation: the legacy rolloff modes, the advanced
//! preset modes, piecewise-linear curves and volumetric surface distances.

use rbx_math::NumberRange;

use crate::error::{AudioError, AudioResult};

/// The maximum number of keypoints an attenuation curve may hold.
pub const MAX_CURVE_POINTS: usize = 400;

/// The legacy `RollOffMode` enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RollOffMode {
    /// Unity inside the minimum distance, then `a / d`, silent at the maximum.
    #[default]
    Inverse,
    /// A straight line from 1 at the minimum distance to 0 at the maximum.
    Linear,
    /// The square of [`RollOffMode::Linear`].
    LinearSquare,
    /// The smaller of the inverse and linear-square curves.
    InverseTapered,
}

/// The advanced `DistanceAttenuationMode` enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DistanceAttenuationMode {
    /// Use the endpoint's custom curve, or the built-in `4 / d` curve.
    #[default]
    Custom,
    /// A straight line from 1 at the lower bound to 0 at the upper bound.
    Linear,
    /// The square of [`DistanceAttenuationMode::Linear`].
    LinearSquared,
    /// `a / d` beyond the lower bound, with no upper cut-off.
    Inverse,
    /// The smaller of `Inverse` and `LinearSquared`, reaching 0 at the upper
    /// bound.
    InverseTapered,
}

/// The built-in lower bound of the advanced default distance curve, in studs.
pub const DEFAULT_EMITTER_CURVE_MIN: f32 = 4.0;
/// The built-in upper bound of the advanced default distance curve, in studs.
pub const DEFAULT_EMITTER_CURVE_MAX: f32 = 10_000.0;

/// The built-in advanced emitter distance curve: unity to 4 studs, `4 / d`
/// up to 10,000 studs, silence at and beyond 10,000.
#[must_use]
pub fn default_emitter_distance_gain(distance: f32) -> f32 {
    if distance.is_nan() {
        return 0.0;
    }
    if distance <= DEFAULT_EMITTER_CURVE_MIN {
        1.0
    } else if distance < DEFAULT_EMITTER_CURVE_MAX {
        DEFAULT_EMITTER_CURVE_MIN / distance
    } else {
        0.0
    }
}

/// Gain of a legacy rolloff curve at `distance`.
///
/// `min` is `RollOffMinDistance`, `max` is `RollOffMaxDistance` and `scale` is
/// `SoundService.RolloffScale`. The scale modifies the inverse falloff only,
/// replacing `d` with `min + scale * (distance - min)` beyond the minimum.
/// When `max <= min` the curve is a step: 1 up to `min`, 0 beyond it.
///
/// All results are clamped to `0..=1`; a NaN distance yields 0.
#[must_use]
pub fn legacy_rolloff_gain(
    mode: RollOffMode,
    min: f32,
    max: f32,
    distance: f32,
    scale: f32,
) -> f32 {
    if distance.is_nan() {
        return 0.0;
    }
    if max.is_nan() || min.is_nan() {
        return step_gain(min, distance);
    }
    if max <= min {
        return step_gain(min, distance);
    }
    if distance <= min {
        return 1.0;
    }
    if distance >= max {
        return 0.0;
    }
    let scale = if scale.is_nan() { 0.0 } else { scale.max(0.0) };
    let linear = (max - distance) / (max - min);
    let inverse = scaled_inverse_gain(min, distance, scale);
    let gain = match mode {
        RollOffMode::Inverse => inverse,
        RollOffMode::Linear => linear,
        RollOffMode::LinearSquare => linear * linear,
        RollOffMode::InverseTapered => inverse.min(linear * linear),
    };
    gain.clamp(0.0, 1.0)
}

/// Gain of a legacy inverse curve at `distance` beyond `min`.
///
/// `a / (a + scale * (d - a))`, with a zero minimum distance treated as silent
/// beyond zero and a zero scale as unity until the maximum cut-off.
#[must_use]
pub fn scaled_inverse_gain(min: f32, distance: f32, scale: f32) -> f32 {
    if distance <= min {
        return 1.0;
    }
    if min <= 0.0 {
        return 0.0;
    }
    let denominator = min + scale.max(0.0) * (distance - min);
    if denominator <= 0.0 || !denominator.is_finite() {
        0.0
    } else {
        (min / denominator).clamp(0.0, 1.0)
    }
}

/// The step rule used when a rolloff or preset range is degenerate.
fn step_gain(min: f32, distance: f32) -> f32 {
    if distance <= min { 1.0 } else { 0.0 }
}

/// Gain of an advanced preset distance mode at `distance`.
///
/// `min` and `max` are `DistanceAttenuationBounds`. `Custom` is not a preset;
/// it returns 0 here and is resolved by
/// [`AttenuationCurve::emitter_distance_gain`].
#[must_use]
pub fn preset_distance_gain(
    mode: DistanceAttenuationMode,
    min: f32,
    max: f32,
    distance: f32,
) -> f32 {
    if distance.is_nan() {
        return 0.0;
    }
    if distance <= min {
        return 1.0;
    }
    if max <= min {
        return step_gain(min, distance);
    }
    let linear = (max - distance) / (max - min);
    let linear_squared = linear * linear;
    let inverse = min / distance;
    let gain = match mode {
        DistanceAttenuationMode::Custom => return 0.0,
        DistanceAttenuationMode::Linear => {
            if distance >= max {
                0.0
            } else {
                linear
            }
        }
        DistanceAttenuationMode::LinearSquared => {
            if distance >= max {
                0.0
            } else {
                linear_squared
            }
        }
        DistanceAttenuationMode::Inverse => inverse,
        DistanceAttenuationMode::InverseTapered => {
            if distance >= max {
                0.0
            } else {
                inverse.min(linear_squared)
            }
        }
    };
    gain.clamp(0.0, 1.0)
}

/// A validated piecewise-linear attenuation curve.
///
/// Keys are strictly increasing and values lie in `0..=1`. Samples below the
/// first key return its value, samples above the last key return its value,
/// and samples between keys interpolate linearly.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Curve {
    points: Vec<(f32, f32)>,
}

/// Which domain a curve's keys are validated against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CurveKind {
    /// Distance in studs: keys must be finite and non-negative.
    Distance,
    /// Angle in degrees: keys must lie in `0..=180`.
    Angle,
}

impl Curve {
    /// Builds a curve from unsorted key/value pairs.
    ///
    /// Fails when the table is empty, has more than [`MAX_CURVE_POINTS`]
    /// entries, contains a duplicate key, a key outside the [`CurveKind`]
    /// domain, or a value outside `0..=1`. NaN keys and values are rejected.
    pub fn from_pairs(
        kind: CurveKind,
        pairs: impl IntoIterator<Item = (f32, f32)>,
    ) -> AudioResult<Self> {
        let mut points: Vec<(f32, f32)> = pairs.into_iter().collect();
        if points.is_empty() {
            return Err(AudioError::CurveValueOutOfRange);
        }
        if points.len() > MAX_CURVE_POINTS {
            return Err(AudioError::CurveTooLarge);
        }
        for (key, value) in &points {
            if !key.is_finite() || *key < 0.0 || (kind == CurveKind::Angle && *key > 180.0) {
                return Err(AudioError::CurveKeyOutOfRange);
            }
            if !value.is_finite() || !(0.0..=1.0).contains(value) {
                return Err(AudioError::CurveValueOutOfRange);
            }
        }
        points.sort_by(|a, b| a.0.total_cmp(&b.0));
        for window in points.windows(2) {
            if window[0].0 == window[1].0 {
                return Err(AudioError::DuplicateCurveKey);
            }
        }
        Ok(Self { points })
    }

    /// The curve's points in increasing key order.
    #[must_use]
    pub fn points(&self) -> &[(f32, f32)] {
        &self.points
    }

    /// Interpolates the curve at `query`, extending the outermost values.
    #[must_use]
    pub fn sample(&self, query: f32) -> f32 {
        self.sample_f64(f64::from(query)) as f32
    }

    /// Interpolates the curve at `query` with double-precision arithmetic.
    ///
    /// A NaN query returns the first point's value.
    #[must_use]
    pub fn sample_f64(&self, query: f64) -> f64 {
        let Some(first) = self.points.first() else {
            return 0.0;
        };
        if query.is_nan() {
            return f64::from(first.1);
        }
        let query = query as f32;
        if query <= first.0 {
            return f64::from(first.1);
        }
        let Some(last) = self.points.last() else {
            return 0.0;
        };
        if query >= last.0 {
            return f64::from(last.1);
        }
        for window in self.points.windows(2) {
            let (x0, y0) = window[0];
            let (x1, y1) = window[1];
            if query <= x1 {
                let t = f64::from((query - x0) / (x1 - x0));
                return f64::from(y0) + (f64::from(y1) - f64::from(y0)) * t;
            }
        }
        f64::from(last.1)
    }
}

/// One endpoint's attenuation configuration: a distance curve and an angle
/// curve, each optional.
///
/// An emitter's distance mode selects between a preset and the custom curve;
/// a listener always uses the custom curve, and both default to unity.
#[derive(Debug, Clone, PartialEq)]
pub struct AttenuationCurve {
    mode: DistanceAttenuationMode,
    bounds: NumberRange,
    custom_distance: Option<Curve>,
    custom_angle: Option<Curve>,
}

impl Default for AttenuationCurve {
    fn default() -> Self {
        Self {
            mode: DistanceAttenuationMode::Custom,
            bounds: NumberRange::try_new(4.0, 10_000.0).unwrap_or_default(),
            custom_distance: None,
            custom_angle: None,
        }
    }
}

impl AttenuationCurve {
    /// Builds the default configuration: custom mode, default bounds, and no
    /// custom curves (the emitter default `4 / d` curve, unity on the
    /// listener).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The distance-attenuation mode.
    #[must_use]
    pub fn mode(&self) -> DistanceAttenuationMode {
        self.mode
    }

    /// Selects the distance-attenuation mode.
    pub fn set_mode(&mut self, mode: DistanceAttenuationMode) {
        self.mode = mode;
    }

    /// The preset bounds.
    #[must_use]
    pub fn bounds(&self) -> NumberRange {
        self.bounds
    }

    /// Selects the preset bounds. The built-in default curve does not change.
    pub fn set_bounds(&mut self, bounds: NumberRange) {
        self.bounds = bounds;
    }

    /// The custom distance curve, when one is set.
    #[must_use]
    pub fn distance_curve(&self) -> Option<&Curve> {
        self.custom_distance.as_ref()
    }

    /// Replaces the custom distance curve; `None` restores the default.
    ///
    /// The curve is validated against [`CurveKind::Distance`].
    pub fn set_distance_curve(&mut self, pairs: Option<&[(f32, f32)]>) -> AudioResult<()> {
        self.custom_distance = match pairs {
            Some(pairs) if !pairs.is_empty() => Some(Curve::from_pairs(
                CurveKind::Distance,
                pairs.iter().copied(),
            )?),
            _ => None,
        };
        Ok(())
    }

    /// The custom angle curve, when one is set.
    #[must_use]
    pub fn angle_curve(&self) -> Option<&Curve> {
        self.custom_angle.as_ref()
    }

    /// Replaces the custom angle curve; `None` restores the constant 1.
    ///
    /// The curve is validated against [`CurveKind::Angle`].
    pub fn set_angle_curve(&mut self, pairs: Option<&[(f32, f32)]>) -> AudioResult<()> {
        self.custom_angle = match pairs {
            Some(pairs) if !pairs.is_empty() => {
                Some(Curve::from_pairs(CurveKind::Angle, pairs.iter().copied())?)
            }
            _ => None,
        };
        Ok(())
    }

    /// The distance gain for a custom-curve endpoint (an `AudioListener`).
    #[must_use]
    pub fn listener_distance_gain(&self, distance: f32) -> f32 {
        match &self.custom_distance {
            Some(curve) => curve.sample(distance).clamp(0.0, 1.0),
            None => 1.0,
        }
    }

    /// The angle gain for any endpoint.
    #[must_use]
    pub fn angle_gain(&self, angle: f32) -> f32 {
        match &self.custom_angle {
            Some(curve) => curve.sample(angle).clamp(0.0, 1.0),
            None => 1.0,
        }
    }

    /// The distance gain for an emitter at `distance`.
    ///
    /// Preset modes use [`preset_distance_gain`]; `Custom` uses the custom
    /// curve when set, and otherwise the built-in [`default_emitter_distance_gain`].
    #[must_use]
    pub fn emitter_distance_gain(&self, distance: f32) -> f32 {
        match self.mode {
            DistanceAttenuationMode::Custom => match &self.custom_distance {
                Some(curve) => curve.sample(distance).clamp(0.0, 1.0),
                None => default_emitter_distance_gain(distance),
            },
            mode => preset_distance_gain(mode, self.bounds.min(), self.bounds.max(), distance),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(actual: f32, expected: f32) {
        assert!((actual - expected).abs() < 1e-6, "{actual} != {expected}");
    }

    fn f64_approx(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-6, "{actual} != {expected}");
    }

    #[test]
    fn t1_legacy_rolloff() {
        let rows = [
            (0.0, [1.0, 1.0, 1.0, 1.0]),
            (5.0, [1.0, 1.0, 1.0, 1.0]),
            (10.0, [1.0, 1.0, 1.0, 1.0]),
            (25.0, [0.4, 0.833_333, 0.694_444, 0.4]),
            (40.0, [0.25, 0.666_667, 0.444_444, 0.25]),
            (80.0, [0.125, 0.222_222, 0.049_383, 0.049_383]),
            (100.0, [0.0, 0.0, 0.0, 0.0]),
            (150.0, [0.0, 0.0, 0.0, 0.0]),
        ];
        let modes = [
            RollOffMode::Inverse,
            RollOffMode::Linear,
            RollOffMode::LinearSquare,
            RollOffMode::InverseTapered,
        ];
        for (distance, expected) in rows {
            for (mode, want) in modes.iter().zip(expected) {
                approx(legacy_rolloff_gain(*mode, 10.0, 100.0, distance, 1.0), want);
            }
        }
    }

    #[test]
    fn t2_rolloff_scale_and_degenerate_ranges() {
        let rows = [
            (10.0, 1.0, 1.0),
            (25.0, 0.25, 0.25),
            (40.0, 0.142_857, 0.142_857),
            (80.0, 0.066_667, 0.049_383),
            (100.0, 0.0, 0.0),
        ];
        for (distance, inverse, tapered) in rows {
            approx(
                legacy_rolloff_gain(RollOffMode::Inverse, 10.0, 100.0, distance, 2.0),
                inverse,
            );
            approx(
                legacy_rolloff_gain(RollOffMode::InverseTapered, 10.0, 100.0, distance, 2.0),
                tapered,
            );
        }
        // A scale of 0 keeps the inverse branch at unity below the maximum.
        approx(
            legacy_rolloff_gain(RollOffMode::Inverse, 10.0, 100.0, 50.0, 0.0),
            1.0,
        );
        // ... and tapered then equals linear-square.
        approx(
            legacy_rolloff_gain(RollOffMode::InverseTapered, 10.0, 100.0, 80.0, 0.0),
            legacy_rolloff_gain(RollOffMode::LinearSquare, 10.0, 100.0, 80.0, 1.0),
        );
        // Degenerate ranges.
        approx(
            legacy_rolloff_gain(RollOffMode::Inverse, 50.0, 50.0, 50.0, 1.0),
            1.0,
        );
        approx(
            legacy_rolloff_gain(RollOffMode::Inverse, 50.0, 50.0, 50.001, 1.0),
            0.0,
        );
        approx(
            legacy_rolloff_gain(RollOffMode::Linear, 60.0, 50.0, 60.0, 1.0),
            1.0,
        );
        approx(
            legacy_rolloff_gain(RollOffMode::Linear, 60.0, 50.0, 60.001, 1.0),
            0.0,
        );
        // Zero minimum distance.
        approx(
            legacy_rolloff_gain(RollOffMode::Inverse, 0.0, 100.0, 0.0, 1.0),
            1.0,
        );
        approx(
            legacy_rolloff_gain(RollOffMode::Inverse, 0.0, 100.0, 0.5, 1.0),
            0.0,
        );
    }

    #[test]
    fn t7_default_emitter_curve() {
        let rows = [
            (0.0, 1.0),
            (3.9, 1.0),
            (4.0, 1.0),
            (4.1, 0.975_610),
            (4.5, 0.888_889),
            (5.0, 0.8),
            (10.0, 0.4),
            (1000.0, 0.004),
            (9000.0, 0.000_444),
            (9999.0, 0.000_4),
            (10_000.0, 0.0),
            (12_000.0, 0.0),
        ];
        for (distance, expected) in rows {
            let actual = default_emitter_distance_gain(distance);
            assert!(
                (actual - expected).abs() < 1e-6,
                "d={distance}: {actual} != {expected}"
            );
        }
    }

    #[test]
    fn t8_advanced_presets() {
        let rows = [
            (4.0, [1.0, 1.0, 1.0, 1.0]),
            (52.0, [0.5, 0.25, 0.076_923, 0.076_923]),
            (76.0, [0.25, 0.062_5, 0.052_632, 0.052_632]),
            (88.0, [0.125, 0.015_625, 0.045_455, 0.015_625]),
            (100.0, [0.0, 0.0, 0.04, 0.0]),
            (150.0, [0.0, 0.0, 0.026_667, 0.0]),
        ];
        let modes = [
            DistanceAttenuationMode::Linear,
            DistanceAttenuationMode::LinearSquared,
            DistanceAttenuationMode::Inverse,
            DistanceAttenuationMode::InverseTapered,
        ];
        for (distance, expected) in rows {
            for (mode, want) in modes.iter().zip(expected) {
                approx(preset_distance_gain(*mode, 4.0, 100.0, distance), want);
            }
        }
    }

    #[test]
    fn t9_custom_curves() {
        let distance = Curve::from_pairs(
            CurveKind::Distance,
            [(0.0, 0.0), (10.0, 1.0), (20.0, 0.5), (100.0, 0.0)],
        )
        .unwrap();
        for (query, expected) in [
            (0.0, 0.0),
            (5.0, 0.5),
            (10.0, 1.0),
            (15.0, 0.75),
            (20.0, 0.5),
            (50.0, 0.312_5),
            (100.0, 0.0),
            (150.0, 0.0),
        ] {
            f64_approx(distance.sample_f64(query), expected);
        }
        let single = Curve::from_pairs(CurveKind::Distance, [(30.0, 0.25)]).unwrap();
        for query in [0.0, 30.0, 31.0, 1000.0] {
            approx(single.sample(query), 0.25);
        }
        let angle =
            Curve::from_pairs(CurveKind::Angle, [(0.0, 1.0), (90.0, 0.5), (180.0, 0.0)]).unwrap();
        for (query, expected) in [
            (0.0, 1.0),
            (45.0, 0.75),
            (90.0, 0.5),
            (135.0, 0.25),
            (180.0, 0.0),
        ] {
            approx(angle.sample(query), expected);
        }
    }

    #[test]
    fn t14_curve_validation() {
        assert!(matches!(
            Curve::from_pairs(CurveKind::Distance, [(0.0, 1.5)]),
            Err(AudioError::CurveValueOutOfRange)
        ));
        assert!(matches!(
            Curve::from_pairs(CurveKind::Angle, [(200.0, 0.5)]),
            Err(AudioError::CurveKeyOutOfRange)
        ));
        assert!(matches!(
            Curve::from_pairs(CurveKind::Distance, [(f32::NAN, 0.5)]),
            Err(AudioError::CurveKeyOutOfRange)
        ));
        let mut config = AttenuationCurve::new();
        config.set_distance_curve(Some(&[(0.0, 0.5)])).unwrap();
        assert!(config.set_distance_curve(Some(&[(0.0, 1.5)])).is_err());
        assert_eq!(config.distance_curve().unwrap().points(), [(0.0, 0.5)]);
        assert!(config.set_angle_curve(Some(&[(200.0, 0.5)])).is_err());
        config
            .set_angle_curve(Some(&[(0.0, 1.0), (180.0, 0.0)]))
            .unwrap();
        assert!(
            config
                .set_angle_curve(Some(&[(0.0, 1.0), (200.0, 0.0)]))
                .is_err()
        );
        assert_eq!(
            config.angle_curve().unwrap().points(),
            [(0.0, 1.0), (180.0, 0.0)]
        );
        // nil restores the defaults.
        config.set_distance_curve(None).unwrap();
        config.set_angle_curve(None).unwrap();
        assert!(config.distance_curve().is_none());
        assert!(config.angle_curve().is_none());
        approx(config.emitter_distance_gain(5.0), 0.8);
        approx(config.angle_gain(90.0), 1.0);
    }
}
