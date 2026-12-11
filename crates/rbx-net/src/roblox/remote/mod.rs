//! Remote events and remote functions over `ID_REPLIC_EVENT`.
//!
//! This module implements the wire layer of application spec section 10 and
//! the script-observable semantics of replication spec sections 3.8-3.11:
//!
//! - [`RemoteCodec`] encodes and decodes the `0x07` body: a referent, the
//!   schema's global event id, the event's declared arguments and the
//!   section 10.2 tuple element tags.
//! - [`RemoteService`] owns the reliable and unreliable outgoing lanes, the
//!   500-per-second buckets, the bounded missing-handler queues, invocation
//!   call ids and the typed host boundary. [`RemoteBoundary`] is that
//!   boundary as a trait: every method and event is expressed in
//!   [`RemoteArgs`]/[`RemoteValue`] and `Ref` terms, so a player can adapt it
//!   directly to `rbx-script::NetworkService` without exposing wire types.
//! - [`schema`] appends the hidden `OnRemoteServerEvent`, `OnClientEvent`
//!   and `RemoteOnInvoke*` declarations to a join schema. The event names and
//!   their argument lists are the `[INFERENCE]` mapping of section 10.1; the
//!   ids come from the peer's schema.
//!
//! # Limits
//!
//! | Limit | Value |
//! |:------|:------|
//! | Unreliable payload | 1,000 bytes, checked on the encoded body |
//! | Reliable payload | 65,536 bytes, checked on the sender |
//! | Client-to-server rate | 500 messages/s per remote family, burst 500 |
//! | Missing-handler queue | 256 messages or 1 MiB per queue |
//!
//! Reliable events from every `RemoteEvent` instance share one FIFO, which is
//! what makes their wire order the script-visible order across instances.
//! Remote functions use a second FIFO so an event and an invocation have no
//! fixed relative order. An unreliable message is dropped, never delayed, when
//! its bucket is empty or the payload is over the ceiling. All three choices
//! follow sections 3.8.3, 3.9.4 and 3.11.

mod codec;
mod error;
pub mod schema;
mod service;
mod value;

pub use codec::{DecodedRemote, ID_REPLIC_EVENT, RemoteCodec, RemoteLane, RemotePayload};
pub use error::RemoteError;
pub use schema::{
    EVENT_ON_CLIENT, EVENT_ON_INVOKE_CLIENT, EVENT_ON_INVOKE_ERROR, EVENT_ON_INVOKE_SERVER,
    EVENT_ON_INVOKE_SUCCESS, EVENT_ON_REMOTE_SERVER, remote_schema, with_remote_events,
};
pub use service::{
    DiscardReason, OutgoingRemote, RemoteBoundary, RemoteCall, RemoteDelivery, RemoteService,
    RemoteWarning,
};
pub use value::{RemoteArgs, RemoteGraph, RemoteTable, RemoteTableId, RemoteValue};

use rbx_variant::Ref;

use crate::roblox::messages::Referent;

/// Which side of a connection a remote service belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteRole {
    /// The client: it fires at and invokes the server.
    Client,
    /// The server: it fires at and invokes clients.
    Server,
}

/// The kind of remote instance a reference names.
///
/// The wire does not carry the class; the host knows it from the instance
/// tree and supplies it on every request and handler registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteKind {
    /// A reliable `RemoteEvent`.
    Event,
    /// An `UnreliableRemoteEvent`.
    UnreliableEvent,
    /// A `RemoteFunction`.
    Function,
}

impl RemoteKind {
    /// The RakNet lane this kind uses.
    pub const fn lane(self) -> RemoteLane {
        match self {
            Self::Event | Self::Function => RemoteLane::Reliable,
            Self::UnreliableEvent => RemoteLane::Unreliable,
        }
    }
}

/// A remote instance reference together with its script-visible class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoteInstance {
    /// The instance handle in this peer's tree.
    pub reference: Ref,
    /// The remote class.
    pub kind: RemoteKind,
}

impl RemoteInstance {
    /// Builds a remote instance reference.
    pub const fn new(reference: Ref, kind: RemoteKind) -> Self {
        Self { reference, kind }
    }
}

/// The bidirectional instance-identity map a remote session needs.
///
/// A wire referent is not a tree handle: the join replica may allocate its own
/// ids, and client-created instances use a different peer namespace. The
/// player implements this over its join bindings; [`DefaultInstanceMap`] is
/// the identity mapping the in-memory tests and a simple server use.
pub trait RemoteInstances {
    /// Resolves a wire referent to this peer's replica.
    fn resolve(&self, referent: Referent) -> Option<Ref>;

    /// The wire referent that names `reference`.
    fn referent_for(&self, reference: Ref) -> Option<Referent>;
}

/// The identity map: `Ref(n)` is `Referent { peer, instance: n }`.
///
/// A referent in another peer's namespace packs that peer into the high 32
/// bits of the handle, the same convention the join-data bridge uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DefaultInstanceMap {
    peer: u32,
}

impl DefaultInstanceMap {
    /// Maps instance ids in the `peer` namespace.
    pub const fn new(peer: u32) -> Self {
        Self { peer }
    }

    /// The namespace id this map writes.
    pub const fn peer(self) -> u32 {
        self.peer
    }
}

impl RemoteInstances for DefaultInstanceMap {
    fn resolve(&self, referent: Referent) -> Option<Ref> {
        if referent.is_null() {
            return None;
        }
        if referent.peer == self.peer || self.peer == 0 {
            Ref::new(u64::from(referent.instance))
        } else {
            Ref::new((u64::from(referent.peer) << 32) | u64::from(referent.instance))
        }
    }

    fn referent_for(&self, reference: Ref) -> Option<Referent> {
        let raw = reference.get();
        Some(Referent {
            peer: if raw >> 32 == 0 {
                self.peer
            } else {
                (raw >> 32) as u32
            },
            instance: raw as u32,
        })
    }
}

/// The policy limits of one connection's remote layer.
///
/// The defaults are the canonical values of `net-replication.md` section
/// 3.11. The payload ceilings are `Decision`s there: the public reference
/// documents only the 1,000-byte unreliable ceiling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoteLimits {
    /// Largest encoded unreliable `0x07` body.
    pub unreliable_payload_bytes: usize,
    /// Largest encoded reliable `0x07` body.
    pub reliable_payload_bytes: usize,
    /// Client-to-server messages per second per remote family.
    pub messages_per_second: u32,
    /// The per-family bucket's burst capacity.
    pub message_burst: u32,
    /// Largest number of messages one missing-handler queue holds.
    pub queue_messages: usize,
    /// Largest number of payload bytes one missing-handler queue holds.
    pub queue_bytes: usize,
    /// Largest table nesting depth.
    pub max_table_depth: u32,
    /// Largest element count in a tuple or table.
    pub max_table_entries: usize,
}

impl RemoteLimits {
    /// The canonical values of section 3.11.
    pub const DEFAULT: Self = Self {
        unreliable_payload_bytes: 1_000,
        reliable_payload_bytes: 65_536,
        messages_per_second: 500,
        message_burst: 500,
        queue_messages: 256,
        queue_bytes: 1_048_576,
        max_table_depth: 128,
        max_table_entries: 65_536,
    };
}

impl Default for RemoteLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}
