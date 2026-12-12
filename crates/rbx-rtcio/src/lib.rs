//! RbxTransport client: QUIC v1 over UDP with Roblox's RUPP edge envelope and
//! the RtcIo application multiplexing above it.
//!
//! The behaviour implemented here is specified in `docs/spec/quic-transport.md`:
//!
//! - [`config`] carries the join-script parameters (edge endpoint, RUPP token,
//!   inner RCC endpoint, SNI and pinned certificate hashes);
//! - [`envelope`] is the hook the caller uses to apply the RUPP prefix to every
//!   UDP datagram (spec §3); this crate never interprets RUPP itself;
//! - [`channel`] is the 7-byte RtcIo reliable-channel header (spec §6.1);
//! - [`client`] owns the QUIC endpoint on a dedicated thread and exposes
//!   reliable channels, unreliable datagrams and the TLS exporter keys
//!   (spec §4.5);
//! - [`error`] is the single error type.
//!
//! The transport is established with a stock QUIC v1 / TLS 1.3 client. The
//! server certificate is self-signed and pinned by the SHA-256 of its DER
//! encoding (spec §4.4), never by a public PKI chain. No join credential is
//! ever written to disk or to a debug representation.

#![deny(missing_docs)]

pub mod channel;
pub mod client;
pub mod config;
pub mod envelope;
pub mod error;

mod socket;
mod tls;

pub use channel::{
    CHANNEL_HEADER_LEN, CHANNEL_HEADER_MAGIC, CHANNEL_HEADER_VERSION, ChannelHeader,
};
pub use client::{ExporterKeys, ReliableChannel, RtcioClient, RtcioConnection, RtcioEvent};
pub use config::ClientConfig;
pub use envelope::EdgeEnvelope;
pub use error::RtcioError;
