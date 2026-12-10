//! Typed errors for animation loading and track lookup.

use std::error::Error;
use std::fmt;

use crate::sequence::AnimationDataError;
use crate::track::TrackId;

/// A failure in an animation operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnimError {
    /// A `KeyframeSequence` has a non-finite time or pose transform.
    InvalidAnimationData(AnimationDataError),
    /// No track with this id is loaded on the animator.
    UnknownTrack(TrackId),
    /// No keyframe with this name exists on the track.
    UnknownKeyframe(String),
}

impl fmt::Display for AnimError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidAnimationData(error) => write!(f, "invalid animation data: {error}"),
            Self::UnknownTrack(id) => write!(f, "no animation track with id {}", id.0),
            Self::UnknownKeyframe(name) => write!(f, "no keyframe named {name:?}"),
        }
    }
}

impl Error for AnimError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::InvalidAnimationData(error) => Some(error),
            Self::UnknownTrack(_) | Self::UnknownKeyframe(_) => None,
        }
    }
}
