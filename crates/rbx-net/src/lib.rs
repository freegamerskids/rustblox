//! Client/server replication and networking for rustblox.
//!
//! The crate speaks Roblox's own client/server wire protocol over RakNet. It
//! has no sockets of its own in the protocol layer: a session talks to a
//! [`roblox::Transport`], which is either the non-blocking
//! [`roblox::UdpTransport`] or the deterministic in-memory
//! [`roblox::MemoryTransport`] pair tests use.
//!
//! # Layers
//!
//! - [`roblox::transport`]: the datagram contract, the UDP socket and the
//!   in-memory lossy pair.
//! - [`roblox::messages`]: the join envelopes and post-join control messages.
//! - [`roblox::join`]: the `0x97` schema, the `0x0B` join-data body, the
//!   creation-record layout and the value codec.
//! - [`roblox::application`]: the `0x83` application chain, compressed
//!   batches and the opaque application-handler boundary.
//! - [`roblox::session`]: the client and server join state machines and the
//!   application hand-off.
//! - [`roblox::remote`]: remote events and remote functions, including the
//!   rate buckets and missing-handler queues.
//! - [`roblox::physics`]: the `0x85` transform and humanoid-state channel.
//! - [`roblox::visual`]: the specialised `0x03` property channel for
//!   `NotReplicated` visuals and network-state properties.
//! - `classes`: class and reflection questions shared by the layers.
//!
//! The observable behaviour scripts see is specified in
//! `docs/spec/net-replication.md`; the wire formats are specified in
//! `docs/spec/net-transport-roblox.md` and
//! `docs/spec/net-application-roblox.md`.
//!
//! All types are single-threaded; a `Dom` and its instances are not `Send`.

mod classes;
pub mod roblox;
