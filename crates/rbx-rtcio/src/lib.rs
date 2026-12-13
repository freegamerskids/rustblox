//! RbxTransport client: QUIC v1 over UDP with Roblox's RUPP edge envelope and
//! the RtcIo application multiplexing above it.
//!
//! The behaviour implemented here is specified in `docs/spec/quic-transport.md`
//! (transport) and `docs/spec/rtcio-app.md` (application layer):
//!
//! - [`config`] carries the join-script parameters (edge endpoint, RUPP token,
//!   inner RCC endpoint, SNI and pinned certificate hashes);
//! - [`envelope`] is the hook the caller uses to apply the RUPP prefix to every
//!   UDP datagram (quic-transport §3); this crate never interprets RUPP itself;
//! - [`channel`] is the application layer: the 7-byte reliable-channel header,
//!   the length-prefixed stream message framing and the control-channel
//!   messages (rtcio-app §3–§6);
//! - [`client`] owns the QUIC endpoint on a dedicated thread and exposes
//!   reliable channels, unreliable datagrams and the TLS exporter keys
//!   (quic-transport §4.5);
//! - [`error`] is the single error type.
//!
//! There is no RtcIo application handshake frame: after TLS 1.3 the first
//! application bytes are a channel stream (rtcio-app §1). The transport is
//! established with a stock QUIC v1 / TLS 1.3 client; the server certificate
//! is self-signed and pinned by the SHA-256 of its DER encoding
//! (quic-transport §4.4), never by a public PKI chain. No join credential is
//! ever written to disk or to a debug representation.

#![deny(missing_docs)]

pub mod channel;
pub mod client;
pub mod config;
pub mod envelope;
pub mod error;

mod inbound;
mod socket;
mod tls;

pub use channel::{
    APP_CONTROL, APP_DUMMY_SERVICE, APP_MAX, APP_REPLICATION, APP_RESERVED1, APP_RESERVED2,
    APP_RESERVED3, APP_SECURITY, APP_STUDIO_REMOTE_DEBUG, APP_TEAM_TEST_COORDINATOR,
    CHANNEL_HEADER_LEN, CHANNEL_HEADER_MAGIC, CHANNEL_HEADER_VERSION, CONTROL_CHANNEL_ID,
    CONTROL_CHANNEL_SLOT, ChannelHeader, ControlMessage, DEFAULT_MAX_FRAMED_MESSAGE,
    MAX_MESSAGE_LEN, MessageFramer, decode_length, read_message, write_length, write_message,
};
pub use client::{ExporterKeys, ReliableChannel, RtcioClient, RtcioConnection, RtcioEvent};
pub use config::ClientConfig;
pub use envelope::EdgeEnvelope;
pub use error::RtcioError;
pub use socket::receive_segment_counters;
