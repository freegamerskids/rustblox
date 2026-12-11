//! Typed failures of the `0x85` physics channel.
//!
//! Every decoder returns a [`PhysicsError`] instead of panicking. Counts are
//! bounded before a buffer grows, every float is checked for finiteness, and
//! a malformed body is reported for that entry rather than closing the
//! session.

use std::fmt;

use rbx_dom::DomError;
use rbx_raknet::error::Error as RakNetError;

use crate::roblox::error::DecodeError;
use crate::roblox::messages::Referent;

/// A malformed, unencodable or inapplicable physics message.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PhysicsError {
    /// The input ended before a field could be read.
    Truncated {
        /// Bytes the field still needed.
        needed: usize,
        /// Bytes that remained.
        remaining: usize,
    },
    /// A declared count exceeded its policy cap.
    LimitExceeded {
        /// The bounded quantity.
        field: &'static str,
        /// The configured cap.
        limit: usize,
    },
    /// A field is structurally invalid; the static string names the rule.
    InvalidField(&'static str),
    /// A field is required by the direction but was absent or null.
    NullReferent {
        /// The field that was null.
        field: &'static str,
    },
    /// A float field was NaN or infinite.
    NonFinite {
        /// The field that was not finite.
        field: &'static str,
    },
    /// A value cannot be represented by the channel's quantisation.
    OutOfRange {
        /// The field that did not fit.
        field: &'static str,
    },
    /// The message starts with an id this decoder does not accept.
    UnexpectedId {
        /// The id the decoder required.
        expected: u8,
        /// The id that was found.
        found: u8,
    },
    /// The target replica has no instance for this referent.
    UnknownReferent {
        /// The unresolved referent.
        referent: Referent,
    },
    /// The replica tree refused the write.
    Dom(DomError),
    /// A nested RakNet decoder error.
    Codec(RakNetError),
}

impl From<RakNetError> for PhysicsError {
    fn from(error: RakNetError) -> Self {
        match error {
            RakNetError::Truncated { needed, remaining } => Self::Truncated { needed, remaining },
            RakNetError::Malformed(rule) => Self::InvalidField(rule),
            RakNetError::LimitExceeded { what, limit } => {
                Self::LimitExceeded { field: what, limit }
            }
            other => Self::Codec(other),
        }
    }
}

impl From<DecodeError> for PhysicsError {
    fn from(error: DecodeError) -> Self {
        match error {
            DecodeError::Truncated { needed, remaining } => Self::Truncated { needed, remaining },
            DecodeError::LimitExceeded { field, limit } => Self::LimitExceeded { field, limit },
            DecodeError::UnexpectedId { expected, found } => Self::UnexpectedId { expected, found },
            DecodeError::InvalidField(rule) => Self::InvalidField(rule),
            DecodeError::TrailingBytes { .. } => Self::InvalidField("physics trailing bytes"),
            other => Self::InvalidField(match other {
                DecodeError::InvalidUtf8 => "physics invalid utf-8",
                DecodeError::Unsupported(_) => "physics unsupported field",
                _ => "physics decode",
            }),
        }
    }
}

impl From<DomError> for PhysicsError {
    fn from(error: DomError) -> Self {
        Self::Dom(error)
    }
}

impl fmt::Display for PhysicsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated { needed, remaining } => write!(
                formatter,
                "truncated physics message: needed {needed} bytes, {remaining} remain"
            ),
            Self::LimitExceeded { field, limit } => {
                write!(formatter, "{field} exceeds the limit of {limit}")
            }
            Self::InvalidField(rule) => write!(formatter, "invalid physics field: {rule}"),
            Self::NullReferent { field } => {
                write!(formatter, "physics {field} must not be a null referent")
            }
            Self::NonFinite { field } => {
                write!(formatter, "physics {field} is not a finite number")
            }
            Self::OutOfRange { field } => {
                write!(formatter, "physics {field} does not fit its quantisation")
            }
            Self::UnexpectedId { expected, found } => write!(
                formatter,
                "expected physics message id 0x{expected:02X}, found 0x{found:02X}"
            ),
            Self::UnknownReferent { referent } => write!(
                formatter,
                "physics referent {}:{} has no replica",
                referent.peer, referent.instance
            ),
            Self::Dom(error) => write!(formatter, "physics replica write failed: {error}"),
            Self::Codec(error) => write!(formatter, "physics codec error: {error}"),
        }
    }
}

impl std::error::Error for PhysicsError {}

/// Policy caps for the physics decoder and encoder.
///
/// The public sources call `65,536` an excessive motor count and otherwise
/// trust the packet's own lengths. The body, history and child caps are
/// rustblox policy so a malformed packet cannot force an unbounded
/// allocation; they are far above what a 20 Hz transform stream carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicsLimits {
    /// Largest number of root bodies in one packet.
    pub max_bodies: usize,
    /// Largest number of motor records in one body.
    pub max_motors: usize,
    /// Largest number of server history frames in one body.
    pub max_history: usize,
    /// Largest number of child bodies in one server body.
    pub max_children: usize,
    /// Largest complete message in bytes, including its id and wrapper.
    pub max_message_bytes: usize,
}

impl PhysicsLimits {
    /// The documented excessive motor count.
    pub const MAX_MOTORS: usize = 65_536;
    /// Default body, history and child caps.
    pub const DEFAULT: Self = Self {
        max_bodies: 65_536,
        max_motors: Self::MAX_MOTORS,
        max_history: 255,
        max_children: 65_536,
        max_message_bytes: 1_048_576,
    };
}

impl Default for PhysicsLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}
