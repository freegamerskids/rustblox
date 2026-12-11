//! Client/server replication and networking for rustblox.
//!
//! The crate implements rustblox's own wire protocol over an abstract
//! [`Transport`]. It has no sockets: the server and client run in one process
//! and a test drives them through an in-memory [`LoopbackTransport`]. The
//! observable behaviour scripts see is specified in
//! `docs/spec/net-replication.md`; the wire protocol is specified in
//! `docs/spec/net-protocol.md`.
//!
//! # Layers
//!
//! - [`transport`]: the delivery contract and the loopback pair.
//! - [`wire`]: frame layout and checked primitive encoding.
//! - [`value`]: [`NetValue`], the protocol value model and its table-aware
//!   codec.
//! - [`message`]: handshake, replication, remote and ownership messages.
//! - [`server`] and [`client`]: the two endpoints, their scope model, remote
//!   queues, throttling and replicated-state application.
//! - [`classes`]: class and property questions answered from the reflection
//!   database.
//!
//! All types are single-threaded; a `Dom` and its instances are not `Send`.

pub mod classes;
pub mod client;
pub mod error;
pub mod ids;
pub mod message;
mod rate;
mod remote;
pub mod roblox;
pub mod server;
pub mod transport;
pub mod value;
pub mod wire;

pub use client::{
    ClientConfig, ClientEvent, ReceiveOrder, RemoteEventConnection, ReplicationClient,
};
pub use error::{CodecError, DiscardReason, NetError, ProtocolError, TransportError};
pub use ids::{CallId, ClientId, NetId};
pub use message::{
    CHARACTER_INTENT_BURST, CHARACTER_INTENT_MINOR, CHARACTER_INTENTS_PER_SECOND, CharacterIntent,
    CharacterRotation, InstanceState, Message, PROTOCOL_MAJOR, PROTOCOL_MINOR, PROTOCOL_VERSION,
    ParentRef, ProtocolVersion, RejectCode, ReplicationOp, decode_message, encode_message,
};
pub use server::{
    DisconnectReason, ModelStreamingBehavior, OwnershipState, RemoteConnection, ReplicationServer,
    ServerConfig, ServerEvent, StreamOutBehavior, StreamingConfig,
};
pub use transport::{LoopbackTransport, ReceivedFrame, Reliability, Transport, UnreliableAction};
pub use value::{
    ContentValue, Datatype, NetGraph, NetKey, NetTable, NetValue, RemoteArgs, TableId,
    UnsupportedKind, decode_tuple, decode_value, encode_tuple, encode_value,
};
pub use wire::{FRAME_MAGIC, Lane, MAX_FRAME_PAYLOAD};

/// The largest reliable remote payload the protocol accepts, in bytes.
pub const MAX_RELIABLE_PAYLOAD: usize = 65_536;
/// The largest unreliable remote payload the protocol accepts, in bytes.
pub const MAX_UNRELIABLE_PAYLOAD: usize = 1_000;
/// The largest number of messages one missing-handler queue holds.
pub const QUEUE_MAX_MESSAGES: usize = 256;
/// The largest payload one missing-handler queue holds, in bytes.
pub const QUEUE_MAX_BYTES: usize = 1_048_576;
/// The documented client-to-server message rate, per remote category.
pub const CLIENT_MESSAGES_PER_SECOND: u32 = 500;
