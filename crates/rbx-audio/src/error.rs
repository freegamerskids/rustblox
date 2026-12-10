//! Typed validation errors shared by the audio surfaces.

use std::error::Error;
use std::fmt;

/// A validation failure in an audio property or operation.
///
/// Property writes in this crate are plain Rust setters that either clamp or
/// reject their input. A rejected write leaves the previous value in place;
/// the error is returned to the caller so the host can turn it into a script
/// error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioError {
    /// A volume outside its documented range was written.
    VolumeOutOfRange,
    /// A NaN was written to a numeric property that cannot store one.
    NotANumber,
    /// A playback speed outside `0..=20` was written.
    PlaybackSpeedOutOfRange,
    /// A range whose minimum is greater than its maximum was assigned.
    InvalidRange,
    /// A curve key is outside its documented domain (distance below zero,
    /// angle outside `0..=180`).
    CurveKeyOutOfRange,
    /// A curve value is outside `0..=1`.
    CurveValueOutOfRange,
    /// A curve holds more than [`crate::curve::MAX_CURVE_POINTS`] points.
    CurveTooLarge,
    /// A curve contains a key that is not strictly ordered (a duplicate).
    DuplicateCurveKey,
    /// A wire names a pin the endpoint does not have, or an endpoint that
    /// cannot be wired.
    InvalidPin,
    /// An operation would make a node its own ancestor.
    ParentCycle,
    /// A gate or compressor parameter is outside its documented range.
    ParameterOutOfRange,
    /// A sample buffer's channel count does not match the requested layout.
    ChannelMismatch,
}

impl fmt::Display for AudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::VolumeOutOfRange => "volume is outside its documented range",
            Self::NotANumber => "value must not be NaN",
            Self::PlaybackSpeedOutOfRange => "playback speed is outside 0..20",
            Self::InvalidRange => "range minimum must not exceed its maximum",
            Self::CurveKeyOutOfRange => "curve key is outside its documented domain",
            Self::CurveValueOutOfRange => "curve value is outside 0..1",
            Self::CurveTooLarge => "curve has more than the maximum number of points",
            Self::DuplicateCurveKey => "curve keys must be unique",
            Self::InvalidPin => "pin name does not exist on the endpoint",
            Self::ParentCycle => "parenting would create a cycle",
            Self::ParameterOutOfRange => "parameter is outside its documented range",
            Self::ChannelMismatch => "sample buffer channel count does not match the layout",
        })
    }
}

impl Error for AudioError {}

/// Shorthand for a validation result.
pub type AudioResult<T> = Result<T, AudioError>;

/// Clamps a finite value into `min..=max`; NaN is rejected.
pub(crate) fn clamp_checked(value: f32, min: f32, max: f32) -> AudioResult<f32> {
    if value.is_nan() {
        Err(AudioError::NotANumber)
    } else {
        Ok(value.clamp(min, max))
    }
}
