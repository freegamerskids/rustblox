//! Typed errors for the network layer.
//!
//! Every fallible operation returns a [`NetError`]. The variants separate
//! malformed wire data ([`CodecError`], [`ProtocolError`]) from local usage
//! mistakes ([`NetError::ForeignInstance`], [`NetError::MessageTooLarge`]) and
//! from a DOM rejection ([`NetError::Dom`]), so a host can decide whether to
//! disconnect a peer, report a script error or fix its own call.

use std::fmt;

use rbx_dom::DomError;
use rbx_variant::Ref;

use crate::ids::{ClientId, NetId};

/// A malformed value encoding or decoding.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CodecError {
    /// The payload ended in the middle of a field.
    UnexpectedEnd {
        /// How many bytes were still needed.
        needed: usize,
        /// How many bytes were available.
        available: usize,
    },
    /// The decoder finished before the payload did.
    TrailingBytes {
        /// How many bytes were not consumed.
        remaining: usize,
    },
    /// A length prefix exceeded its bound.
    LengthTooLong {
        /// The declared length.
        length: usize,
        /// The largest permitted length.
        limit: usize,
    },
    /// A tag byte was not one the format defines.
    InvalidTag {
        /// What the tag selects, for example `value` or `datatype`.
        kind: &'static str,
        /// The offending byte.
        tag: u8,
    },
    /// A boolean byte was neither zero nor one.
    InvalidBool(u8),
    /// A string field was not valid UTF-8.
    InvalidUtf8,
    /// A table references itself through one or more values.
    CyclicTable,
    /// A `TableRef` named a table that has not been introduced earlier.
    UnknownTable(u32),
    /// The value graph exceeded a table, entry or depth bound.
    LimitExceeded {
        /// The name of the bound, for example `tables` or `depth`.
        limit: &'static str,
    },
    /// A table key was `nil`, which a script table cannot store.
    NilTableKey,
    /// A value could not be represented as a `rbx_variant::Variant`.
    NotAVariant(&'static str),
    /// A wire value was out of the range the shared type accepts.
    OutOfRange {
        /// The type that rejected the value.
        ty: &'static str,
    },
    /// A replication operation could not encode because a collection was
    /// longer than the wire's `u32` prefix allows.
    CollectionTooLong {
        /// The collection's name.
        collection: &'static str,
    },
}

impl fmt::Display for CodecError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedEnd { needed, available } => write!(
                formatter,
                "value payload ended early: needed {needed} bytes, had {available}"
            ),
            Self::TrailingBytes { remaining } => {
                write!(formatter, "{remaining} trailing bytes after the message")
            }
            Self::LengthTooLong { length, limit } => {
                write!(formatter, "length {length} exceeds the limit {limit}")
            }
            Self::InvalidTag { kind, tag } => {
                write!(formatter, "invalid {kind} tag {tag:#04x}")
            }
            Self::InvalidBool(byte) => write!(formatter, "invalid boolean byte {byte}"),
            Self::InvalidUtf8 => formatter.write_str("string field is not valid UTF-8"),
            Self::CyclicTable => formatter.write_str("tables cannot be cyclic"),
            Self::UnknownTable(index) => write!(formatter, "unknown table reference {index}"),
            Self::LimitExceeded { limit } => write!(formatter, "value graph exceeded {limit}"),
            Self::NilTableKey => formatter.write_str("a table key cannot be nil"),
            Self::NotAVariant(ty) => write!(formatter, "{ty} has no Variant representation"),
            Self::OutOfRange { ty } => write!(formatter, "value is out of range for {ty}"),
            Self::CollectionTooLong { collection } => {
                write!(formatter, "{collection} is too long for the wire format")
            }
        }
    }
}

impl std::error::Error for CodecError {}

/// A malformed frame or a violation of the session rules.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProtocolError {
    /// The frame did not start with the protocol magic.
    BadMagic,
    /// The frame header version is not supported.
    UnsupportedFrameVersion(u8),
    /// The lane byte is not a defined lane.
    UnknownLane(u8),
    /// The lane's reliability differs from the transport's report.
    LaneReliabilityMismatch {
        /// The lane named by the frame.
        lane: crate::wire::Lane,
        /// The reliability reported by the transport.
        reliability: crate::transport::Reliability,
    },
    /// The payload length does not match the frame or exceeds the limit.
    BadFrameLength {
        /// The declared payload length.
        length: usize,
        /// The limit that applied.
        limit: usize,
    },
    /// An empty payload cannot contain a message.
    EmptyPayload,
    /// The message tag is not defined.
    UnknownMessage(u8),
    /// The message is not valid on this lane.
    WrongLane {
        /// The message's expected lane.
        expected: crate::wire::Lane,
        /// The lane it arrived on.
        actual: crate::wire::Lane,
    },
    /// A message arrived before the handshake completed.
    HandshakeRequired,
    /// A second handshake message arrived after the session started.
    AlreadyHandshaken,
    /// The first client frame was not a `ClientHello`.
    ExpectedHello,
    /// The first server frame was not a welcome or a rejection.
    ExpectedWelcome,
    /// The client's protocol major differs from the server's.
    IncompatibleVersion {
        /// The client's major.
        client: u16,
        /// The server's major.
        server: u16,
    },
    /// The client's minor is newer than the server's.
    NewerMinor {
        /// The client's minor.
        client: u16,
        /// The server's minor.
        server: u16,
    },
    /// A handshake field was inconsistent or out of range.
    InvalidHandshake(&'static str),
    /// A frame announced a payload larger than the hard limit.
    FrameTooLarge {
        /// The announced or attempted size.
        size: usize,
        /// The hard limit.
        limit: usize,
    },
    /// A replication message carried no operations.
    EmptyReplicationBatch,
    /// The peer sent a message for a net id it does not own.
    UnexpectedNetId(NetId),
    /// A message this direction does not accept.
    UnexpectedMessage(&'static str),
    /// A message payload was malformed.
    MalformedMessage(CodecError),
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadMagic => formatter.write_str("frame does not start with the RBXN magic"),
            Self::UnsupportedFrameVersion(version) => {
                write!(formatter, "unsupported frame header version {version}")
            }
            Self::UnknownLane(lane) => write!(formatter, "unknown lane {lane}"),
            Self::LaneReliabilityMismatch { lane, reliability } => write!(
                formatter,
                "lane {lane:?} cannot arrive with {reliability:?} reliability"
            ),
            Self::BadFrameLength { length, limit } => {
                write!(formatter, "frame length {length} exceeds the limit {limit}")
            }
            Self::EmptyPayload => formatter.write_str("frame payload is empty"),
            Self::UnknownMessage(tag) => write!(formatter, "unknown message tag {tag:#04x}"),
            Self::WrongLane { expected, actual } => {
                write!(
                    formatter,
                    "message belongs on {expected:?}, arrived on {actual:?}"
                )
            }
            Self::HandshakeRequired => formatter.write_str("message before the handshake"),
            Self::AlreadyHandshaken => formatter.write_str("duplicate handshake message"),
            Self::ExpectedHello => formatter.write_str("the first client frame must be a hello"),
            Self::ExpectedWelcome => {
                formatter.write_str("the first server frame must be a welcome or rejection")
            }
            Self::IncompatibleVersion { client, server } => write!(
                formatter,
                "protocol major {client} is not compatible with {server}"
            ),
            Self::NewerMinor { client, server } => write!(
                formatter,
                "protocol minor {client} is newer than the supported {server}"
            ),
            Self::InvalidHandshake(what) => write!(formatter, "invalid handshake: {what}"),
            Self::FrameTooLarge { size, limit } => {
                write!(formatter, "frame of {size} bytes exceeds the limit {limit}")
            }
            Self::EmptyReplicationBatch => formatter.write_str("empty replication batch"),
            Self::UnexpectedNetId(id) => write!(formatter, "unexpected net id {id}"),
            Self::UnexpectedMessage(what) => write!(formatter, "unexpected message: {what}"),
            Self::MalformedMessage(error) => write!(formatter, "malformed message: {error}"),
        }
    }
}

impl std::error::Error for ProtocolError {}

/// Why a transport could not carry a frame.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TransportError {
    /// The session is closed or the peer disconnected.
    Disconnected,
    /// The transport refused the frame for a local reason.
    Rejected(&'static str),
}

impl fmt::Display for TransportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Disconnected => formatter.write_str("the transport is disconnected"),
            Self::Rejected(reason) => write!(formatter, "the transport rejected a frame: {reason}"),
        }
    }
}

impl std::error::Error for TransportError {}

/// Why a remote message was discarded by a receiver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DiscardReason {
    /// The local data model has no replica for the remote's net id.
    NoReplica,
    /// The replica exists but is not the right remote class.
    WrongClass,
    /// The receiver had no handler and the message was unreliable.
    NoHandler,
    /// A bounded missing-handler queue was full.
    QueueFull,
    /// The client-to-server rate limit dropped the message.
    Throttled,
    /// The encoded payload exceeded the message's limit.
    TooLarge,
    /// A response named a call id that is not outstanding.
    UnknownCall,
}

impl fmt::Display for DiscardReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoReplica => formatter.write_str("no replica for the remote"),
            Self::WrongClass => formatter.write_str("the replica is not a remote of that kind"),
            Self::NoHandler => formatter.write_str("no handler is connected"),
            Self::QueueFull => formatter.write_str("the missing-handler queue is full"),
            Self::Throttled => formatter.write_str("the client-to-server rate limit dropped it"),
            Self::TooLarge => formatter.write_str("the payload is too large"),
            Self::UnknownCall => formatter.write_str("the call id is not outstanding"),
        }
    }
}

/// The top-level error returned by `rbx-net` operations.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum NetError {
    /// A value or message encoding was malformed.
    Codec(CodecError),
    /// A frame or session rule was violated.
    Protocol(ProtocolError),
    /// The transport could not carry a frame.
    Transport(TransportError),
    /// The DOM rejected an operation.
    Dom(DomError),
    /// The instance does not belong to the server's data model.
    ForeignInstance,
    /// The instance has no network identity and cannot be used here.
    NoNetId(Ref),
    /// A net id is not known to the server.
    UnknownNetId(NetId),
    /// The client id is not connected.
    UnknownClient(ClientId),
    /// An ownership request named a part that does not accept one.
    NotOwnable(&'static str),
    /// A remote payload exceeded its limit.
    MessageTooLarge {
        /// The limit in bytes.
        limit: usize,
        /// The encoded size in bytes.
        size: usize,
    },
    /// A single replication operation did not fit in one frame.
    FrameTooLarge {
        /// The frame payload limit.
        limit: usize,
        /// The encoded operation size.
        size: usize,
    },
    /// The server already assigned a different net id to the instance.
    NetIdConflict(NetId),
    /// The client sent a state value the server cannot represent.
    InvalidState(&'static str),
    /// A configuration value is not usable.
    InvalidConfig(&'static str),
    /// The session is closed.
    Closed,
}

impl fmt::Display for NetError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Codec(error) => write!(formatter, "{error}"),
            Self::Protocol(error) => write!(formatter, "{error}"),
            Self::Transport(error) => write!(formatter, "{error}"),
            Self::Dom(error) => write!(formatter, "data model rejected the operation: {error}"),
            Self::ForeignInstance => {
                formatter.write_str("the instance belongs to a different data model")
            }
            Self::NoNetId(referent) => {
                write!(formatter, "instance {referent:?} has no network identity")
            }
            Self::UnknownNetId(id) => write!(formatter, "unknown net id {id}"),
            Self::UnknownClient(id) => write!(formatter, "unknown client {id}"),
            Self::NotOwnable(reason) => {
                write!(formatter, "network ownership is unavailable: {reason}")
            }
            Self::MessageTooLarge { limit, size } => {
                write!(
                    formatter,
                    "message of {size} bytes exceeds the limit {limit}"
                )
            }
            Self::FrameTooLarge { limit, size } => {
                write!(
                    formatter,
                    "frame operation of {size} bytes exceeds the limit {limit}"
                )
            }
            Self::NetIdConflict(id) => write!(formatter, "net id {id} is already in use"),
            Self::InvalidState(what) => write!(formatter, "invalid replicated state: {what}"),
            Self::InvalidConfig(what) => write!(formatter, "invalid configuration: {what}"),
            Self::Closed => formatter.write_str("the session is closed"),
        }
    }
}

impl std::error::Error for NetError {}

impl From<CodecError> for NetError {
    fn from(error: CodecError) -> Self {
        Self::Codec(error)
    }
}

impl From<ProtocolError> for NetError {
    fn from(error: ProtocolError) -> Self {
        Self::Protocol(error)
    }
}

impl From<TransportError> for NetError {
    fn from(error: TransportError) -> Self {
        Self::Transport(error)
    }
}

impl From<DomError> for NetError {
    fn from(error: DomError) -> Self {
        Self::Dom(error)
    }
}
