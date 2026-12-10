use std::error::Error;
use std::fmt;

use crate::Color3;

/// The maximum number of keypoints a number or color sequence can hold.
const MAX_KEYPOINTS: usize = 20;

/// A closed range of 32-bit floats.
///
/// The range is ordered: `min` is less than or equal to `max`. The
/// single-value constructor produces a range whose endpoints are equal.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct NumberRange {
    min: f32,
    max: f32,
}

impl NumberRange {
    /// Builds a range whose minimum and maximum are both `value`.
    ///
    /// This constructor cannot fail; passing NaN stores NaN in both
    /// endpoints.
    pub const fn new(value: f32) -> Self {
        Self {
            min: value,
            max: value,
        }
    }

    /// Builds a range from a minimum and a maximum.
    ///
    /// Fails when `min` is greater than `max` or either endpoint is NaN,
    /// because neither case describes an ordered range.
    pub fn try_new(min: f32, max: f32) -> Result<Self, NumberRangeError> {
        if min <= max {
            Ok(Self { min, max })
        } else {
            Err(NumberRangeError::InvalidOrder)
        }
    }

    /// The lower endpoint.
    pub const fn min(self) -> f32 {
        self.min
    }

    /// The upper endpoint.
    pub const fn max(self) -> f32 {
        self.max
    }
}

/// Why [`NumberRange::try_new`] rejected its endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumberRangeError {
    /// The minimum was greater than the maximum, or an endpoint was NaN.
    InvalidOrder,
}

impl fmt::Display for NumberRangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidOrder => {
                f.write_str("NumberRange minimum must be less than or equal to maximum")
            }
        }
    }
}

impl Error for NumberRangeError {}

/// A time, value and envelope sample in a [`NumberSequence`].
///
/// Times run from `0.0` at the start of the sequence to `1.0` at the end.
/// The envelope is the amount of random variation applied to the value at
/// runtime; it is always non-negative.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NumberSequenceKeypoint {
    time: f32,
    value: f32,
    envelope: f32,
}

impl NumberSequenceKeypoint {
    /// Builds a keypoint with no envelope.
    pub const fn new(time: f32, value: f32) -> Self {
        Self {
            time,
            value,
            envelope: 0.0,
        }
    }

    /// Builds a keypoint with an explicit envelope.
    ///
    /// Fails unless the envelope is non-negative (NaN is rejected). The time
    /// is stored as given; ordering and endpoint rules are enforced when the
    /// keypoint is placed in a sequence.
    pub fn new_with_envelope(time: f32, value: f32, envelope: f32) -> Result<Self, SequenceError> {
        if envelope >= 0.0 {
            Ok(Self {
                time,
                value,
                envelope,
            })
        } else {
            Err(SequenceError::InvalidEnvelope)
        }
    }

    /// The relative time of this keypoint.
    pub const fn time(self) -> f32 {
        self.time
    }

    /// The base value of this keypoint.
    pub const fn value(self) -> f32 {
        self.value
    }

    /// The random variation allowed around [`Self::value`].
    pub const fn envelope(self) -> f32 {
        self.envelope
    }
}

/// A series of numeric values from time `0.0` to `1.0`.
///
/// Values are linearly interpolated between consecutive keypoints. Each
/// keypoint may also carry an envelope, which is interpolated the same way
/// and describes random variation around the interpolated value.
#[derive(Debug, Clone, PartialEq)]
pub struct NumberSequence {
    keypoints: Vec<NumberSequenceKeypoint>,
}

impl NumberSequence {
    /// Builds a sequence whose value is `value` at every time.
    pub fn constant(value: f32) -> Self {
        Self {
            keypoints: vec![
                NumberSequenceKeypoint::new(0.0, value),
                NumberSequenceKeypoint::new(1.0, value),
            ],
        }
    }

    /// Builds a sequence that moves linearly from `start` to `end`.
    pub fn linear(start: f32, end: f32) -> Self {
        Self {
            keypoints: vec![
                NumberSequenceKeypoint::new(0.0, start),
                NumberSequenceKeypoint::new(1.0, end),
            ],
        }
    }

    /// Builds a sequence from keypoints that are already ordered.
    ///
    /// The keypoints are kept exactly as supplied; they are not sorted,
    /// coalesced or otherwise rewritten. Validation requires between 2 and
    /// 20 keypoints, a first time of exactly `0.0`, a last time of exactly
    /// `1.0`, and non-descending times in between.
    pub fn from_keypoints(keypoints: Vec<NumberSequenceKeypoint>) -> Result<Self, SequenceError> {
        validate_keypoints(&keypoints)?;
        Ok(Self { keypoints })
    }

    /// The sequence's keypoints, in order.
    pub fn keypoints(&self) -> &[NumberSequenceKeypoint] {
        &self.keypoints
    }
}

/// A time and color sample in a [`ColorSequence`].
///
/// The color's channels are constrained to `0.0..=1.0`, so a keypoint can
/// never hold an out-of-gamut or HDR color.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColorSequenceKeypoint {
    time: f32,
    value: Color3,
}

impl ColorSequenceKeypoint {
    /// Builds a keypoint at `time` holding `color`.
    ///
    /// Fails with [`SequenceError::ColorOutOfRange`] when any color channel is
    /// outside `0.0..=1.0` (NaN included). The time is stored as given;
    /// ordering and endpoint rules are enforced when the keypoint is placed in
    /// a sequence.
    pub fn new(time: f32, color: Color3) -> Result<Self, SequenceError> {
        if color_in_gamut(color) {
            Ok(Self { time, value: color })
        } else {
            Err(SequenceError::ColorOutOfRange)
        }
    }

    /// The relative time of this keypoint.
    pub const fn time(self) -> f32 {
        self.time
    }

    /// The color of this keypoint.
    pub const fn value(self) -> Color3 {
        self.value
    }
}

/// A gradient of colors from time `0.0` to `1.0`.
///
/// Colors are linearly interpolated in RGB space between consecutive
/// keypoints.
#[derive(Debug, Clone, PartialEq)]
pub struct ColorSequence {
    keypoints: Vec<ColorSequenceKeypoint>,
}

impl ColorSequence {
    /// Builds a sequence that is `color` at every time.
    ///
    /// Fails when any channel of `color` is outside `0.0..=1.0`.
    pub fn constant(color: Color3) -> Result<Self, SequenceError> {
        Ok(Self {
            keypoints: vec![
                ColorSequenceKeypoint::new(0.0, color)?,
                ColorSequenceKeypoint::new(1.0, color)?,
            ],
        })
    }

    /// Builds a sequence that moves linearly from `start` to `end`.
    ///
    /// Fails when any channel of either color is outside `0.0..=1.0`.
    pub fn linear(start: Color3, end: Color3) -> Result<Self, SequenceError> {
        Ok(Self {
            keypoints: vec![
                ColorSequenceKeypoint::new(0.0, start)?,
                ColorSequenceKeypoint::new(1.0, end)?,
            ],
        })
    }

    /// Builds a sequence from keypoints that are already ordered.
    ///
    /// The keypoints are kept exactly as supplied. The same count, endpoint
    /// and non-descending time rules as [`NumberSequence::from_keypoints`]
    /// apply; color range is already guaranteed by
    /// [`ColorSequenceKeypoint::new`].
    pub fn from_keypoints(keypoints: Vec<ColorSequenceKeypoint>) -> Result<Self, SequenceError> {
        validate_keypoints(&keypoints)?;
        Ok(Self { keypoints })
    }

    /// The sequence's keypoints, in order.
    pub fn keypoints(&self) -> &[ColorSequenceKeypoint] {
        &self.keypoints
    }
}

/// Why a keypoint or sequence constructor rejected its inputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SequenceError {
    /// Fewer than two keypoints were supplied.
    TooFewKeypoints,
    /// More than twenty keypoints were supplied.
    TooManyKeypoints,
    /// The first keypoint's time was not exactly `0.0`.
    FirstTimeNotZero,
    /// The last keypoint's time was not exactly `1.0`.
    LastTimeNotOne,
    /// Two consecutive keypoints went backwards in time, or a time was NaN.
    TimesNotNonDescending,
    /// A color channel was outside `0.0..=1.0` (or NaN).
    ColorOutOfRange,
    /// An envelope was negative or NaN.
    InvalidEnvelope,
}

impl fmt::Display for SequenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooFewKeypoints => f.write_str("a sequence needs at least two keypoints"),
            Self::TooManyKeypoints => f.write_str("a sequence can hold at most twenty keypoints"),
            Self::FirstTimeNotZero => f.write_str("the first keypoint time must be 0"),
            Self::LastTimeNotOne => f.write_str("the last keypoint time must be 1"),
            Self::TimesNotNonDescending => {
                f.write_str("keypoint times must be non-descending and never NaN")
            }
            Self::ColorOutOfRange => f.write_str("color channels must be between 0 and 1"),
            Self::InvalidEnvelope => f.write_str("the envelope must be a non-negative number"),
        }
    }
}

impl Error for SequenceError {}

/// Private view of a keypoint that exposes just what ordering validation
/// needs, so both sequence kinds share one validation routine.
trait HasTime {
    fn time(&self) -> f32;
}

impl HasTime for NumberSequenceKeypoint {
    fn time(&self) -> f32 {
        self.time
    }
}

impl HasTime for ColorSequenceKeypoint {
    fn time(&self) -> f32 {
        self.time
    }
}

fn validate_keypoints<K: HasTime>(keypoints: &[K]) -> Result<(), SequenceError> {
    if keypoints.len() < 2 {
        return Err(SequenceError::TooFewKeypoints);
    }
    if keypoints.len() > MAX_KEYPOINTS {
        return Err(SequenceError::TooManyKeypoints);
    }
    if keypoints.first().map(|keypoint| keypoint.time()) != Some(0.0) {
        return Err(SequenceError::FirstTimeNotZero);
    }
    if keypoints.last().map(|keypoint| keypoint.time()) != Some(1.0) {
        return Err(SequenceError::LastTimeNotOne);
    }
    if keypoints.windows(2).any(|pair| {
        !matches!(
            pair[0].time().partial_cmp(&pair[1].time()),
            Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
        )
    }) {
        return Err(SequenceError::TimesNotNonDescending);
    }
    Ok(())
}

fn color_in_gamut(color: Color3) -> bool {
    [color.r, color.g, color.b]
        .iter()
        .all(|channel| (0.0..=1.0).contains(channel))
}

#[cfg(test)]
mod tests {
    use super::{
        ColorSequence, ColorSequenceKeypoint, NumberRange, NumberRangeError, NumberSequence,
        NumberSequenceKeypoint, SequenceError,
    };
    use crate::Color3;

    #[test]
    fn number_range_single_value() {
        let range = NumberRange::new(5.0);
        assert_eq!(range.min(), 5.0);
        assert_eq!(range.max(), 5.0);
    }

    #[test]
    fn number_range_ordered_pair() {
        let range = NumberRange::try_new(1.0, 3.0).unwrap();
        assert_eq!(range.min(), 1.0);
        assert_eq!(range.max(), 3.0);
        let equal = NumberRange::try_new(2.0, 2.0).unwrap();
        assert_eq!(equal.min(), equal.max());
    }

    #[test]
    fn number_range_rejects_unsorted_and_nan() {
        assert_eq!(
            NumberRange::try_new(3.0, 1.0),
            Err(NumberRangeError::InvalidOrder)
        );
        assert_eq!(
            NumberRange::try_new(f32::NAN, 1.0),
            Err(NumberRangeError::InvalidOrder)
        );
        assert_eq!(
            NumberRange::try_new(1.0, f32::NAN),
            Err(NumberRangeError::InvalidOrder)
        );
    }

    #[test]
    fn number_keypoint_defaults_to_zero_envelope() {
        let keypoint = NumberSequenceKeypoint::new(0.5, 2.0);
        assert_eq!(keypoint.time(), 0.5);
        assert_eq!(keypoint.value(), 2.0);
        assert_eq!(keypoint.envelope(), 0.0);
    }

    #[test]
    fn number_keypoint_validates_envelope() {
        let keypoint = NumberSequenceKeypoint::new_with_envelope(0.5, 2.0, 0.25).unwrap();
        assert_eq!(keypoint.envelope(), 0.25);
        assert_eq!(
            NumberSequenceKeypoint::new_with_envelope(0.5, 2.0, -0.1),
            Err(SequenceError::InvalidEnvelope)
        );
        assert_eq!(
            NumberSequenceKeypoint::new_with_envelope(0.5, 2.0, f32::NAN),
            Err(SequenceError::InvalidEnvelope)
        );
        let infinite = NumberSequenceKeypoint::new_with_envelope(0.5, 2.0, f32::INFINITY).unwrap();
        assert_eq!(infinite.envelope(), f32::INFINITY);
    }

    #[test]
    fn number_sequence_constant_has_two_keypoints() {
        let sequence = NumberSequence::constant(3.0);
        let keypoints = sequence.keypoints();
        assert_eq!(keypoints.len(), 2);
        assert_eq!(keypoints[0].time(), 0.0);
        assert_eq!(keypoints[0].value(), 3.0);
        assert_eq!(keypoints[1].time(), 1.0);
        assert_eq!(keypoints[1].value(), 3.0);
    }

    #[test]
    fn number_sequence_linear_maps_endpoints() {
        let sequence = NumberSequence::linear(0.0, 1.0);
        let keypoints = sequence.keypoints();
        assert_eq!(keypoints[0].value(), 0.0);
        assert_eq!(keypoints[1].value(), 1.0);
    }

    #[test]
    fn number_sequence_keeps_supplied_keypoints() {
        let keypoints = vec![
            NumberSequenceKeypoint::new(0.0, 0.0),
            NumberSequenceKeypoint::new_with_envelope(0.5, 0.5, 0.25).unwrap(),
            NumberSequenceKeypoint::new(1.0, 1.0),
        ];
        let sequence = NumberSequence::from_keypoints(keypoints.clone()).unwrap();
        assert_eq!(sequence.keypoints(), keypoints.as_slice());
    }

    #[test]
    fn number_sequence_allows_duplicate_times() {
        let keypoints = vec![
            NumberSequenceKeypoint::new(0.0, 0.0),
            NumberSequenceKeypoint::new(0.5, 0.0),
            NumberSequenceKeypoint::new(0.5, 1.0),
            NumberSequenceKeypoint::new(1.0, 1.0),
        ];
        assert!(NumberSequence::from_keypoints(keypoints).is_ok());
    }

    #[test]
    fn number_sequence_rejects_bad_structure() {
        assert_eq!(
            NumberSequence::from_keypoints(vec![]),
            Err(SequenceError::TooFewKeypoints)
        );
        assert_eq!(
            NumberSequence::from_keypoints(vec![NumberSequenceKeypoint::new(0.0, 0.0)]),
            Err(SequenceError::TooFewKeypoints)
        );

        let mut twenty_one = (0..=20)
            .map(|index| NumberSequenceKeypoint::new(index as f32 / 20.0, 0.0))
            .collect::<Vec<_>>();
        assert_eq!(
            NumberSequence::from_keypoints(twenty_one.clone()),
            Err(SequenceError::TooManyKeypoints)
        );
        twenty_one.pop();
        twenty_one[19] = NumberSequenceKeypoint::new(1.0, 0.0);
        assert!(NumberSequence::from_keypoints(twenty_one).is_ok());

        assert_eq!(
            NumberSequence::from_keypoints(vec![
                NumberSequenceKeypoint::new(0.1, 0.0),
                NumberSequenceKeypoint::new(1.0, 0.0),
            ]),
            Err(SequenceError::FirstTimeNotZero)
        );
        assert_eq!(
            NumberSequence::from_keypoints(vec![
                NumberSequenceKeypoint::new(0.0, 0.0),
                NumberSequenceKeypoint::new(0.9, 0.0),
            ]),
            Err(SequenceError::LastTimeNotOne)
        );
        assert_eq!(
            NumberSequence::from_keypoints(vec![
                NumberSequenceKeypoint::new(0.0, 0.0),
                NumberSequenceKeypoint::new(0.6, 0.0),
                NumberSequenceKeypoint::new(0.5, 0.0),
                NumberSequenceKeypoint::new(1.0, 0.0),
            ]),
            Err(SequenceError::TimesNotNonDescending)
        );
        assert_eq!(
            NumberSequence::from_keypoints(vec![
                NumberSequenceKeypoint::new(0.0, 0.0),
                NumberSequenceKeypoint::new(f32::NAN, 0.0),
                NumberSequenceKeypoint::new(1.0, 0.0),
            ]),
            Err(SequenceError::TimesNotNonDescending)
        );
    }

    #[test]
    fn color_keypoint_rejects_out_of_gamut_colors() {
        let red = Color3::new(1.0, 0.0, 0.0);
        let keypoint = ColorSequenceKeypoint::new(0.5, red).unwrap();
        assert_eq!(keypoint.time(), 0.5);
        assert_eq!(keypoint.value(), red);
        for bad in [
            Color3::new(1.5, 0.0, 0.0),
            Color3::new(0.0, -0.1, 0.0),
            Color3::new(0.0, 0.0, f32::NAN),
        ] {
            assert_eq!(
                ColorSequenceKeypoint::new(0.0, bad),
                Err(SequenceError::ColorOutOfRange)
            );
        }
    }

    #[test]
    fn color_sequence_constant_and_linear() {
        let cyan = Color3::new(0.0, 0.75, 0.75);
        let constant = ColorSequence::constant(cyan).unwrap();
        assert_eq!(constant.keypoints().len(), 2);
        assert_eq!(constant.keypoints()[0].time(), 0.0);
        assert_eq!(constant.keypoints()[0].value(), cyan);
        assert_eq!(constant.keypoints()[1].time(), 1.0);
        assert_eq!(constant.keypoints()[1].value(), cyan);

        let black = Color3::new(0.0, 0.0, 0.0);
        let white = Color3::new(1.0, 1.0, 1.0);
        let linear = ColorSequence::linear(black, white).unwrap();
        assert_eq!(linear.keypoints()[0].value(), black);
        assert_eq!(linear.keypoints()[1].value(), white);
    }

    #[test]
    fn color_sequence_rejects_out_of_gamut_endpoints() {
        let red = Color3::new(1.0, 0.0, 0.0);
        let hdr = Color3::new(2.0, 0.0, 0.0);
        assert_eq!(
            ColorSequence::constant(hdr),
            Err(SequenceError::ColorOutOfRange)
        );
        assert_eq!(
            ColorSequence::linear(red, hdr),
            Err(SequenceError::ColorOutOfRange)
        );
    }

    #[test]
    fn color_sequence_keeps_supplied_keypoints() {
        let keypoints = vec![
            ColorSequenceKeypoint::new(0.0, Color3::new(1.0, 0.0, 0.0)).unwrap(),
            ColorSequenceKeypoint::new(0.5, Color3::new(0.0, 0.74, 0.78)).unwrap(),
            ColorSequenceKeypoint::new(1.0, Color3::new(0.75, 0.0, 1.0)).unwrap(),
        ];
        let sequence = ColorSequence::from_keypoints(keypoints.clone()).unwrap();
        assert_eq!(sequence.keypoints(), keypoints.as_slice());
    }

    #[test]
    fn color_sequence_rejects_bad_structure() {
        let keypoint =
            |time: f32| ColorSequenceKeypoint::new(time, Color3::new(0.0, 0.0, 0.0)).unwrap();
        assert_eq!(
            ColorSequence::from_keypoints(vec![keypoint(0.0)]),
            Err(SequenceError::TooFewKeypoints)
        );
        assert_eq!(
            ColorSequence::from_keypoints(vec![keypoint(0.0), keypoint(0.9)]),
            Err(SequenceError::LastTimeNotOne)
        );
        assert_eq!(
            ColorSequence::from_keypoints(vec![keypoint(0.2), keypoint(1.0)]),
            Err(SequenceError::FirstTimeNotZero)
        );
        assert_eq!(
            ColorSequence::from_keypoints(vec![
                keypoint(0.0),
                keypoint(0.75),
                keypoint(0.5),
                keypoint(1.0)
            ]),
            Err(SequenceError::TimesNotNonDescending)
        );
    }

    #[test]
    fn sequences_compare_by_exact_keypoint_values() {
        let left = NumberSequence::from_keypoints(vec![
            NumberSequenceKeypoint::new(0.0, 0.0),
            NumberSequenceKeypoint::new(1.0, 1.0),
        ])
        .unwrap();
        let same = NumberSequence::linear(0.0, 1.0);
        assert_eq!(left, same);

        let with_envelope = NumberSequence::from_keypoints(vec![
            NumberSequenceKeypoint::new_with_envelope(0.0, 0.0, 0.25).unwrap(),
            NumberSequenceKeypoint::new(1.0, 1.0),
        ])
        .unwrap();
        assert_ne!(left, with_envelope);
    }
}
