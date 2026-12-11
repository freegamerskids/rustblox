//! Typed failures of the specialised visual and network-state channel.

use std::fmt;

use rbx_dom::DomError;

use crate::roblox::join::JoinError;
use crate::roblox::messages::Referent;

/// A malformed or unencodable specialised property update.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum VisualError {
    /// The property value body failed to encode or decode.
    Join(JoinError),
    /// The replica tree refused the write.
    Dom(DomError),
    /// The schema has no global index for the property.
    MissingProperty {
        /// The class that was addressed.
        class: String,
        /// The property name.
        property: &'static str,
    },
    /// The addressed global index is not a visual or network-state property.
    NotSpecialized(String),
    /// The target replica has no instance for this referent.
    UnknownReferent {
        /// The unresolved referent.
        referent: Referent,
    },
    /// The class cannot carry this visual property.
    WrongClass {
        /// The class that was addressed.
        class: String,
        /// The property name.
        property: &'static str,
    },
    /// A field is structurally invalid.
    InvalidField(&'static str),
}

impl From<JoinError> for VisualError {
    fn from(error: JoinError) -> Self {
        Self::Join(error)
    }
}

impl From<DomError> for VisualError {
    fn from(error: DomError) -> Self {
        Self::Dom(error)
    }
}

impl fmt::Display for VisualError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Join(error) => write!(formatter, "specialised property codec: {error}"),
            Self::Dom(error) => write!(formatter, "replica write failed: {error}"),
            Self::MissingProperty { class, property } => {
                write!(formatter, "schema has no {class}.{property} entry")
            }
            Self::NotSpecialized(name) => {
                write!(
                    formatter,
                    "property {name} is not a specialised channel property"
                )
            }
            Self::UnknownReferent { referent } => write!(
                formatter,
                "specialised property referent {}:{} has no replica",
                referent.peer, referent.instance
            ),
            Self::WrongClass { class, property } => {
                write!(
                    formatter,
                    "{class} cannot carry the visual property {property}"
                )
            }
            Self::InvalidField(rule) => write!(formatter, "invalid specialised field: {rule}"),
        }
    }
}

impl std::error::Error for VisualError {}
