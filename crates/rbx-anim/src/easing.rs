//! Tween and pose easing curves.
//!
//! Every tween style is one forward ("In") base curve on `[0, 1]`; the `Out`
//! and `InOut` directions are derived from it. `Bezier` and `Spring` exist in
//! the `EasingStyle` enum but have no TweenService curve and are rejected by
//! [`get_value`].
//!
//! Pose easing uses the same base shapes with inverted direction names:
//! `PoseEasingDirection::Out` is the forward curve and `In` the reversed one.
//! See `docs/spec/tween-animation.md` sections 5 and 9.3.

use std::error::Error;
use std::f64::consts::PI;
use std::fmt;

/// The `EasingStyle` enum as exposed by the reflection dump.
///
/// The integer values match the enum item values; they are available through
/// [`EasingStyle::value`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum EasingStyle {
    /// Constant velocity.
    Linear = 0,
    /// Sine curve.
    Sine = 1,
    /// Back overshoot.
    Back = 2,
    /// Quadratic curve; the default.
    #[default]
    Quad = 3,
    /// Quartic curve.
    Quart = 4,
    /// Quintic curve.
    Quint = 5,
    /// Bouncing curve.
    Bounce = 6,
    /// Elastic curve.
    Elastic = 7,
    /// Exponential curve.
    Exponential = 8,
    /// Circular curve.
    Circular = 9,
    /// Cubic curve.
    Cubic = 10,
    /// Exists in the enum but has no TweenService curve.
    Bezier = 11,
    /// Exists in the enum but has no TweenService curve.
    Spring = 12,
}

impl EasingStyle {
    /// The enum item value.
    pub const fn value(self) -> i32 {
        self as i32
    }

    /// Looks up an enum item value; unknown values return `None`.
    pub const fn from_value(value: i32) -> Option<Self> {
        Some(match value {
            0 => Self::Linear,
            1 => Self::Sine,
            2 => Self::Back,
            3 => Self::Quad,
            4 => Self::Quart,
            5 => Self::Quint,
            6 => Self::Bounce,
            7 => Self::Elastic,
            8 => Self::Exponential,
            9 => Self::Circular,
            10 => Self::Cubic,
            11 => Self::Bezier,
            12 => Self::Spring,
            _ => return None,
        })
    }

    /// Whether the style has a TweenService curve.
    ///
    /// `Bezier` and `Spring` do not; they cannot appear in a usable
    /// `TweenInfo` and [`get_value`] rejects them.
    pub const fn has_curve(self) -> bool {
        !matches!(self, Self::Bezier | Self::Spring)
    }
}

/// The `EasingDirection` enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum EasingDirection {
    /// The style applies in the forward direction.
    In = 0,
    /// The style applies in reverse; the default.
    #[default]
    Out = 1,
    /// Forward for the first half, reversed for the second.
    InOut = 2,
}

impl EasingDirection {
    /// The enum item value.
    pub const fn value(self) -> i32 {
        self as i32
    }

    /// Looks up an enum item value; unknown values return `None`.
    pub const fn from_value(value: i32) -> Option<Self> {
        Some(match value {
            0 => Self::In,
            1 => Self::Out,
            2 => Self::InOut,
            _ => return None,
        })
    }
}

/// The `PoseEasingStyle` enum.
///
/// Pose easing has its own style set; it is not a subset of
/// [`EasingStyle`] because the two enumerations name different integer
/// values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum PoseEasingStyle {
    /// Linear interpolation; the default.
    #[default]
    Linear = 0,
    /// Step at the end of the segment.
    Constant = 1,
    /// The tween Elastic curve.
    Elastic = 2,
    /// The legacy cubic spelling; see [`pose_ease`].
    Cubic = 3,
    /// The tween Bounce curve.
    Bounce = 4,
    /// The fixed cubic spelling.
    CubicV2 = 5,
}

impl PoseEasingStyle {
    /// The enum item value.
    pub const fn value(self) -> i32 {
        self as i32
    }

    /// Looks up an enum item value; unknown values return `None`.
    pub const fn from_value(value: i32) -> Option<Self> {
        Some(match value {
            0 => Self::Linear,
            1 => Self::Constant,
            2 => Self::Elastic,
            3 => Self::Cubic,
            4 => Self::Bounce,
            5 => Self::CubicV2,
            _ => return None,
        })
    }
}

/// The `PoseEasingDirection` enum.
///
/// The names are inverted relative to [`EasingDirection`]: `Out` is the
/// forward base curve.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum PoseEasingDirection {
    /// The reversed base curve.
    In = 0,
    /// The forward base curve; the default.
    #[default]
    Out = 1,
    /// Forward then reversed.
    InOut = 2,
}

impl PoseEasingDirection {
    /// The enum item value.
    pub const fn value(self) -> i32 {
        self as i32
    }

    /// Looks up an enum item value; unknown values return `None`.
    pub const fn from_value(value: i32) -> Option<Self> {
        Some(match value {
            0 => Self::In,
            1 => Self::Out,
            2 => Self::InOut,
            _ => return None,
        })
    }
}

/// The error returned by [`get_value`] for a style without a curve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoCurveError {
    /// The rejected style.
    pub style: EasingStyle,
}

impl fmt::Display for NoCurveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "easing style {:?} has no TweenService curve", self.style)
    }
}

impl Error for NoCurveError {}

/// Evaluates the TweenService easing curve for `alpha`.
///
/// `alpha` is clamped to `[0, 1]`; `NaN` propagates as `NaN`, negative
/// infinity behaves as zero and positive infinity as one. The endpoints are
/// exact (`0` and `1`) for every style and direction. `Linear` returns the
/// clamped alpha for every direction.
///
/// # Errors
///
/// Returns [`NoCurveError`] when `style` is `Bezier` or `Spring`; those items
/// exist in the enum but have no tween curve.
pub fn get_value(
    alpha: f32,
    style: EasingStyle,
    direction: EasingDirection,
) -> Result<f32, NoCurveError> {
    if !style.has_curve() {
        return Err(NoCurveError { style });
    }
    Ok(evaluate(alpha, style, direction) as f32)
}

/// The base curve of a tween style at an unclamped time.
fn base_curve(style: EasingStyle, t: f64) -> f64 {
    match style {
        EasingStyle::Linear => t,
        EasingStyle::Sine => 1.0 - (PI * t / 2.0).cos(),
        EasingStyle::Back => {
            /// The standard back constant.
            const C: f64 = 1.70158;
            (C + 1.0) * t * t * t - C * t * t
        }
        EasingStyle::Quad => t * t,
        EasingStyle::Quart => t * t * t * t,
        EasingStyle::Quint => t * t * t * t * t,
        EasingStyle::Bounce => 1.0 - out_bounce(1.0 - t),
        EasingStyle::Elastic => (10.0 * t - 10.0).exp2() * (6.5 * PI * t).sin(),
        EasingStyle::Exponential => {
            if t == 0.0 {
                0.0
            } else {
                (10.0 * t - 10.0).exp2()
            }
        }
        EasingStyle::Circular => 1.0 - (1.0 - t * t).sqrt(),
        EasingStyle::Cubic => t * t * t,
        // Rejected by `get_value` before the curve is evaluated.
        EasingStyle::Bezier | EasingStyle::Spring => f64::NAN,
    }
}

/// The standard out-bounce curve.
fn out_bounce(u: f64) -> f64 {
    if u < 4.0 / 11.0 {
        7.5625 * u * u
    } else if u < 8.0 / 11.0 {
        let d = u - 6.0 / 11.0;
        7.5625 * d * d + 0.75
    } else if u < 10.0 / 11.0 {
        let d = u - 9.0 / 11.0;
        7.5625 * d * d + 0.9375
    } else {
        let d = u - 21.0 / 22.0;
        7.5625 * d * d + 0.984375
    }
}

/// Applies an `EasingDirection` to a base curve.
fn apply_direction(style: EasingStyle, direction: EasingDirection, t: f64) -> f64 {
    match direction {
        EasingDirection::In => base_curve(style, t),
        EasingDirection::Out => 1.0 - base_curve(style, 1.0 - t),
        EasingDirection::InOut => {
            if t < 0.5 {
                base_curve(style, 2.0 * t) / 2.0
            } else {
                1.0 - base_curve(style, 2.0 - 2.0 * t) / 2.0
            }
        }
    }
}

/// Evaluates the curve of a style that has one.
fn evaluate(alpha: f32, style: EasingStyle, direction: EasingDirection) -> f64 {
    if alpha.is_nan() {
        return f64::NAN;
    }
    let t = f64::from(alpha.clamp(0.0, 1.0));
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    if style == EasingStyle::Linear {
        return t;
    }
    apply_direction(style, direction, t)
}

/// Evaluates a pose easing curve for a leg progress in `[0, 1]`.
///
/// `PoseEasingDirection::Out` is the forward base curve and `In` is the
/// reversed one, matching the engine's legacy naming. `Constant` steps:
/// `Out` holds the outgoing pose until the next keyframe, `In` takes the
/// incoming pose immediately, and `InOut` steps at the midpoint. The legacy
/// `Cubic` style behaves like `CubicV2` with `In` and `Out` swapped. The
/// result is not clamped, so `Elastic` and `Bounce` may overshoot.
pub fn pose_ease(alpha: f32, style: PoseEasingStyle, direction: PoseEasingDirection) -> f32 {
    if alpha.is_nan() {
        return 0.0;
    }
    let t = f64::from(alpha.clamp(0.0, 1.0));
    match style {
        PoseEasingStyle::Linear => t as f32,
        PoseEasingStyle::Constant => {
            let step = match direction {
                PoseEasingDirection::Out => t >= 1.0,
                PoseEasingDirection::In => true,
                PoseEasingDirection::InOut => t >= 0.5,
            };
            if step { 1.0 } else { 0.0 }
        }
        PoseEasingStyle::Elastic | PoseEasingStyle::CubicV2 | PoseEasingStyle::Bounce => {
            pose_curve(style, direction, t) as f32
        }
        PoseEasingStyle::Cubic => pose_curve(style, swap_direction(direction), t) as f32,
    }
}

/// The base curve of a non-discrete pose style.
fn pose_base_curve(style: PoseEasingStyle, t: f64) -> f64 {
    match style {
        PoseEasingStyle::Linear => t,
        PoseEasingStyle::Elastic => base_curve(EasingStyle::Elastic, t),
        PoseEasingStyle::Cubic | PoseEasingStyle::CubicV2 => t * t * t,
        PoseEasingStyle::Bounce => base_curve(EasingStyle::Bounce, t),
        // Discontinuous; handled by `pose_ease`.
        PoseEasingStyle::Constant => 0.0,
    }
}

/// Applies a pose direction to a base curve, with `Out` as forward.
fn pose_curve(style: PoseEasingStyle, direction: PoseEasingDirection, t: f64) -> f64 {
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    match direction {
        PoseEasingDirection::Out => pose_base_curve(style, t),
        PoseEasingDirection::In => 1.0 - pose_base_curve(style, 1.0 - t),
        PoseEasingDirection::InOut => {
            if t < 0.5 {
                pose_base_curve(style, 2.0 * t) / 2.0
            } else {
                1.0 - pose_base_curve(style, 2.0 - 2.0 * t) / 2.0
            }
        }
    }
}

/// Swaps `In` and `Out`, leaving `InOut` alone.
fn swap_direction(direction: PoseEasingDirection) -> PoseEasingDirection {
    match direction {
        PoseEasingDirection::In => PoseEasingDirection::Out,
        PoseEasingDirection::Out => PoseEasingDirection::In,
        PoseEasingDirection::InOut => PoseEasingDirection::InOut,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() <= 1e-5
    }

    #[test]
    fn endpoints_are_exact_for_every_curve() {
        for style in [
            EasingStyle::Linear,
            EasingStyle::Sine,
            EasingStyle::Back,
            EasingStyle::Quad,
            EasingStyle::Quart,
            EasingStyle::Quint,
            EasingStyle::Bounce,
            EasingStyle::Elastic,
            EasingStyle::Exponential,
            EasingStyle::Circular,
            EasingStyle::Cubic,
        ] {
            for direction in [
                EasingDirection::In,
                EasingDirection::Out,
                EasingDirection::InOut,
            ] {
                assert_eq!(get_value(0.0, style, direction).unwrap(), 0.0);
                assert_eq!(get_value(1.0, style, direction).unwrap(), 1.0);
            }
        }
    }

    #[test]
    fn unsupported_styles_are_rejected() {
        assert!(get_value(0.5, EasingStyle::Bezier, EasingDirection::Out).is_err());
        assert!(get_value(0.5, EasingStyle::Spring, EasingDirection::Out).is_err());
    }

    #[test]
    fn clamping_and_nan() {
        assert_eq!(
            get_value(-0.5, EasingStyle::Quad, EasingDirection::Out).unwrap(),
            0.0
        );
        assert_eq!(
            get_value(1.5, EasingStyle::Quad, EasingDirection::Out).unwrap(),
            1.0
        );
        assert!(
            get_value(f32::NAN, EasingStyle::Quad, EasingDirection::Out)
                .unwrap()
                .is_nan()
        );
        assert_eq!(
            get_value(f32::NEG_INFINITY, EasingStyle::Sine, EasingDirection::InOut).unwrap(),
            0.0
        );
        assert_eq!(
            get_value(f32::INFINITY, EasingStyle::Sine, EasingDirection::InOut).unwrap(),
            1.0
        );
    }

    #[test]
    fn linear_ignores_direction() {
        for direction in [
            EasingDirection::In,
            EasingDirection::Out,
            EasingDirection::InOut,
        ] {
            assert!(close(
                get_value(0.3, EasingStyle::Linear, direction).unwrap(),
                0.3
            ));
        }
    }

    #[test]
    fn elastic_matches_the_canonical_points() {
        assert!(close(
            get_value(0.5, EasingStyle::Elastic, EasingDirection::In).unwrap(),
            -0.022097
        ));
        assert!(close(
            get_value(0.75, EasingStyle::Elastic, EasingDirection::In).unwrap(),
            0.067_650
        ));
    }

    #[test]
    fn pose_directions_are_inverted() {
        // CubicV2 + Out is the forward t^3 curve.
        assert!(close(
            pose_ease(0.5, PoseEasingStyle::CubicV2, PoseEasingDirection::Out),
            0.125
        ));
        // CubicV2 + In is the reversed curve.
        assert!(close(
            pose_ease(0.5, PoseEasingStyle::CubicV2, PoseEasingDirection::In),
            0.875
        ));
        // Legacy Cubic swaps them.
        assert!(close(
            pose_ease(0.5, PoseEasingStyle::Cubic, PoseEasingDirection::Out),
            0.875
        ));
        assert!(close(
            pose_ease(0.5, PoseEasingStyle::Cubic, PoseEasingDirection::In),
            0.125
        ));
    }

    #[test]
    fn constant_steps() {
        assert_eq!(
            pose_ease(0.99, PoseEasingStyle::Constant, PoseEasingDirection::Out),
            0.0
        );
        assert_eq!(
            pose_ease(1.0, PoseEasingStyle::Constant, PoseEasingDirection::Out),
            1.0
        );
        assert_eq!(
            pose_ease(0.1, PoseEasingStyle::Constant, PoseEasingDirection::In),
            1.0
        );
        assert_eq!(
            pose_ease(0.49, PoseEasingStyle::Constant, PoseEasingDirection::InOut),
            0.0
        );
        assert_eq!(
            pose_ease(0.5, PoseEasingStyle::Constant, PoseEasingDirection::InOut),
            1.0
        );
    }
}
