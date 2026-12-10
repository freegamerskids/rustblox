//! Typed validation errors shared by the tween surfaces.

use std::error::Error;
use std::fmt;

use crate::value::PropertyKind;

/// A validation or lookup failure in a tween operation.
///
/// The crate never panics on bad input: a rejected `Create`, `Play` or channel
/// construction leaves the previous state in place and returns one of these
/// variants. Hosts turn them into script errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TweenError {
    /// The property type is not tweenable, even when the goal value has the
    /// matching type.
    UnsupportedType(PropertyKind),
    /// The goal value's type does not match the property's declared type.
    TypeMismatch {
        /// The property's declared value type.
        expected: PropertyKind,
        /// The supplied goal value's type.
        given: PropertyKind,
    },
    /// A channel's property could not be read from the target at `Play`.
    MissingProperty(String),
    /// No tween with this id is registered.
    UnknownTween(u64),
}

impl fmt::Display for TweenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedType(kind) => {
                write!(f, "property type {kind:?} cannot be tweened")
            }
            Self::TypeMismatch { expected, given } => write!(
                f,
                "goal value type {given:?} does not match property type {expected:?}"
            ),
            Self::MissingProperty(property) => {
                write!(f, "property {property:?} could not be read from the target")
            }
            Self::UnknownTween(id) => write!(f, "no tween with id {id}"),
        }
    }
}

impl Error for TweenError {}
