//! Typed failures of the remote event and remote function layer.

use std::fmt;

use rbx_variant::Ref;

use crate::roblox::error::DecodeError;
use crate::roblox::join::JoinError;

use super::RemoteTableId;

/// A malformed, unencodable or undeliverable remote message.
///
/// Every decoder path returns this instead of panicking. A payload that is
/// larger than the lane's ceiling is rejected on the sender before anything
/// reaches the wire, as `docs/spec/net-replication.md` section 3.11 requires.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RemoteError {
    /// No join schema or instance map has been installed.
    NotConfigured,
    /// The method is not valid on this connection's side.
    WrongContext(&'static str),
    /// A wire event arrived that belongs to the other direction.
    WrongDirection {
        /// The event name the peer sent.
        event: String,
    },
    /// The schema has no declaration for the event a remote operation needs.
    MissingEvent {
        /// The instance class the event belongs to.
        class: &'static str,
        /// The schema event name.
        event: &'static str,
    },
    /// The schema declares the event with a different argument list.
    SchemaMismatch {
        /// The schema event name.
        event: String,
    },
    /// The peer used a global event index the schema does not declare.
    UnknownEvent(u16),
    /// The schema event name has no documented remote mapping.
    UnknownEventName(String),
    /// An enum name has no id in the schema.
    UnknownEnum(String),
    /// An enum id is outside the schema's enum table.
    UnknownEnumId(u16),
    /// A table id refers outside its graph.
    UnknownTable(RemoteTableId),
    /// A table key was `nil`.
    NilTableKey,
    /// The value graph contains a cycle.
    CyclicTable,
    /// A table nestles deeper than the limit.
    TableDepth {
        /// The configured maximum depth.
        limit: u32,
    },
    /// A table has more entries than the limit.
    TableTooLarge {
        /// The configured maximum entry count.
        limit: usize,
    },
    /// The encoded payload is larger than the lane allows.
    PayloadTooLarge {
        /// Whether the payload was on the reliable lane.
        reliable: bool,
        /// The encoded size in bytes.
        size: usize,
        /// The lane's ceiling.
        limit: usize,
    },
    /// A response names a call this side is not waiting for.
    UnknownCall(u64),
    /// A wire message failed to decode.
    Decode(DecodeError),
    /// A value body failed to encode or decode with the join codec.
    Join(JoinError),
    /// An instance reference has no wire identity.
    UnknownInstance(Ref),
    /// A deferred shared string never received its resolution record.
    UnresolvedSharedString,
    /// The peer disconnected with remote work outstanding.
    Disconnected,
}

impl From<DecodeError> for RemoteError {
    fn from(error: DecodeError) -> Self {
        Self::Decode(error)
    }
}

impl From<rbx_raknet::error::Error> for RemoteError {
    fn from(error: rbx_raknet::error::Error) -> Self {
        Self::Decode(DecodeError::from(error))
    }
}

impl From<JoinError> for RemoteError {
    fn from(error: JoinError) -> Self {
        Self::Join(error)
    }
}

impl fmt::Display for RemoteError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotConfigured => {
                formatter.write_str("remotes are not configured for this session")
            }
            Self::WrongContext(method) => write!(
                formatter,
                "{method} can only be called from the other context"
            ),
            Self::WrongDirection { event } => {
                write!(
                    formatter,
                    "remote event {event} arrived in the wrong direction"
                )
            }
            Self::MissingEvent { class, event } => {
                write!(formatter, "schema has no {class}.{event} event")
            }
            Self::SchemaMismatch { event } => {
                write!(
                    formatter,
                    "schema event {event} has an unexpected argument list"
                )
            }
            Self::UnknownEvent(index) => {
                write!(formatter, "schema has no event index {index}")
            }
            Self::UnknownEventName(name) => {
                write!(formatter, "event {name} has no remote mapping")
            }
            Self::UnknownEnum(name) => write!(formatter, "schema has no enum {name}"),
            Self::UnknownEnumId(id) => write!(formatter, "schema has no enum id {id}"),
            Self::UnknownTable(id) => write!(formatter, "unknown remote table {id}"),
            Self::NilTableKey => formatter.write_str("a remote table key cannot be nil"),
            Self::CyclicTable => formatter.write_str("tables cannot be cyclic"),
            Self::TableDepth { limit } => {
                write!(formatter, "table nesting exceeds {limit} levels")
            }
            Self::TableTooLarge { limit } => {
                write!(formatter, "table has more than {limit} entries")
            }
            Self::PayloadTooLarge {
                reliable,
                size,
                limit,
            } => {
                let lane = if *reliable { "reliable" } else { "unreliable" };
                write!(
                    formatter,
                    "{lane} remote payload is {size} bytes, over the {limit}-byte limit"
                )
            }
            Self::UnknownCall(call) => write!(formatter, "unknown remote call {call}"),
            Self::Decode(error) => write!(formatter, "remote message decode failed: {error}"),
            Self::Join(error) => write!(formatter, "remote value codec failed: {error}"),
            Self::UnknownInstance(reference) => {
                write!(
                    formatter,
                    "instance {} has no remote identity",
                    reference.get()
                )
            }
            Self::UnresolvedSharedString => formatter.write_str("shared string was never resolved"),
            Self::Disconnected => formatter.write_str("the remote peer disconnected"),
        }
    }
}

impl std::error::Error for RemoteError {}
