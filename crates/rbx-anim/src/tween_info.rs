//! `TweenInfo`: the immutable settings value used by a tween.
//!
//! The Rust constructor models the Lua argument list: each argument may be
//! omitted (use the default), supplied, or explicitly `nil` (an argument
//! error, see `docs/spec/tween-animation.md` section 4.2).

use std::error::Error;
use std::fmt;

use crate::easing::{EasingDirection, EasingStyle, NoCurveError, get_value};

/// One optional constructor argument.
///
/// `Omitted` selects the documented default, `Value` supplies the argument
/// and `Nil` models an explicitly supplied `nil`, which is an argument error
/// rather than an omitted argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Optional<T> {
    /// The argument was not supplied.
    #[default]
    Omitted,
    /// The argument was explicitly `nil`.
    Nil,
    /// The argument was supplied with this value.
    Value(T),
}

impl<T> From<T> for Optional<T> {
    fn from(value: T) -> Self {
        Self::Value(value)
    }
}

/// The six-argument `TweenInfo.new` call, with omitted-argument support.
///
/// Every field defaults to [`Optional::Omitted`].
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TweenInfoArgs {
    /// `Time`: duration of one leg in seconds.
    pub time: Optional<f32>,
    /// `EasingStyle`.
    pub easing_style: Optional<EasingStyle>,
    /// `EasingDirection`.
    pub easing_direction: Optional<EasingDirection>,
    /// `RepeatCount`: additional cycles after the first.
    pub repeat_count: Optional<f64>,
    /// `Reverses`: whether each cycle contains a reverse leg.
    pub reverses: Optional<bool>,
    /// `DelayTime`: delay before the first leg, in seconds.
    pub delay_time: Optional<f32>,
}

/// A `TweenInfo` construction failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TweenInfoError {
    /// `Bezier` and `Spring` have no TweenService curve.
    UnsupportedEasingStyle(EasingStyle),
    /// An explicitly supplied `nil` argument.
    ExplicitNil {
        /// The argument name.
        field: &'static str,
    },
    /// A numeric argument was `NaN`.
    NotANumber {
        /// The argument name.
        field: &'static str,
    },
}

impl From<NoCurveError> for TweenInfoError {
    fn from(error: NoCurveError) -> Self {
        Self::UnsupportedEasingStyle(error.style)
    }
}

impl fmt::Display for TweenInfoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedEasingStyle(style) => {
                write!(f, "easing style {style:?} has no TweenService curve")
            }
            Self::ExplicitNil { field } => write!(f, "argument {field} must not be nil"),
            Self::NotANumber { field } => write!(f, "argument {field} must not be NaN"),
        }
    }
}

impl Error for TweenInfoError {}

/// The immutable settings of a tween.
///
/// The fields are read-only; construct a value through [`TweenInfo::new`],
/// [`TweenInfo::from_parts`] or [`TweenInfo::from_args`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TweenInfo {
    time: f32,
    easing_style: EasingStyle,
    easing_direction: EasingDirection,
    repeat_count: i32,
    reverses: bool,
    delay_time: f32,
}

impl TweenInfo {
    /// The default `Time`: `1` second.
    pub const DEFAULT_TIME: f32 = 1.0;
    /// The default `EasingStyle`: `Quad`.
    pub const DEFAULT_EASING_STYLE: EasingStyle = EasingStyle::Quad;
    /// The default `EasingDirection`: `Out`.
    pub const DEFAULT_EASING_DIRECTION: EasingDirection = EasingDirection::Out;
    /// The default `RepeatCount`: `0`.
    pub const DEFAULT_REPEAT_COUNT: i32 = 0;
    /// The default `Reverses`: `false`.
    pub const DEFAULT_REVERSES: bool = false;
    /// The default `DelayTime`: `0` seconds.
    pub const DEFAULT_DELAY_TIME: f32 = 0.0;

    /// The default `TweenInfo`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds a `TweenInfo` from all six arguments.
    ///
    /// # Errors
    ///
    /// Returns [`TweenInfoError::UnsupportedEasingStyle`] for `Bezier` and
    /// `Spring`, and [`TweenInfoError::NotANumber`] when `time` or
    /// `delay_time` is `NaN`.
    pub fn from_parts(
        time: f32,
        easing_style: EasingStyle,
        easing_direction: EasingDirection,
        repeat_count: f64,
        reverses: bool,
        delay_time: f32,
    ) -> Result<Self, TweenInfoError> {
        Self::from_args(TweenInfoArgs {
            time: time.into(),
            easing_style: easing_style.into(),
            easing_direction: easing_direction.into(),
            repeat_count: repeat_count.into(),
            reverses: reverses.into(),
            delay_time: delay_time.into(),
        })
    }

    /// Builds a `TweenInfo` from the optional argument list.
    ///
    /// Omitted arguments take their defaults. Explicit `nil` is an argument
    /// error. `repeat_count` is truncated toward zero and saturated into the
    /// signed 32-bit range; `NaN` becomes zero and any negative result means
    /// indefinite repetition. Negative `time` and `delay_time` clamp to zero;
    /// `NaN` is rejected and positive infinity is accepted.
    ///
    /// # Errors
    ///
    /// See [`TweenInfo::from_parts`] plus
    /// [`TweenInfoError::ExplicitNil`] for an explicitly supplied `nil`.
    pub fn from_args(args: TweenInfoArgs) -> Result<Self, TweenInfoError> {
        let time = resolve_number(args.time, Self::DEFAULT_TIME, "Time")?;
        let delay_time = resolve_number(args.delay_time, Self::DEFAULT_DELAY_TIME, "DelayTime")?;
        let easing_style = match args.easing_style {
            Optional::Omitted => Self::DEFAULT_EASING_STYLE,
            Optional::Nil => {
                return Err(TweenInfoError::ExplicitNil {
                    field: "EasingStyle",
                });
            }
            Optional::Value(style) => {
                if !style.has_curve() {
                    return Err(TweenInfoError::UnsupportedEasingStyle(style));
                }
                style
            }
        };
        let easing_direction = match args.easing_direction {
            Optional::Omitted => Self::DEFAULT_EASING_DIRECTION,
            Optional::Nil => {
                return Err(TweenInfoError::ExplicitNil {
                    field: "EasingDirection",
                });
            }
            Optional::Value(direction) => direction,
        };
        let repeat_count = match args.repeat_count {
            Optional::Omitted => Self::DEFAULT_REPEAT_COUNT,
            Optional::Nil => {
                return Err(TweenInfoError::ExplicitNil {
                    field: "RepeatCount",
                });
            }
            Optional::Value(value) => repeat_count_to_i32(value),
        };
        let reverses = match args.reverses {
            Optional::Omitted => Self::DEFAULT_REVERSES,
            Optional::Nil => {
                return Err(TweenInfoError::ExplicitNil { field: "Reverses" });
            }
            Optional::Value(value) => value,
        };
        Ok(Self {
            time,
            easing_style,
            easing_direction,
            repeat_count,
            reverses,
            delay_time,
        })
    }

    /// The duration of one leg in seconds.
    pub const fn time(self) -> f32 {
        self.time
    }

    /// The eased style.
    pub const fn easing_style(self) -> EasingStyle {
        self.easing_style
    }

    /// The easing direction.
    pub const fn easing_direction(self) -> EasingDirection {
        self.easing_direction
    }

    /// The signed 32-bit repeat count. A negative value means indefinite
    /// repetition.
    pub const fn repeat_count(self) -> i32 {
        self.repeat_count
    }

    /// Whether each cycle contains a reverse leg.
    pub const fn reverses(self) -> bool {
        self.reverses
    }

    /// The delay before the first leg, in seconds.
    pub const fn delay_time(self) -> f32 {
        self.delay_time
    }

    /// Whether the tween repeats forever.
    pub const fn is_indefinite(self) -> bool {
        self.repeat_count < 0
    }

    /// The total duration of a finite tween in seconds, or `None` when the
    /// repeat count is negative.
    ///
    /// The time of one cycle is `Time` for a non-reversing tween and `2 *
    /// Time` for a reversing one.
    pub fn total_duration(self) -> Option<f64> {
        if self.repeat_count < 0 {
            return None;
        }
        let cycles = f64::from(self.repeat_count.saturating_add(1));
        let legs = if self.reverses { 2.0 } else { 1.0 };
        Some(f64::from(self.time) * cycles * legs)
    }

    /// `TweenService:GetValueFromTweenInfo(tweenInfo, alpha)`: evaluates the
    /// easing curve, ignoring the other four fields.
    ///
    /// # Errors
    ///
    /// The style is validated at construction, so this call cannot fail for a
    /// successfully constructed value; the result is kept for symmetry with
    /// [`get_value`].
    pub fn get_value(self, alpha: f32) -> Result<f32, NoCurveError> {
        get_value(alpha, self.easing_style, self.easing_direction)
    }
}

impl Default for TweenInfo {
    fn default() -> Self {
        Self {
            time: Self::DEFAULT_TIME,
            easing_style: Self::DEFAULT_EASING_STYLE,
            easing_direction: Self::DEFAULT_EASING_DIRECTION,
            repeat_count: Self::DEFAULT_REPEAT_COUNT,
            reverses: Self::DEFAULT_REVERSES,
            delay_time: Self::DEFAULT_DELAY_TIME,
        }
    }
}

/// Resolves an optional `f32` argument, rejecting `NaN` and clamping
/// negatives to zero.
fn resolve_number(
    argument: Optional<f32>,
    default: f32,
    field: &'static str,
) -> Result<f32, TweenInfoError> {
    match argument {
        Optional::Omitted => Ok(default),
        Optional::Nil => Err(TweenInfoError::ExplicitNil { field }),
        Optional::Value(value) => {
            if value.is_nan() {
                Err(TweenInfoError::NotANumber { field })
            } else {
                Ok(value.max(0.0))
            }
        }
    }
}

/// Truncates toward zero and saturates into `i32`; `NaN` becomes zero.
fn repeat_count_to_i32(value: f64) -> i32 {
    if value.is_nan() {
        0
    } else {
        value.trunc() as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeat_count_conversion() {
        assert_eq!(repeat_count_to_i32(1.9), 1);
        assert_eq!(repeat_count_to_i32(-1.9), -1);
        assert_eq!(repeat_count_to_i32(f64::NAN), 0);
        assert_eq!(repeat_count_to_i32(f64::INFINITY), i32::MAX);
        assert_eq!(repeat_count_to_i32(f64::NEG_INFINITY), i32::MIN);
        assert_eq!(repeat_count_to_i32(1e30), i32::MAX);
        assert_eq!(repeat_count_to_i32(-1e30), i32::MIN);
    }

    #[test]
    fn defaults() {
        let info = TweenInfo::new();
        assert_eq!(info.time(), 1.0);
        assert_eq!(info.easing_style(), EasingStyle::Quad);
        assert_eq!(info.easing_direction(), EasingDirection::Out);
        assert_eq!(info.repeat_count(), 0);
        assert!(!info.reverses());
        assert_eq!(info.delay_time(), 0.0);
    }

    #[test]
    fn explicit_nil_is_an_error() {
        let args = TweenInfoArgs {
            time: Optional::Nil,
            ..TweenInfoArgs::default()
        };
        assert_eq!(
            TweenInfo::from_args(args),
            Err(TweenInfoError::ExplicitNil { field: "Time" })
        );
    }

    #[test]
    fn unsupported_styles_are_rejected() {
        for style in [EasingStyle::Bezier, EasingStyle::Spring] {
            assert_eq!(
                TweenInfo::from_parts(1.0, style, EasingDirection::Out, 0.0, false, 0.0),
                Err(TweenInfoError::UnsupportedEasingStyle(style))
            );
        }
    }

    #[test]
    fn negative_times_clamp_and_nan_is_rejected() {
        let info = TweenInfo::from_parts(
            -2.0,
            EasingStyle::Linear,
            EasingDirection::In,
            0.0,
            false,
            -1.0,
        )
        .unwrap();
        assert_eq!(info.time(), 0.0);
        assert_eq!(info.delay_time(), 0.0);
        assert!(matches!(
            TweenInfo::from_parts(
                f32::NAN,
                EasingStyle::Linear,
                EasingDirection::In,
                0.0,
                false,
                0.0
            ),
            Err(TweenInfoError::NotANumber { .. })
        ));
    }

    #[test]
    fn total_duration_counts_reverse_legs() {
        let forward = TweenInfo::from_parts(
            1.0,
            EasingStyle::Linear,
            EasingDirection::In,
            1.0,
            false,
            0.0,
        )
        .unwrap();
        assert_eq!(forward.total_duration(), Some(2.0));
        let reversing = TweenInfo::from_parts(
            1.0,
            EasingStyle::Linear,
            EasingDirection::In,
            1.0,
            true,
            0.0,
        )
        .unwrap();
        assert_eq!(reversing.total_duration(), Some(4.0));
        let indefinite = TweenInfo::from_parts(
            1.0,
            EasingStyle::Linear,
            EasingDirection::In,
            -1.0,
            false,
            0.0,
        )
        .unwrap();
        assert_eq!(indefinite.total_duration(), None);
    }
}
