//! Typed failures of the join-data codecs.
//!
//! Every decoder in [`crate::roblox::join`] returns a [`JoinError`] instead of
//! panicking, and every declared length is checked against the remaining
//! bytes and a configured [`JoinDataLimits`] before a buffer is allocated.
//!
//! [`JoinDataLimits`]: super::JoinDataLimits

use std::fmt;

use crate::roblox::error::DecodeError;
use crate::roblox::messages::Referent;

/// Why a schema, an instance record or a property value could not be encoded
/// or decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum JoinError {
    /// The input ended before a field could be read.
    Truncated {
        /// Bytes the field still needed.
        needed: usize,
        /// Bytes that remained.
        remaining: usize,
    },
    /// The decoder finished before the input did.
    TrailingBytes {
        /// Bytes that were left over.
        remaining: usize,
    },
    /// A field is structurally invalid; the static string names the rule.
    InvalidField(&'static str),
    /// A length or count exceeded its policy cap.
    LimitExceeded {
        /// The bounded quantity.
        field: &'static str,
        /// The configured cap.
        limit: usize,
    },
    /// A string field was not valid UTF-8.
    InvalidUtf8,
    /// A schema or value uses a wire tag this implementation does not know.
    UnknownWireType(u8),
    /// A schema class id has no class at that index.
    UnknownClassId(u16),
    /// The schema has no class with this name.
    UnknownClass(String),
    /// A creation record names a local property index the class does not have.
    UnknownProperty {
        /// The class name.
        class: String,
        /// The local index from the record.
        index: u8,
    },
    /// A schema enum id has no enum at that index.
    UnknownEnumId(u16),
    /// A cached string referred to a slot that was never written.
    MissingStringSlot(u8),
    /// A shared string was resolved twice in one deferred table.
    DuplicateResolution([u8; 16]),
    /// A value named a shared-string digest that was never resolved.
    UnresolvedSharedString([u8; 16]),
    /// A property value does not fit the property's schema type.
    TypeMismatch {
        /// The class that declared the property.
        class: String,
        /// The property name.
        property: String,
        /// The expected wire type tag.
        expected: u8,
        /// The value type that was supplied.
        found: &'static str,
    },
    /// A [`Variant`](rbx_variant::Variant) has no wire representation here.
    UnsupportedValue {
        /// The class that declared the property, when known.
        class: String,
        /// The property name, when known.
        property: String,
        /// The value type that cannot be encoded.
        value_type: &'static str,
        /// Why it cannot be encoded.
        reason: &'static str,
    },
    /// A referent's peer or instance id cannot be represented.
    InvalidReferent,
    /// A creation record repeats a referent that was already used.
    DuplicateReferent(Referent),
    /// A tree item or child referent has no item.
    MissingItem(Referent),
    /// A tree item is not reachable from any root.
    OrphanItem(Referent),
    /// The parent links contain a cycle.
    Cycle(Referent),
    /// A CFrame selector is above 36.
    CFrameSelector(u8),
    /// A CFrame selector names a singular signed-axis pair.
    SingularCFrame(u8),
    /// The zstd frame is malformed or produced the wrong size.
    Decompression(&'static str),
    /// The schema body is inconsistent.
    Schema(&'static str),
}

impl JoinError {
    /// Number of bytes a fixed-size field still needed.
    pub(crate) fn truncated(needed: usize, remaining: usize) -> Self {
        Self::Truncated { needed, remaining }
    }

    /// A cap failure.
    pub(crate) fn limit(field: &'static str, limit: usize) -> Self {
        Self::LimitExceeded { field, limit }
    }
}

impl fmt::Display for JoinError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated { needed, remaining } => write!(
                formatter,
                "truncated join data: needed {needed} bytes, {remaining} remain"
            ),
            Self::TrailingBytes { remaining } => {
                write!(formatter, "{remaining} trailing bytes after the join data")
            }
            Self::InvalidField(rule) => write!(formatter, "invalid join field: {rule}"),
            Self::LimitExceeded { field, limit } => {
                write!(formatter, "{field} exceeds the limit of {limit}")
            }
            Self::InvalidUtf8 => formatter.write_str("join string is not valid UTF-8"),
            Self::UnknownWireType(tag) => {
                write!(formatter, "unknown join wire type tag 0x{tag:02X}")
            }
            Self::UnknownClassId(id) => write!(formatter, "unknown schema class id {id}"),
            Self::UnknownClass(name) => write!(formatter, "unknown schema class {name}"),
            Self::UnknownProperty { class, index } => {
                write!(formatter, "class {class} has no local property {index}")
            }
            Self::UnknownEnumId(id) => write!(formatter, "unknown schema enum id {id}"),
            Self::MissingStringSlot(slot) => {
                write!(formatter, "string cache slot {slot} was never written")
            }
            Self::DuplicateResolution(digest) => {
                write!(formatter, "shared string {digest:02X?} is resolved twice")
            }
            Self::UnresolvedSharedString(digest) => {
                write!(
                    formatter,
                    "shared string {digest:02X?} has no resolution record"
                )
            }
            Self::TypeMismatch {
                class,
                property,
                expected,
                found,
            } => write!(
                formatter,
                "{class}.{property} expects wire type 0x{expected:02X}, found {found}"
            ),
            Self::UnsupportedValue {
                class,
                property,
                value_type,
                reason,
            } => {
                if class.is_empty() {
                    write!(formatter, "{value_type} is not supported: {reason}")
                } else {
                    write!(
                        formatter,
                        "{class}.{property}: {value_type} is not supported: {reason}"
                    )
                }
            }
            Self::InvalidReferent => formatter.write_str("referent cannot be represented"),
            Self::DuplicateReferent(referent) => {
                write!(
                    formatter,
                    "referent peer {} instance {} appears twice",
                    referent.peer, referent.instance
                )
            }
            Self::MissingItem(referent) => {
                write!(
                    formatter,
                    "tree item peer {} instance {} is missing",
                    referent.peer, referent.instance
                )
            }
            Self::OrphanItem(referent) => {
                write!(
                    formatter,
                    "tree item peer {} instance {} is not reachable from a root",
                    referent.peer, referent.instance
                )
            }
            Self::Cycle(referent) => {
                write!(
                    formatter,
                    "parent links cycle at peer {} instance {}",
                    referent.peer, referent.instance
                )
            }
            Self::CFrameSelector(selector) => {
                write!(formatter, "CFrame selector {selector} is above 36")
            }
            Self::SingularCFrame(selector) => {
                write!(formatter, "CFrame selector {selector} is singular")
            }
            Self::Decompression(reason) => write!(formatter, "join data decompression: {reason}"),
            Self::Schema(rule) => write!(formatter, "join schema is invalid: {rule}"),
        }
    }
}

impl std::error::Error for JoinError {}

impl From<DecodeError> for JoinError {
    fn from(error: DecodeError) -> Self {
        match error {
            DecodeError::Truncated { needed, remaining } => Self::Truncated { needed, remaining },
            DecodeError::TrailingBytes { remaining } => Self::TrailingBytes { remaining },
            DecodeError::UnexpectedId { .. } => Self::InvalidField("unexpected message id"),
            DecodeError::InvalidField(rule) => Self::InvalidField(rule),
            DecodeError::InvalidUtf8 => Self::InvalidUtf8,
            DecodeError::LimitExceeded { field, limit } => Self::LimitExceeded { field, limit },
            DecodeError::Unsupported(what) => Self::InvalidField(what),
            DecodeError::Codec(error) => Self::from(error),
        }
    }
}

impl From<rbx_raknet::Error> for JoinError {
    fn from(error: rbx_raknet::Error) -> Self {
        match error {
            rbx_raknet::Error::Truncated { needed, remaining } => {
                Self::Truncated { needed, remaining }
            }
            rbx_raknet::Error::Malformed(rule) => Self::InvalidField(rule),
            rbx_raknet::Error::LimitExceeded { what, limit } => {
                Self::LimitExceeded { field: what, limit }
            }
            rbx_raknet::Error::VarIntOverflow => Self::InvalidField("LEB128 overflow"),
            rbx_raknet::Error::Compression(reason) => Self::Decompression(reason),
            rbx_raknet::Error::Unsupported(reason) => Self::InvalidField(reason),
            _ => Self::InvalidField("transport codec error"),
        }
    }
}
