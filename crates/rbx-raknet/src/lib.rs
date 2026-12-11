//! RakNet transport as Roblox uses it: offline handshake, datagrams, reliability,
//! ordering, splits and MTU discovery. No sockets; callers own the UDP layer.
//!
//! The crate is deliberately socket-free and clock-free. Every entry point that
//! needs time takes a [`Clock`], so tests drive sessions with [`ManualClock`]
//! and an in-memory [`LossyLink`].
//!
//! Layout:
//!
//! - [`offline`] — unconnected ping/pong and the open-connection handshake,
//!   including the current (`0x7B`/`0x7E`/`0x78`/`0x7D`) and legacy
//!   (`0x05`-`0x08`) ID generations;
//! - [`datagram`] — connected datagram headers, frame headers, ACK/NAK records;
//! - [`reliable`] — receive windows, ordering/sequencing, split reassembly;
//! - [`roblox`] — the `0x1B` timestamp envelope, the `0x83` chain, the
//!   compressed batch (`0x16`), the schema frame (`0x97`), the legacy region
//!   and the LZ4 wrapper (`0xA9`);
//! - [`session`] — the connection state machine, retransmission, congestion
//!   pacing and keepalives.
//!
//! Application payloads are dispatched as opaque bytes: the crate validates
//! and decompresses Roblox's envelopes but never interprets replication
//! sub-message bodies.

#![deny(missing_docs)]

pub mod address;
pub mod datagram;
pub mod error;
pub mod link;
pub mod offline;
pub mod reliable;
pub mod roblox;
pub mod session;
pub mod wire;

pub use address::{Address, MAGIC};
pub use datagram::{
    AckNak, AckRecord, Datagram, DatagramFlags, Frame, FrameDatagram, Reliability, SplitHeader,
};
pub use error::{Error, Result};
pub use link::{Clock, LossyLink, ManualClock};
pub use offline::{
    ConnectionRequest, ConnectionRequestAccepted, MtuDiscovery, NewIncomingConnection,
    OfflinePacket, OfflineProfile, OpenConnectionReply1, OpenConnectionReply2,
    OpenConnectionRequest1, OpenConnectionRequest2, Rejection, UnconnectedPing, UnconnectedPong,
};
pub use reliable::{FragmentMeta, Reassembled};
pub use roblox::{
    BatchData, ChainItem, ChainTrailer, CompressedBatch, CompressedPacket, CompressedRegion,
    DataChain, JoinData, SchemaFrame, TimestampEnvelope,
};
pub use session::{
    Config, DisconnectReason, Event, Output, ReliabilityEndpoint, Role, ServerPolicy, Session,
    State,
};

/// Policy limits for every decoder in the crate.
///
/// Defaults follow the transport spec: an 8 MiB message cap, the 512-entry
/// reliable window, 32 ordering channels, and a 10 s split-reassembly timeout.
/// Every limit is checked before a buffer is allocated or filled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Largest reassembled message the receiver accepts, in bytes.
    pub max_message_bytes: usize,
    /// Largest decompressed payload of any compressed envelope, in bytes.
    pub max_uncompressed_bytes: usize,
    /// Largest `0x83` chain the receiver accepts, in bytes.
    pub max_chain_bytes: usize,
    /// Largest split fragment count the receiver accepts.
    pub max_split_fragments: usize,
    /// Largest number of concurrent split messages being reassembled.
    pub max_split_buffers: usize,
    /// Largest number of ordered frames buffered per ordering channel.
    pub max_ordered_frames_per_channel: usize,
    /// Largest total bytes buffered for ordering and split reassembly.
    pub max_pending_bytes: usize,
    /// Largest number of ACK/NAK records in one control datagram.
    pub max_ack_records: usize,
    /// Largest frames accepted in one datagram.
    pub max_frames_per_datagram: usize,
    /// Largest accepted server advertisement string, in bytes.
    pub max_server_id_bytes: usize,
    /// Largest accepted connection-request password, in bytes.
    pub max_password_bytes: usize,
    /// Largest accepted ticket variable string, in bytes.
    pub max_ticket_bytes: usize,
    /// Reap incomplete split messages after this many milliseconds.
    pub split_timeout_ms: u64,
}

impl Limits {
    /// The defaults documented on this type.
    pub const DEFAULT: Self = Self {
        max_message_bytes: 8 * 1024 * 1024,
        max_uncompressed_bytes: 8 * 1024 * 1024,
        max_chain_bytes: 8 * 1024 * 1024,
        max_split_fragments: 32_768,
        max_split_buffers: 32,
        max_ordered_frames_per_channel: 512,
        max_pending_bytes: 8 * 1024 * 1024,
        max_ack_records: 4096,
        max_frames_per_datagram: 2048,
        max_server_id_bytes: 4096,
        max_password_bytes: 1024,
        max_ticket_bytes: 16 * 1024,
        split_timeout_ms: 10_000,
    };
}

impl Default for Limits {
    fn default() -> Self {
        Self::DEFAULT
    }
}
