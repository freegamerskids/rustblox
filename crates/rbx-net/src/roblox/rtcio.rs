//! The RbxTransport (QUIC/RtcIo) endpoint, RUPP envelope and message transport.
//!
//! The live RbxTransport edge is reached over QUIC v1 + TLS 1.3 with ALPN
//! `rbx-rtcio`; every UDP datagram on that connection is wrapped in the same
//! RUPP prefix the RakNet edge uses (`docs/spec/quic-transport.md` §3). Above
//! TLS the client opens RtcIo application channels and frames every message
//! with the size prefix of `docs/spec/rtcio-app.md` §4. This module owns the
//! pieces `rbx-net` needs to run its session over that transport:
//!
//! - [`RbxTransportJoin`] parses the join-script fields of `quic-transport.md`
//!   §2.1–§2.2 and derives the QUIC edge target and qdmux SNI (§2.3).
//! - [`RuppEnvelope`] adapts [`crate::roblox::rupp`] to the
//!   [`EdgeEnvelope`] contract `rbx-rtcio` applies to every datagram.
//! - [`RtcioTransport`] implements [`Transport`] as one RtcIo channel message
//!   per session datagram. After exchanging startup messages on the app-0
//!   and app-4 control streams it opens replication channel 1 by its header.
//! - [`RtcioClientWire`] is the session driver that turns the transport into
//!   the `rbx-raknet` event shape the join state machine consumes.
//!
//! The RtcIo application layer has no handshake message
//! (`rtcio-app.md` §1–§2): the first bytes on the wire are the channel header
//! and the control open. The join packet `0x8A` is an ordinary payload on an
//! app-4 channel message (§8). Nothing here logs or copies a token into an
//! error, a `Debug` output or a test fixture.

use std::collections::VecDeque;
use std::fmt;
use std::net::Ipv4Addr;
use std::str::FromStr as _;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::Engine as _;
use rbx_raknet::{Address, DisconnectReason, Event as RakNetEvent, Reliability, State};
use rbx_rtcio::channel::ControlMessage;
use rbx_rtcio::client::{RtcioConnection, RtcioEvent};
use rbx_rtcio::envelope::EdgeEnvelope;
use rbx_rtcio::error::RtcioError;
use zeroize::Zeroize as _;

use crate::roblox::error::TransportError;
use crate::roblox::rupp::{
    ENDPOINT_VALUE_LEN, MAX_HEADER_BYTES, RUPP_MARKER, TAG_ENDPOINT, TAG_TOKEN, TOKEN_VALUE_LEN,
};
use crate::roblox::transport::{ReceivedDatagram, Transport};

/// The TLS ALPN of the native RtcIo mode (`quic-transport.md` §4.2).
pub const RTCIO_ALPN: &[u8] = b"rbx-rtcio";

pub use rbx_rtcio::channel::{APP_CONTROL, APP_REPLICATION, CONTROL_CHANNEL_ID};

/// Replication join channel. The edge answered on 1, but not 0 (§8.7).
pub const GAME_CHANNEL: u32 = 1;

/// The highest replication data channel (`rtcio-app.md` §7).
pub const REPLICATION_MAX_CHANNEL: u32 = 13;

/// The suffix of the qdmux SNI grammar (`quic-transport.md` §2.3).
pub const QDMUX_SUFFIX: &str = ".qdmux.roblox.com";

/// The RUPP header length this envelope writes: marker, length, token TLV and
/// endpoint TLV (`quic-transport.md` §3: 31 bytes).
pub const RUPP_HEADER_BYTES: usize =
    4 + 2 + TOKEN_VALUE_LEN as usize + 2 + ENDPOINT_VALUE_LEN as usize;

/// A typed reason the join script's RbxTransport fields cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RbxTransportJoinError {
    /// The join has no `NetStackConfig`, so it carries no RbxTransport edge.
    NotEnabled,
    /// A required field or nested key is absent.
    MissingField(&'static str),
    /// A field is present but does not have the documented shape.
    InvalidField {
        /// The join-script path, for diagnostics.
        field: &'static str,
        /// What the value should have been.
        reason: &'static str,
    },
    /// `NetStackConfig.certHashes` is absent or empty; TLS cannot be pinned.
    NoCertHashes,
}

impl fmt::Display for RbxTransportJoinError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotEnabled => {
                formatter.write_str("the join script does not advertise RbxTransport")
            }
            Self::MissingField(field) => {
                write!(formatter, "the join script is missing {field}")
            }
            Self::InvalidField { field, reason } => {
                write!(formatter, "the join script's {field} {reason}")
            }
            Self::NoCertHashes => formatter.write_str(
                "the join script's NetStackConfig has no certHashes to pin the QUIC edge",
            ),
        }
    }
}

impl std::error::Error for RbxTransportJoinError {}

/// The RbxTransport endpoint and TLS parameters of one game join.
///
/// Values come from the fields in `quic-transport.md` §2.1–§2.2:
/// `UdmuxEndpoints[0]`, `NetStackPort`, `TokenValue`, `MachineAddress`,
/// `ServerPort`, `NetStackTokenValue` and `NetStackConfig.certHashes`. The
/// RUPP token is always `TokenValue`; `NetStackTokenValue` is used only for
/// the SNI label (§7.3). A join response always carries these fields
/// (`net-transport-roblox.md` §5.6b); transport selection is the client flag,
/// not a join field.
pub struct RbxTransportJoin {
    edge_address: [u8; 4],
    edge_port: u16,
    machine_address: [u8; 4],
    server_port: u16,
    token: [u8; 16],
    sni_token: Option<[u8; 16]>,
    cert_hashes: Vec<[u8; 32]>,
}

impl Drop for RbxTransportJoin {
    fn drop(&mut self) {
        self.token.zeroize();
        if let Some(token) = self.sni_token.as_mut() {
            token.zeroize();
        }
    }
}

impl PartialEq for RbxTransportJoin {
    fn eq(&self, other: &Self) -> bool {
        self.edge_address == other.edge_address
            && self.edge_port == other.edge_port
            && self.machine_address == other.machine_address
            && self.server_port == other.server_port
            && self.token == other.token
            && self.sni_token == other.sni_token
            && self.cert_hashes == other.cert_hashes
    }
}

impl Eq for RbxTransportJoin {}

impl fmt::Debug for RbxTransportJoin {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RbxTransportJoin")
            .field("edge_address", &Ipv4Addr::from(self.edge_address))
            .field("edge_port", &self.edge_port)
            .field("machine_address", &Ipv4Addr::from(self.machine_address))
            .field("server_port", &self.server_port)
            .field("token", &"<redacted>")
            .field("sni_token", &self.sni_token.map(|_| "<redacted>"))
            // The SNI embeds the token as hex, so it is session material too.
            .field("sni", &"<redacted>")
            .field("cert_hashes", &self.cert_hashes.len())
            .finish()
    }
}

impl RbxTransportJoin {
    /// Parses a join script, returning `None` when it carries no RbxTransport
    /// edge.
    ///
    /// The live Game Join response always carries the NetStack fields
    /// (`net-transport-roblox.md` §5.6b). A synthetic RakNet-only script has
    /// none and yields `Ok(None)`; a script that advertises the edge but
    /// omits or malforms a required field yields a typed error.
    pub fn from_script(script: &serde_json::Value) -> Result<Option<Self>, RbxTransportJoinError> {
        let advertised = script
            .get("NetStackConfig")
            .is_some_and(|value| !value.is_null());
        if !advertised {
            return Ok(None);
        }

        let config_text = script
            .get("NetStackConfig")
            .and_then(serde_json::Value::as_str)
            .ok_or(RbxTransportJoinError::MissingField("NetStackConfig"))?;
        let decoded = percent_decode(config_text);
        if decoded.is_empty() {
            return Err(RbxTransportJoinError::MissingField("NetStackConfig"));
        }
        let config: serde_json::Value =
            serde_json::from_str(&decoded).map_err(|_| RbxTransportJoinError::InvalidField {
                field: "NetStackConfig",
                reason: "is not percent-encoded JSON",
            })?;

        let edge_port = match script.get("NetStackPort") {
            Some(value) => json_u16(value, "NetStackPort")?,
            None => json_u16(
                config
                    .get("port")
                    .ok_or(RbxTransportJoinError::MissingField("NetStackPort"))?,
                "NetStackConfig.port",
            )?,
        };

        let endpoint = script
            .get("UdmuxEndpoints")
            .and_then(serde_json::Value::as_array)
            .and_then(|entries| entries.first())
            .ok_or(RbxTransportJoinError::MissingField("UdmuxEndpoints[0]"))?;
        let edge_text = endpoint
            .get("Address")
            .and_then(serde_json::Value::as_str)
            .ok_or(RbxTransportJoinError::MissingField(
                "UdmuxEndpoints[0].Address",
            ))?;
        let edge_address = ipv4(edge_text, "UdmuxEndpoints[0].Address")?;

        let machine_text = script
            .get("MachineAddress")
            .and_then(serde_json::Value::as_str)
            .ok_or(RbxTransportJoinError::MissingField("MachineAddress"))?;
        let machine_address = ipv4(machine_text, "MachineAddress")?;

        let server_port = json_u16(
            script
                .get("ServerPort")
                .ok_or(RbxTransportJoinError::MissingField("ServerPort"))?,
            "ServerPort",
        )?;

        let token = token16(script, "TokenValue")?;
        let sni_token = match script.get("NetStackTokenValue") {
            None | Some(serde_json::Value::Null) => None,
            Some(_) => Some(token16(script, "NetStackTokenValue")?),
        };

        let hashes = config
            .get("certHashes")
            .and_then(serde_json::Value::as_array)
            .filter(|entries| !entries.is_empty())
            .ok_or(RbxTransportJoinError::NoCertHashes)?;
        let mut cert_hashes = Vec::with_capacity(hashes.len());
        for entry in hashes {
            let text = entry.as_str().ok_or(RbxTransportJoinError::InvalidField {
                field: "NetStackConfig.certHashes",
                reason: "must be base64 strings",
            })?;
            let bytes = decode_base64(text).ok_or(RbxTransportJoinError::InvalidField {
                field: "NetStackConfig.certHashes",
                reason: "is not base64",
            })?;
            let hash: [u8; 32] =
                bytes
                    .as_slice()
                    .try_into()
                    .map_err(|_| RbxTransportJoinError::InvalidField {
                        field: "NetStackConfig.certHashes",
                        reason: "must decode to 32-byte SHA-256 hashes",
                    })?;
            cert_hashes.push(hash);
        }

        Ok(Some(Self {
            edge_address,
            edge_port,
            machine_address,
            server_port,
            token,
            sni_token,
            cert_hashes,
        }))
    }

    /// The public edge VIP the QUIC socket dials (§2.3).
    pub fn edge_address(&self) -> [u8; 4] {
        self.edge_address
    }

    /// The QUIC edge's UDP port (`NetStackPort`, §2.3).
    pub fn edge_port(&self) -> u16 {
        self.edge_port
    }

    /// The inner RCC IPv4 address carried in RUPP TLV2.
    pub fn machine_address(&self) -> [u8; 4] {
        self.machine_address
    }

    /// The inner RCC port carried in RUPP TLV2.
    pub fn server_port(&self) -> u16 {
        self.server_port
    }

    /// The RUPP TLV1 token (`TokenValue`). Session material.
    pub fn token(&self) -> &[u8; 16] {
        &self.token
    }

    /// The SHA-256 pins of the edge's DER certificate, in join order.
    pub fn cert_hashes(&self) -> &[[u8; 32]] {
        &self.cert_hashes
    }

    /// The SNI form the capture proves: the edge address itself
    /// (`rtcio-prefix.md` §4, `quic-transport.md` §4.3).
    pub fn sni_ip(&self) -> String {
        Ipv4Addr::from(self.edge_address).to_string()
    }

    /// The qdmux hostname form of `quic-transport.md` §2.3.
    ///
    /// The label is `{sni-token-hex}-{rcc-ipv4-hex}-{rcc-port-hex}.{vip-hex}`
    /// followed by [`QDMUX_SUFFIX`]. The first label uses
    /// `NetStackTokenValue` when the join carries one and `TokenValue`
    /// otherwise; the edge accepted either in live probes (§2.3, MED), and
    /// the live capture used the edge address instead (§4.3). It remains a
    /// fallback for a TLS failure.
    pub fn sni_hostname(&self) -> String {
        let token = self.sni_token.as_ref().unwrap_or(&self.token);
        let mut out = String::with_capacity(2 * 16 + 1 + 8 + 1 + 4 + 1 + 8 + QDMUX_SUFFIX.len());
        push_hex(&mut out, token);
        out.push('-');
        push_hex(&mut out, &self.machine_address);
        out.push('-');
        let port = self.server_port.to_be_bytes();
        push_hex(&mut out, &port);
        out.push('.');
        push_hex(&mut out, &self.edge_address);
        out.push_str(QDMUX_SUFFIX);
        out
    }

    /// Every SNI to try, qdmux hostname first.
    ///
    /// The hostname is first because it is the only form that produces a
    /// `server_name` extension (an IP literal yields no extension at all).
    pub fn sni_candidates(&self) -> [String; 2] {
        [self.sni_hostname(), self.sni_ip()]
    }

    /// Builds the `rbx-rtcio` client configuration for this join.
    ///
    /// The SNI is the qdmux hostname of `quic-transport.md` §2.3.
    ///
    /// An IP literal cannot be used: RFC 6066 forbids an IP address in
    /// `server_name`, and rustls omits the extension entirely when the name
    /// parses as an address, so a connection made that way carries no SNI at
    /// all. The edge routes on SNI. Use [`Self::client_config_with_sni`] to
    /// try the edge address as a fallback.
    ///
    /// The token in the returned configuration is copied once and redacted by
    /// `rbx-rtcio`'s `Debug`.
    pub fn client_config(&self, alpn: &[u8]) -> rbx_rtcio::config::ClientConfig {
        self.client_config_with_sni(&self.sni_hostname(), alpn)
    }

    /// Builds the client configuration with an explicit SNI.
    pub fn client_config_with_sni(
        &self,
        sni: &str,
        alpn: &[u8],
    ) -> rbx_rtcio::config::ClientConfig {
        rbx_rtcio::config::ClientConfig {
            edge_host: Ipv4Addr::from(self.edge_address).to_string(),
            edge_port: self.edge_port,
            token: self.token,
            token_version: 1,
            machine_address: self.machine_address,
            server_port: self.server_port,
            sni: sni.to_owned(),
            cert_hashes: self.cert_hashes.clone(),
            alpn: alpn.to_vec(),
        }
    }
}

/// How [`RuppEnvelope`] picks the RUPP TLV1 token after a server reply.
///
/// Two live observations disagree (`quic-transport.md` §3 versus
/// `rtcio-prefix.md` §6): one saw the edge go silent when the client adopted
/// the server token immediately, the other saw the official client adopt it
/// from its third Initial onward and continue. A traced probe resolved the
/// timing: adopting on the Retry itself silences the edge, while keeping the
/// join token through the post-Retry Initial and adopting after the server's
/// first non-Retry packet keeps it talking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TokenAdoption {
    /// Always send the join-time token with kind `0x01`.
    KeepJoinToken,
    /// Echo the server token as soon as any reply arrives, including the
    /// Retry. The live probe showed this silences the edge.
    AdoptServerToken,
    /// Keep the join token through the Retry, then echo the server's
    /// kind-`0x02` token after the first non-Retry server datagram.
    ///
    /// Default: the official client carries the kind-`0x02` token from the
    /// datagram after the Retry, and the edge stops accepting kind-`0x01`
    /// datagrams a few packets into the join (`rtcio-app.md` §8.14).
    #[default]
    AdoptServerTokenAfterFirstServerPacket,
    /// Keep the join token for every long-header packet (Initial, Retry
    /// handling and Handshake) and echo the server's kind-`0x02` token once
    /// 1-RTT packets begin.
    ///
    /// The edge issues the token on its Retry, which is also the first
    /// server datagram, so adopting it before the handshake finishes silences
    /// the edge (the two modes above). A short-header packet can only be sent
    /// once the handshake is complete, where the official client is observed
    /// carrying the kind-`0x02` token (`rtcio-prefix.md` §6), so the mode
    /// keeps the join token for everything the recovery/handshake needs and
    /// hands the post-handshake flow the token the edge issued for it.
    AdoptServerTokenForOneRtt,
}

impl TokenAdoption {
    /// The value reported by the live probe.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::KeepJoinToken => "keep-join-token",
            Self::AdoptServerToken => "adopt-server-token",
            Self::AdoptServerTokenAfterFirstServerPacket => "adopt-after-first-server-packet",
            Self::AdoptServerTokenForOneRtt => "adopt-for-one-rtt",
        }
    }

    /// Whether this policy echoes the server token once one is known.
    const fn adopts(self) -> bool {
        matches!(
            self,
            Self::AdoptServerToken
                | Self::AdoptServerTokenAfterFirstServerPacket
                | Self::AdoptServerTokenForOneRtt
        )
    }

    /// Whether the policy echoes the server token only for 1-RTT packets.
    const fn one_rtt_only(self) -> bool {
        matches!(self, Self::AdoptServerTokenForOneRtt)
    }
}

/// The RUPP envelope of `quic-transport.md` §3, for `rbx-rtcio`.
///
/// It writes the canonical 31-byte client header (token TLV plus the
/// `MachineAddress`/`ServerPort` endpoint TLV) and strips any RUPP header from
/// a received datagram. A bare datagram returns `None`, which `rbx-rtcio`
/// accepts defensively as an unwrapped QUIC packet.
pub struct RuppEnvelope {
    token: [u8; 16],
    adopted: Mutex<Option<[u8; 16]>>,
    endpoint: [u8; 6],
    adoption: TokenAdoption,
}

impl Drop for RuppEnvelope {
    fn drop(&mut self) {
        self.token.zeroize();
        if let Ok(adopted) = self.adopted.get_mut()
            && let Some(token) = adopted.as_mut()
        {
            token.zeroize();
        }
    }
}

impl fmt::Debug for RuppEnvelope {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RuppEnvelope")
            .field("token", &"<redacted>")
            .field("adopted", &"<redacted>")
            .field("adoption", &self.adoption)
            .field(
                "machine_address",
                &Ipv4Addr::from([
                    self.endpoint[0],
                    self.endpoint[1],
                    self.endpoint[2],
                    self.endpoint[3],
                ]),
            )
            .field(
                "server_port",
                &u16::from_be_bytes([self.endpoint[4], self.endpoint[5]]),
            )
            .finish()
    }
}

impl RuppEnvelope {
    /// Builds the envelope from a RUPP token and the inner endpoint value.
    pub fn new(token: [u8; 16], endpoint: [u8; 6]) -> Self {
        Self::with_adoption(token, endpoint, TokenAdoption::default())
    }

    /// Builds the envelope with an explicit token-adoption policy.
    pub fn with_adoption(token: [u8; 16], endpoint: [u8; 6], adoption: TokenAdoption) -> Self {
        Self {
            token,
            adopted: Mutex::new(None),
            endpoint,
            adoption,
        }
    }

    /// Builds the envelope from a parsed RbxTransport join.
    pub fn from_join(join: &RbxTransportJoin) -> Self {
        Self::from_join_with(join, TokenAdoption::default())
    }

    /// Builds the envelope from a join with an explicit token policy.
    pub fn from_join_with(join: &RbxTransportJoin, adoption: TokenAdoption) -> Self {
        Self::with_adoption(
            // The edge routes on the NetStack token: a kind-02 datagram that
            // echoes the server's token is accepted only with it
            // (`rtcio-app.md` §8.14).
            join.sni_token.unwrap_or(*join.token()),
            crate::roblox::rupp::RuppHeader::endpoint_value(
                join.machine_address(),
                // TLV2 carries the NetStack port, which is also the dialled
                // edge port; the official client's header names the same port
                // it connected to.
                join.edge_port(),
            ),
            adoption,
        )
    }

    /// The token and kind byte the next outbound datagram carries.
    ///
    /// `one_rtt` says whether the inner QUIC packet is a short-header (1-RTT)
    /// packet; only [`TokenAdoption::AdoptServerTokenForOneRtt`] consults it.
    fn outbound_token(&self, one_rtt: bool) -> ([u8; 16], u8) {
        if self.adoption.adopts()
            && (!self.adoption.one_rtt_only() || one_rtt)
            && let Some(token) = *self
                .adopted
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
        {
            return (token, 2);
        }
        (self.token, 1)
    }

    fn observe(&self, datagram: &[u8], declared: usize) {
        if !self.adoption.adopts() {
            return;
        }
        if self.adoption == TokenAdoption::AdoptServerTokenAfterFirstServerPacket
            && is_quic_retry(datagram, declared)
        {
            return;
        }
        if let Some(token) = server_token(datagram, declared) {
            *self
                .adopted
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(token);
        }
    }
}

/// Whether the wrapped QUIC datagram is a Retry (long header, type 3).
fn is_quic_retry(datagram: &[u8], declared: usize) -> bool {
    let Some(&first) = datagram.get(declared) else {
        return false;
    };
    first & 0x80 != 0 && (first >> 4) & 0x03 == 3
}

/// Extracts a server-issued kind-`0x02` token from RUPP TLVs.
fn server_token(datagram: &[u8], declared: usize) -> Option<[u8; 16]> {
    let mut offset = 4usize;
    while offset + 2 <= declared {
        let tag = datagram[offset];
        let length = usize::from(datagram[offset + 1]);
        let start = offset + 2;
        let end = start + length;
        if end > declared {
            return None;
        }
        if tag == TAG_TOKEN && length == TOKEN_VALUE_LEN as usize && datagram[start] == 2 {
            let mut token = [0u8; 16];
            token.copy_from_slice(&datagram[start + 1..end]);
            return Some(token);
        }
        offset = end;
    }
    None
}

impl EdgeEnvelope for RuppEnvelope {
    fn wrap(&self, inner: &[u8], out: &mut Vec<u8>) {
        debug_assert_eq!(RUPP_HEADER_BYTES, 31);
        // A long header sets bit 0x80; a 1-RTT (short-header) packet clears it.
        let one_rtt = inner.first().is_some_and(|first| first & 0x80 == 0);
        let (token, kind) = self.outbound_token(one_rtt);
        out.reserve(RUPP_HEADER_BYTES + inner.len());
        out.extend_from_slice(&RUPP_MARKER);
        out.extend_from_slice(&(RUPP_HEADER_BYTES as u16).to_be_bytes());
        out.extend_from_slice(&[TAG_TOKEN, TOKEN_VALUE_LEN, kind]);
        out.extend_from_slice(&token);
        out.extend_from_slice(&[TAG_ENDPOINT, ENDPOINT_VALUE_LEN]);
        out.extend_from_slice(&self.endpoint);
        out.extend_from_slice(inner);
    }

    fn unwrap<'q>(&self, datagram: &'q [u8]) -> Option<&'q [u8]> {
        // The reply direction may carry other TLVs; only the prefix, the
        // declared header length and the server token matter.
        if datagram.len() < 4 || datagram[..2] != RUPP_MARKER {
            return None;
        }
        let declared = u16::from_be_bytes([datagram[2], datagram[3]]) as usize;
        if !(4..=MAX_HEADER_BYTES).contains(&declared) || declared > datagram.len() {
            return None;
        }
        self.observe(datagram, declared);
        Some(&datagram[declared..])
    }
}

/// The `rbx-rtcio` operations [`RtcioTransport`] needs.
///
/// The split exists so the message transport is testable without a live QUIC
/// connection; [`RtcioConnection`] and [`rbx_rtcio::client::ReliableChannel`]
/// implement the two traits directly.
pub trait RtcioLink {
    /// Opens one reliable channel for an application.
    fn open_reliable(&self, app: u8, channel: u32) -> Result<Box<dyn RtcioSender>, RtcioError>;

    /// Reads the next connection event, or `None` on timeout.
    fn recv(&self, timeout: Duration) -> Result<Option<RtcioEvent>, RtcioError>;
}

/// The write half of one reliable RtcIo channel.
pub trait RtcioSender {
    /// Queues one payload; the channel applies the stream size prefix and
    /// writes it.
    fn send(&self, payload: &[u8]) -> Result<(), RtcioError>;

    /// Finishes the stream after the queued payloads.
    fn finish(&self) -> Result<(), RtcioError>;
}

impl RtcioLink for RtcioConnection {
    fn open_reliable(&self, app: u8, channel: u32) -> Result<Box<dyn RtcioSender>, RtcioError> {
        RtcioConnection::open_reliable(self, app, channel)
            .map(|channel| Box::new(channel) as Box<dyn RtcioSender>)
    }

    fn recv(&self, timeout: Duration) -> Result<Option<RtcioEvent>, RtcioError> {
        RtcioConnection::recv(self, timeout)
    }
}

impl RtcioSender for rbx_rtcio::client::ReliableChannel {
    fn send(&self, payload: &[u8]) -> Result<(), RtcioError> {
        rbx_rtcio::client::ReliableChannel::send(self, payload)
    }

    fn finish(&self) -> Result<(), RtcioError> {
        rbx_rtcio::client::ReliableChannel::finish(self)
    }
}

/// State of the RtcIo startup exchange (`rtcio-app.md` §5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RtcioHandshakeStage {
    /// Waiting for the peer's app-0 and app-4 control streams and startup messages.
    AwaitPeerControl,
    /// The data channel is open; queued session payloads may be sent.
    Ready,
}

impl RtcioHandshakeStage {
    /// The stage name used in logs and probe output.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AwaitPeerControl => "await-peer-control",
            Self::Ready => "ready",
        }
    }
}

/// A MegaReplicator item envelope hypothesis for the `0x90` join packet.
///
/// `rtcio-app.md` §8.3 records that our `0x90` goes onto the channel with no
/// item header. This is the diagnostic alternative: an eight-byte big-endian
/// `<item type u32> <sequence u32>` prefix (`8`/`0` by default) in front of
/// the classic packet. It is off unless asked for, because no capture has
/// shown the edge producing or expecting one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemWrapper {
    /// Item type written before the classic packet.
    pub item_type: u32,
    /// Item sequence number written after the type.
    pub sequence: u32,
}

impl ItemWrapper {
    /// The prefix value tested by default: item type `8`, sequence `0`.
    pub const JOIN_INFO: Self = Self {
        item_type: 8,
        sequence: 0,
    };

    /// The eight-byte prefix, followed by `payload`.
    pub fn wrap(self, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + payload.len());
        out.extend_from_slice(&self.item_type.to_be_bytes());
        out.extend_from_slice(&self.sequence.to_be_bytes());
        out.extend_from_slice(payload);
        out
    }
}

/// Optional diagnostic envelope for the RtcIo join.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RtcioHandshakeConfig {
    /// Wrap `0x90` in a MegaReplicator item envelope. `None` is the default.
    pub item_wrapper: Option<ItemWrapper>,
}

impl RtcioHandshakeConfig {
    /// Reads `RUSTBLOX_RTCIO_ITEM_WRAPPER=1` or `<type>:<sequence>`.
    pub fn from_env() -> Self {
        let mut config = Self::default();
        match std::env::var("RUSTBLOX_RTCIO_ITEM_WRAPPER").ok().as_deref() {
            None | Some("" | "0" | "off" | "false") => {}
            Some("1" | "true" | "on" | "90") => {
                config.item_wrapper = Some(ItemWrapper::JOIN_INFO);
            }
            Some(text) => {
                let mut parts = text.split(':');
                let item_type = parts
                    .next()
                    .and_then(|value| value.parse::<u32>().ok())
                    .unwrap_or(ItemWrapper::JOIN_INFO.item_type);
                let sequence = parts
                    .next()
                    .and_then(|value| value.parse::<u32>().ok())
                    .unwrap_or(ItemWrapper::JOIN_INFO.sequence);
                config.item_wrapper = Some(ItemWrapper {
                    item_type,
                    sequence,
                });
            }
        }
        config
    }
}

/// The reliable replication channels both peers open on a live join
/// (`rtcio-app.md` §8.14); 3, 5, 6 and 11 are the unreliable ones the edge
/// announces on `ctrl`.
pub const RELIABLE_CHANNELS: [u32; 10] = [0, 1, 2, 4, 7, 8, 9, 10, 12, 13];

/// The unreliable channels the official client announces on `ctrl`, as
/// `(app, channel, wire id)`, in its send order (`rtcio-app.md` §8.14).
pub const UNRELIABLE_ANNOUNCEMENTS: [(u8, u32, u32); 5] = [
    (APP_REPLICATION, 3, 2),
    (APP_CONTROL, 1, 10),
    (APP_REPLICATION, 5, 4),
    (APP_REPLICATION, 6, 6),
    (APP_REPLICATION, 11, 8),
];

/// A [`Transport`] over one RtcIo connection using reliable channel messages.
///
/// Construction sends startup on the app-0 and app-4 control streams.
/// Once both peer streams and startup messages arrive, the data stream's
/// own header opens the reliable channel (`rtcio-app.md` §5). Every
/// [`Transport::send`] becomes one size-prefixed message on the data channel;
/// every complete inbound message becomes one [`ReceivedDatagram`]. Inbound
/// data channels `0..=13` of the same application are accepted
/// (`rtcio-app.md` §7).
pub struct RtcioTransport {
    link: Box<dyn RtcioLink>,
    global_control: Box<dyn RtcioSender>,
    control: Box<dyn RtcioSender>,
    /// Present once both applications have exchanged startup.
    data: Option<Box<dyn RtcioSender>>,
    /// The data channel's stream, opened up front with the other reliable
    /// channels and promoted to `data` once the peer is ready.
    staged_data: Option<Box<dyn RtcioSender>>,
    /// The other reliable channels of the application, opened before the
    /// control streams as the official client does (`rtcio-app.md` §8.14).
    /// Held so their streams stay open.
    /// The other reliable channels opened up front. Their senders are held
    /// only to keep those streams open for the session: dropping one resets
    /// it, while the official client keeps every we opened.
    _open_channels: Vec<Box<dyn RtcioSender>>,
    peer: Address,
    app: u8,
    channel: u32,
    closed: bool,
    /// Session payloads queued until the handshake is ready.
    pending_sends: VecDeque<Vec<u8>>,
    /// Bit set of applications whose control stream the edge opened.
    peer_streams: u32,
    /// Bit set of applications whose `00 00` startup arrived.
    peer_startups: u32,
    /// Application disconnect code, when supplied by the peer.
    remote_reason: Option<i32>,
    /// The optional `0x90` item envelope.
    item_wrapper: Option<ItemWrapper>,
    /// When the control streams were opened, for probe timing logs.
    opened_at: Instant,
}

impl fmt::Debug for RtcioTransport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RtcioTransport")
            .field("peer", &self.peer)
            .field("app", &self.app)
            .field("channel", &self.channel)
            .field("closed", &self.closed)
            .field("stage", &self.handshake_stage())
            .field("queued", &self.pending_sends.len())
            .finish_non_exhaustive()
    }
}

impl RtcioTransport {
    /// Opens the control streams over `link` and returns the message
    /// transport with the handshake at
    /// [`RtcioHandshakeStage::AwaitPeerControl`].
    ///
    /// The knobs come from [`RtcioHandshakeConfig::from_env`]; use
    /// [`Self::open_with`] to pass them explicitly.
    ///
    /// # Errors
    ///
    /// Returns the RtcIo error when a control stream cannot be opened.
    pub fn open(
        link: Box<dyn RtcioLink>,
        peer: Address,
        app: u8,
        channel: u32,
    ) -> Result<Self, RtcioError> {
        Self::open_with(link, peer, app, channel, RtcioHandshakeConfig::from_env())
    }

    /// Opens the control streams over `link` with explicit handshake knobs.
    ///
    /// # Errors
    ///
    /// Returns the RtcIo error when a control stream cannot be opened.
    pub fn open_with(
        link: Box<dyn RtcioLink>,
        peer: Address,
        app: u8,
        channel: u32,
        config: RtcioHandshakeConfig,
    ) -> Result<Self, RtcioError> {
        // The official client opens its reliable data channels first, then
        // the two control streams (`rtcio-app.md` §8.14).
        let mut staged_data = None;
        let mut companions = Vec::new();
        for reliable in RELIABLE_CHANNELS {
            let sender = link.open_reliable(app, reliable)?;
            if reliable == channel {
                staged_data = Some(sender);
            } else {
                companions.push(sender);
            }
        }
        let staged_data = match staged_data {
            Some(sender) => sender,
            None => link.open_reliable(app, channel)?,
        };
        let control = link.open_reliable(app, CONTROL_CHANNEL_ID)?;
        let global_control = link.open_reliable(APP_CONTROL, CONTROL_CHANNEL_ID)?;
        control.send(&ControlMessage::STARTUP)?;
        global_control.send(&ControlMessage::STARTUP)?;
        // The official client announces its unreliable channels right after
        // the startups: app 0 channel 1 and replication channels 3, 5, 6, 11
        // (`rtcio-app.md` §8.14).
        let announce = std::env::var_os("RUSTBLOX_MATRIX_NO_UNRELIABLE").is_none();
        for (app_id, channel, wire) in UNRELIABLE_ANNOUNCEMENTS.into_iter().filter(|_| announce) {
            let mut message = vec![0x02, app_id];
            message.extend_from_slice(&channel.to_be_bytes());
            message.extend_from_slice(&wire.to_be_bytes());
            if app_id == APP_CONTROL {
                global_control.send(&message)?;
            } else if app_id == app {
                control.send(&message)?;
            }
        }
        Ok(Self {
            link,
            global_control,
            control,
            data: None,
            staged_data: Some(staged_data),
            _open_channels: companions,
            peer,
            app,
            channel,
            closed: false,
            pending_sends: VecDeque::new(),
            peer_streams: 0,
            peer_startups: 0,
            remote_reason: None,
            item_wrapper: config.item_wrapper,
            opened_at: Instant::now(),
        })
    }

    /// Opens the replication channels over a live connection.
    ///
    /// The data channel is [`GAME_CHANNEL`]; the join packet `0x8A` and every
    /// later session message travel on it (`rtcio-app.md` §8).
    pub fn from_connection(connection: RtcioConnection, peer: Address) -> Result<Self, RtcioError> {
        Self::open(Box::new(connection), peer, APP_REPLICATION, GAME_CHANNEL)
    }

    /// The application id this transport writes.
    pub fn app(&self) -> u8 {
        self.app
    }

    /// The data channel this transport writes.
    pub fn channel(&self) -> u32 {
        self.channel
    }

    /// The current handshake step.
    pub fn handshake_stage(&self) -> RtcioHandshakeStage {
        if self.data.is_some() {
            RtcioHandshakeStage::Ready
        } else {
            RtcioHandshakeStage::AwaitPeerControl
        }
    }

    /// Whether the data channel is open and queued session payloads may go.
    pub fn is_ready(&self) -> bool {
        self.data.is_some() && !self.closed
    }

    /// Queues one session message on the data channel.
    ///
    /// The message is held until the deferred handshake reaches
    /// [`RtcioHandshakeStage::Ready`].
    pub fn send_message(&mut self, payload: &[u8]) -> Result<(), TransportError> {
        if self.closed {
            return Err(TransportError::Closed);
        }
        if self.data.is_none() {
            self.pending_sends.push_back(payload.to_vec());
            return Ok(());
        }
        self.send_on(payload)
    }

    /// Open once, after a header and a startup message from each application.
    fn advance_handshake(&mut self) -> Result<(), TransportError> {
        let needed = (1u32 << APP_CONTROL) | (1u32 << self.app);
        if self.data.is_none() && self.peer_streams & self.peer_startups & needed == needed {
            self.data = self.staged_data.take();
            log::debug!(
                "rbx-net: rtcio data channel opened app={} channel={} after {} ms",
                self.app,
                self.channel,
                self.opened_at.elapsed().as_millis()
            );
            self.flush_pending()?;
        }
        Ok(())
    }

    /// Sends one payload, optionally wrapping the join-info packet.
    fn send_on(&mut self, payload: &[u8]) -> Result<(), TransportError> {
        let Some(data) = self.data.as_ref() else {
            return Err(TransportError::Rtcio(
                "the data channel is not open yet".to_owned(),
            ));
        };
        let wrapper = if payload.first() == Some(&0x90) {
            self.item_wrapper
        } else {
            None
        };
        if std::env::var_os("RUSTBLOX_MATRIX_TXFRAME").is_some() {
            eprintln!(
                "txframe len={} wrapped={}",
                payload.len(),
                wrapper.is_some()
            );
        }
        let result = match wrapper {
            Some(wrapper) => {
                log::debug!(
                    "rbx-net: rtcio tx wrapped 0x90 in 8 bytes type={} seq={}",
                    wrapper.item_type,
                    wrapper.sequence
                );
                data.send(&wrapper.wrap(payload))
            }
            None => data.send(payload),
        };
        result.map_err(|error| TransportError::Rtcio(error.to_string()))
    }

    /// Sends every queued session payload once the data channel is open.
    fn flush_pending(&mut self) -> Result<(), TransportError> {
        let mut first = true;
        while let Some(payload) = self.pending_sends.pop_front() {
            self.send_on(&payload)?;
            if first {
                log::debug!(
                    "rbx-net: rtcio first data sent after {} ms stage={}",
                    self.opened_at.elapsed().as_millis(),
                    self.handshake_stage().as_str()
                );
                first = false;
            }
        }
        Ok(())
    }

    /// Returns the next complete inbound message, or `None`.
    ///
    /// Both peer control headers and startup messages gate the data channel.
    pub fn receive_message(&mut self) -> Result<Option<Vec<u8>>, TransportError> {
        let mut remaining = usize::MAX;
        Ok(self.receive_channel(&mut remaining)?.map(|(_, data)| data))
    }

    // Count control and ignored events too: even a busy link with no game
    // payloads must yield to the session clock.
    fn receive_channel(
        &mut self,
        remaining: &mut usize,
    ) -> Result<Option<(u8, Vec<u8>)>, TransportError> {
        if self.closed {
            return Ok(None);
        }
        while *remaining > 0 {
            *remaining -= 1;
            match self.link.recv(Duration::ZERO) {
                Ok(Some(RtcioEvent::ChannelOpened {
                    app,
                    channel,
                    stream,
                })) => {
                    log::debug!(
                        "rbx-net: rtcio peer stream opened app={app} channel=0x{channel:08x} \
                         stream={stream}"
                    );
                    if channel == rbx_rtcio::channel::CONTROL_CHANNEL_SLOT
                        && (app == APP_CONTROL || app == self.app)
                    {
                        self.peer_streams |= 1u32 << app;
                        self.advance_handshake()?;
                    }
                }
                Ok(Some(RtcioEvent::ReliableData {
                    app,
                    channel,
                    stream,
                    data,
                })) => {
                    log::debug!(
                        "rbx-net: rtcio rx-channel app={app} channel=0x{channel:08x} \
                         stream={stream} len={}",
                        data.len()
                    );
                    if inbound_bytes_logged() {
                        log::debug!(
                            "rbx-net: rtcio rx-bytes app={app} channel=0x{channel:08x} \
                             head={}",
                            head_hex(&data, 64)
                        );
                    }
                    if app == self.app
                        && channel != rbx_rtcio::channel::CONTROL_CHANNEL_SLOT
                        && channel <= REPLICATION_MAX_CHANNEL
                    {
                        // REPLICATION_MAX_CHANNEL fits the session channel type.
                        return Ok(Some((channel as u8, data)));
                    }
                    if channel == rbx_rtcio::channel::CONTROL_CHANNEL_SLOT
                        && (app == APP_CONTROL || app == self.app)
                    {
                        match ControlMessage::decode(&data) {
                            Some(ControlMessage::Startup) => {
                                self.peer_startups |= 1u32 << app;
                                self.advance_handshake()?;
                            }
                            Some(ControlMessage::Close { domain, reason }) => {
                                log::warn!(
                                    "rbx-net: rtcio app={app} control close domain={domain} \
                                     (0x{domain:x}) reason={reason} (0x{reason:x}) is_disconnect={}",
                                    (0x100..=0x13f).contains(&domain)
                                );
                                self.record_close(domain, reason);
                                self.close();
                                return Err(TransportError::Closed);
                            }
                            _ => {}
                        }
                    }
                }
                Ok(Some(RtcioEvent::Datagram { .. })) => {}
                Ok(Some(RtcioEvent::ReliableClosed {
                    app,
                    channel,
                    stream,
                })) => {
                    log::debug!(
                        "rbx-net: rtcio peer stream closed app={app} channel=0x{channel:08x} \
                         stream={stream} after {} ms",
                        self.opened_at.elapsed().as_millis()
                    );
                }
                Ok(Some(RtcioEvent::ConnectionClosed {
                    application_code,
                    reason,
                })) => {
                    // QUIC close can overtake the matching control-stream payload.
                    if let Some(code) = application_code {
                        self.record_close((code >> 32) as u32, code as u32);
                    }
                    log::warn!(
                        "rbx-net: rtcio connection closed after {} ms stage={} reason={reason}",
                        self.opened_at.elapsed().as_millis(),
                        self.handshake_stage().as_str()
                    );
                    self.closed = true;
                    return Err(TransportError::Closed);
                }
                Ok(None) => return Ok(None),
                Err(error) => return Err(TransportError::Rtcio(error.to_string())),
            }
        }
        Ok(None)
    }

    fn record_close(&mut self, domain: u32, reason: u32) {
        if (0x100..=0x13f).contains(&domain) {
            self.remote_reason = Some(reason as i32);
        }
    }
}

impl Transport for RtcioTransport {
    fn send(&mut self, _now_ms: u64, _to: Address, datagram: &[u8]) -> Result<(), TransportError> {
        self.send_message(datagram)
    }

    fn receive(&mut self, _now_ms: u64) -> Result<Option<ReceivedDatagram>, TransportError> {
        let message = self.receive_message()?;
        if std::env::var_os("RUSTBLOX_MATRIX_TXFRAME").is_some()
            && let Some(bytes) = message.as_deref()
        {
            eprintln!(
                "rxmsg id=0x{:02x} len={}",
                bytes.first().copied().unwrap_or(0),
                bytes.len()
            );
        }
        Ok(message.map(|bytes| ReceivedDatagram {
            from: self.peer,
            bytes,
        }))
    }

    fn close(&mut self) {
        self.closed = true;
        self.pending_sends.clear();
        if let Some(data) = &self.data {
            let _ = data.finish();
        }
        let _ = self.control.finish();
        let _ = self.global_control.finish();
    }
}

/// Logs one application packet's id and length, never its payload.
fn log_packet(direction: &str, payload: &[u8]) {
    if let Some((&id, _)) = payload.split_first() {
        log::debug!(
            "rbx-net: rtcio {direction} id=0x{id:02x} len={}",
            payload.len()
        );
    }
}

/// Whether inbound application bytes are copied into the debug log.
///
/// Off by default: server payloads are application data, and a live run only
/// wants the head when it is explicitly probing for a reply.
fn inbound_bytes_logged() -> bool {
    matches!(
        std::env::var("RUSTBLOX_RTCIO_LOG_BYTES").ok().as_deref(),
        Some("1" | "true" | "on")
    )
}

/// The first `limit` bytes of `bytes` as lowercase hex.
fn head_hex(bytes: &[u8], limit: usize) -> String {
    let end = bytes.len().min(limit);
    let mut out = String::with_capacity(end * 2);
    push_hex(&mut out, &bytes[..end]);
    out
}

/// The session driver that presents [`RtcioTransport`] as `rbx-raknet` events.
///
/// The client join state machine consumes `RakNetEvent`s: `Connected` starts
/// the join, `Message` carries an application packet and `Disconnected` ends
/// the session. RtcIo supplies the reliable ordered stream itself, so this
/// wire emits `Connected` once the channels are open and one
/// `ReliableOrdered` message per channel message. It has no timers.
pub struct RtcioClientWire {
    transport: RtcioTransport,
    pending: VecDeque<RakNetEvent>,
    started: bool,
    closing: bool,
    received: u64,
}

impl fmt::Debug for RtcioClientWire {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RtcioClientWire")
            .field("transport", &self.transport)
            .field("started", &self.started)
            .field("closing", &self.closing)
            .field("received", &self.received)
            .finish()
    }
}

impl RtcioClientWire {
    /// Wraps an opened message transport.
    pub fn new(transport: RtcioTransport) -> Self {
        Self {
            transport,
            pending: VecDeque::new(),
            started: false,
            closing: false,
            received: 0,
        }
    }

    /// Emits `Connected` and reports the session as ready. Idempotent.
    pub fn start(&mut self) {
        if self.started {
            return;
        }
        self.started = true;
        self.pending.push_back(RakNetEvent::Connected);
    }

    const EVENT_BATCH: usize = 1024;
    const BYTE_BATCH: usize = 4 * 1024 * 1024;

    /// Reads a bounded batch of channel events, preserving channel identity.
    ///
    /// The byte budget is soft: a complete message is never split or dropped.
    /// These are local scheduling limits, not peer-negotiated protocol values.
    pub fn receive(&mut self) -> Result<(), TransportError> {
        if self.closing {
            return Ok(());
        }
        let mut remaining = Self::EVENT_BATCH;
        let mut bytes = 0;
        while remaining > 0 && bytes < Self::BYTE_BATCH {
            match self.transport.receive_channel(&mut remaining) {
                Ok(Some((channel, payload))) => {
                    log_packet("rx", &payload);
                    bytes += payload.len();
                    self.received = self.received.saturating_add(1);
                    self.pending.push_back(RakNetEvent::Message {
                        reliability: Reliability::ReliableOrdered,
                        channel,
                        payload,
                    });
                }
                Ok(None) => return Ok(()),
                Err(TransportError::Closed) => {
                    self.closing = true;
                    self.pending
                        .push_back(RakNetEvent::Disconnected(DisconnectReason::Remote {
                            reason: self.transport.remote_reason,
                        }));
                    return Ok(());
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// RtcIo has no RakNet timers.
    pub fn poll(&mut self) {}

    /// Queues one application packet on the data channel.
    pub fn send(&mut self, payload: &[u8]) -> Result<(), TransportError> {
        if !self.started {
            return Err(TransportError::Closed);
        }
        log_packet("tx", payload);
        self.transport.send_message(payload)
    }

    /// The RtcIo path has no unreliable channel open; the packet uses the
    /// reliable data channel (`rtcio-app.md` §15 Q5 leaves the unreliable
    /// wire format OPEN).
    pub fn send_unreliable(&mut self, payload: &[u8]) -> Result<(), TransportError> {
        self.send(payload)
    }

    /// Finishes the data and control streams.
    pub fn close(&mut self, reason: Option<i32>) {
        if self.closing {
            return;
        }
        self.closing = true;
        self.transport.close();
        self.pending
            .push_back(RakNetEvent::Disconnected(DisconnectReason::Local {
                reason,
            }));
    }

    /// The wire state the session uses for its terminal check.
    pub fn state(&self) -> State {
        if self.closing {
            State::Closing
        } else if self.started {
            State::Connected
        } else {
            State::Connecting
        }
    }

    /// RtcIo does not negotiate a RakNet MTU.
    pub fn mtu(&self) -> Option<u16> {
        None
    }

    /// Drains the events produced by the transport.
    pub fn take_events(&mut self) -> Vec<RakNetEvent> {
        self.pending.drain(..).collect()
    }

    /// Application packets this wire has delivered to the session.
    pub fn received_messages(&self) -> u64 {
        self.received
    }
}

fn json_u16(value: &serde_json::Value, field: &'static str) -> Result<u16, RbxTransportJoinError> {
    value
        .as_u64()
        .and_then(|number| u16::try_from(number).ok())
        .ok_or(RbxTransportJoinError::InvalidField {
            field,
            reason: "must be a port from 0 to 65535",
        })
}

fn ipv4(text: &str, field: &'static str) -> Result<[u8; 4], RbxTransportJoinError> {
    Ipv4Addr::from_str(text)
        .map(|address| address.octets())
        .map_err(|_| RbxTransportJoinError::InvalidField {
            field,
            reason: "must be a dotted IPv4 address",
        })
}

fn token16(
    script: &serde_json::Value,
    field: &'static str,
) -> Result<[u8; 16], RbxTransportJoinError> {
    let text = script
        .get(field)
        .and_then(serde_json::Value::as_str)
        .ok_or(RbxTransportJoinError::MissingField(field))?;
    let bytes = decode_base64(text).ok_or(RbxTransportJoinError::InvalidField {
        field,
        reason: "is not base64",
    })?;
    bytes
        .as_slice()
        .try_into()
        .map_err(|_| RbxTransportJoinError::InvalidField {
            field,
            reason: "must decode to 16 bytes",
        })
}

fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let engine = base64::engine::general_purpose::STANDARD;
    engine
        .decode(text.trim())
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(text.trim()))
        .ok()
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) =
                (hex_digit(bytes[index + 1]), hex_digit(bytes[index + 2]))
        {
            out.push(high << 4 | low);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn push_hex(out: &mut String, bytes: &[u8]) {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    for byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;

    use serde_json::json;

    use super::*;
    use crate::roblox::rupp::RuppHeader;

    fn token(text: u8) -> String {
        base64::engine::general_purpose::STANDARD.encode([text; 16])
    }

    fn cert_hash(text: u8) -> String {
        base64::engine::general_purpose::STANDARD.encode([text; 32])
    }

    fn percent_encode(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        for byte in text.bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                out.push(char::from(byte));
            } else {
                out.push_str(&format!("%{byte:02X}"));
            }
        }
        out
    }

    fn config_json(port: u16) -> String {
        json!({
            "pubKey": cert_hash(0x33),
            "port": port,
            "caps": base64::engine::general_purpose::STANDARD.encode([0x44u8; 12]),
            "certHashes": [cert_hash(0x55)]
        })
        .to_string()
    }

    fn join_script(port: u16) -> serde_json::Value {
        json!({
            "UdmuxEndpoints": [{"Address": "128.116.5.33", "Port": 52256}],
            "NetStackPort": port,
            "NetStackTokenValue": token(0x99),
            "TokenValue": token(0x11),
            "MachineAddress": "10.206.17.140",
            "ServerPort": 52256,
            "NetStackConfig": percent_encode(&config_json(port))
        })
    }

    #[test]
    fn the_join_fields_become_a_client_configuration() {
        let join = RbxTransportJoin::from_script(&join_script(59042))
            .expect("join")
            .expect("advertised");
        assert_eq!(join.edge_address(), [128, 116, 5, 33]);
        assert_eq!(join.edge_port(), 59042);
        assert_eq!(join.machine_address(), [10, 206, 17, 140]);
        assert_eq!(join.server_port(), 52256);
        assert_eq!(join.token(), &[0x11; 16]);
        assert_eq!(join.cert_hashes(), &[[0x55; 32]]);
        let config = join.client_config(RTCIO_ALPN);
        assert_eq!(config.edge_host, "128.116.5.33");
        assert_eq!(config.edge_port, 59042);
        assert_eq!(config.token, [0x11; 16]);
        assert_eq!(config.token_version, 1);
        assert_eq!(config.machine_address, [10, 206, 17, 140]);
        assert_eq!(config.server_port, 52256);
        assert_eq!(config.cert_hashes, vec![[0x55; 32]]);
        assert_eq!(config.alpn, b"rbx-rtcio".to_vec());
        // An IP literal produces no server_name extension (RFC 6066), so the
        // qdmux hostname is what the ClientHello must carry.
        assert_eq!(
            config.sni,
            "99999999999999999999999999999999-0ace118c-cc20.80740521.qdmux.roblox.com"
        );
        assert_eq!(
            join.sni_hostname(),
            "99999999999999999999999999999999-0ace118c-cc20.80740521.qdmux.roblox.com"
        );
        assert_eq!(
            join.sni_candidates(),
            [
                "99999999999999999999999999999999-0ace118c-cc20.80740521.qdmux.roblox.com"
                    .to_owned(),
                "128.116.5.33".to_owned()
            ]
        );
    }

    #[test]
    fn the_rupp_token_is_token_value_not_the_sni_token() {
        let join = RbxTransportJoin::from_script(&join_script(59042))
            .expect("join")
            .expect("advertised");
        assert_eq!(join.client_config(RTCIO_ALPN).token, [0x11; 16]);
    }

    #[test]
    fn without_netstack_token_value_the_sni_uses_token_value() {
        let mut script = join_script(59042);
        script
            .as_object_mut()
            .expect("object")
            .remove("NetStackTokenValue");
        let join = RbxTransportJoin::from_script(&script)
            .expect("join")
            .expect("advertised");
        assert!(join.sni_hostname().starts_with(&"11".repeat(16)));
    }

    #[test]
    fn a_missing_netstack_port_falls_back_to_the_config_port() {
        let mut script = join_script(59042);
        script
            .as_object_mut()
            .expect("object")
            .remove("NetStackPort");
        let join = RbxTransportJoin::from_script(&script)
            .expect("join")
            .expect("advertised");
        assert_eq!(join.edge_port(), 59042);
    }

    #[test]
    fn a_raknet_join_without_netstack_fields_is_not_enabled() {
        let script = json!({
            "TokenValue": token(0x11),
            "MachineAddress": "10.206.17.140",
            "ServerPort": 52256
        });
        assert!(
            RbxTransportJoin::from_script(&script)
                .expect("join")
                .is_none()
        );
    }

    #[test]
    fn missing_and_malformed_fields_are_typed() {
        let mut script = join_script(59042);
        script
            .as_object_mut()
            .expect("object")
            .remove("MachineAddress");
        assert_eq!(
            RbxTransportJoin::from_script(&script).expect_err("missing"),
            RbxTransportJoinError::MissingField("MachineAddress")
        );

        let mut script = join_script(59042);
        script["TokenValue"] = json!("not base64");
        assert!(matches!(
            RbxTransportJoin::from_script(&script),
            Err(RbxTransportJoinError::InvalidField {
                field: "TokenValue",
                ..
            })
        ));

        let mut script = join_script(59042);
        script["UdmuxEndpoints"] = json!([]);
        assert_eq!(
            RbxTransportJoin::from_script(&script).expect_err("udmux"),
            RbxTransportJoinError::MissingField("UdmuxEndpoints[0]")
        );
    }

    #[test]
    fn a_missing_cert_hash_list_is_typed() {
        let mut script = join_script(59042);
        let config = json!({"port": 59042, "certHashes": []}).to_string();
        script["NetStackConfig"] = json!(percent_encode(&config));
        assert_eq!(
            RbxTransportJoin::from_script(&script).expect_err("hashes"),
            RbxTransportJoinError::NoCertHashes
        );
    }

    #[test]
    fn debug_never_prints_the_token_or_the_sni() {
        let join = RbxTransportJoin::from_script(&join_script(59042))
            .expect("join")
            .expect("advertised");
        let text = format!("{join:?}");
        assert!(!text.contains(&"11".repeat(16)));
        assert!(!text.contains("qdmux"));
        assert!(!text.contains("99999999"));
    }

    #[test]
    fn the_rupp_envelope_writes_the_canonical_header() {
        let join = RbxTransportJoin::from_script(&join_script(59042))
            .expect("join")
            .expect("advertised");
        let envelope = RuppEnvelope::from_join(&join);
        let mut out = Vec::new();
        envelope.wrap(b"QUIC", &mut out);
        assert_eq!(out.len(), 31 + 4);
        assert_eq!(&out[..4], &[0x01, 0x00, 0x00, 0x1f]);
        assert_eq!(&out[4..6], &[0x01, 0x11]);
        assert_eq!(out[6], 1);
        assert_eq!(&out[7..23], &[0x99; 16]);
        assert_eq!(&out[23..25], &[0x02, 0x06]);
        assert_eq!(&out[25..31], &[10, 206, 17, 140, 0xe6, 0xa2]);
        assert_eq!(&out[31..], b"QUIC");
        assert_eq!(envelope.unwrap(&out), Some(b"QUIC".as_slice()));
        let (header, payload) = RuppHeader::decode(&out).expect("decode");
        assert_eq!(header.token_version, 1);
        assert_eq!(header.token, [0x99; 16]);
        assert_eq!(payload, b"QUIC");
    }

    #[test]
    fn a_bare_or_truncated_datagram_is_not_unwrapped() {
        let envelope = RuppEnvelope::new([0x11; 16], [10, 0, 0, 1, 0, 80]);
        assert_eq!(envelope.unwrap(b"QUIC"), None);
        assert_eq!(envelope.unwrap(&[0x01, 0x00, 0x00]), None);
        assert_eq!(envelope.unwrap(&[0x01, 0x00, 0x00, 0x1f]), None);
        assert_eq!(
            envelope.unwrap(&[0x01, 0x00, 0x00, 0x04]),
            Some(b"".as_slice())
        );
    }

    #[test]
    fn the_envelope_can_adopt_the_server_token_after_a_reply() {
        let endpoint = [10, 0, 0, 1, 0, 80];
        let envelope =
            RuppEnvelope::with_adoption([0x11; 16], endpoint, TokenAdoption::AdoptServerToken);
        // A server Retry-shaped header: TLV1 kind 2, no endpoint TLV.
        let mut retry = vec![0x01, 0x00, 0x00, 0x17, 0x01, 0x11, 0x02];
        retry.extend_from_slice(&[0x77; 16]);
        retry.push(0x00);
        assert_eq!(envelope.unwrap(&retry), Some(&[0x00][..]));
        let mut out = Vec::new();
        envelope.wrap(b"x", &mut out);
        assert_eq!(out[6], 2);
        assert_eq!(&out[7..23], &[0x77; 16]);
    }

    #[test]
    fn the_envelope_can_keep_the_join_token_forever() {
        let endpoint = [10, 0, 0, 1, 0, 80];
        let envelope =
            RuppEnvelope::with_adoption([0x11; 16], endpoint, TokenAdoption::KeepJoinToken);
        let mut retry = vec![0x01, 0x00, 0x00, 0x17, 0x01, 0x11, 0x02];
        retry.extend_from_slice(&[0x77; 16]);
        retry.push(0xf0);
        assert!(envelope.unwrap(&retry).is_some());
        let mut out = Vec::new();
        envelope.wrap(b"x", &mut out);
        assert_eq!(out[6], 1);
        assert_eq!(&out[7..23], &[0x11; 16]);
    }

    #[test]
    fn the_default_adopts_the_server_token_after_its_first_packet() {
        let endpoint = [10, 0, 0, 1, 0, 80];
        let envelope = RuppEnvelope::new([0x11; 16], endpoint);
        // A Retry carries the kind-2 token but must not be adopted yet.
        let mut retry = vec![0x01, 0x00, 0x00, 0x17, 0x01, 0x11, 0x02];
        retry.extend_from_slice(&[0x77; 16]);
        retry.push(0xf0);
        assert!(envelope.unwrap(&retry).is_some());
        let mut out = Vec::new();
        envelope.wrap(b"x", &mut out);
        assert_eq!(out[6], 1);
        assert_eq!(&out[7..23], &[0x11; 16]);

        // The server's Initial is its first non-Retry packet, so the token it
        // carries is echoed from the next datagram on — what the official
        // client does, and what the edge accepts past the few kind-01 packets
        // it forwards (`rtcio-app.md` §8.14).
        let mut initial = vec![0x01, 0x00, 0x00, 0x17, 0x01, 0x11, 0x02];
        initial.extend_from_slice(&[0x77; 16]);
        initial.push(0xc6);
        assert!(envelope.unwrap(&initial).is_some());
        let mut out = Vec::new();
        envelope.wrap(b"x", &mut out);
        assert_eq!(out[6], 2);
        assert_eq!(&out[7..23], &[0x77; 16]);
    }

    #[test]
    fn the_one_rtt_policy_keeps_the_join_token_until_the_handshake_ends() {
        let endpoint = [10, 0, 0, 1, 0, 80];
        let envelope = RuppEnvelope::with_adoption(
            [0x11; 16],
            endpoint,
            TokenAdoption::AdoptServerTokenForOneRtt,
        );
        // The Retry issues the server token; it is recorded but not used yet.
        let mut retry = vec![0x01, 0x00, 0x00, 0x17, 0x01, 0x11, 0x02];
        retry.extend_from_slice(&[0x77; 16]);
        retry.push(0x00);
        assert_eq!(envelope.unwrap(&retry), Some(&[0x00][..]));

        // Long-header packets (Initial 0xc0, Handshake 0xe0) keep the join
        // token, which is what lets the handshake complete.
        for first in [0xc0u8, 0xe0u8] {
            let mut out = Vec::new();
            envelope.wrap(&[first, 0x00, 0x00, 0x00], &mut out);
            assert_eq!(out[6], 1, "long header 0x{first:02x} adopted too early");
            assert_eq!(&out[7..23], &[0x11; 16]);
        }

        // A short-header (1-RTT) packet carries the server token.
        let mut out = Vec::new();
        envelope.wrap(&[0x40, 0x00, 0x00, 0x00], &mut out);
        assert_eq!(out[6], 2);
        assert_eq!(&out[7..23], &[0x77; 16]);
    }

    #[test]
    fn the_one_rtt_policy_falls_back_to_the_join_token_without_a_server_token() {
        let envelope = RuppEnvelope::with_adoption(
            [0x11; 16],
            [10, 0, 0, 1, 0, 80],
            TokenAdoption::AdoptServerTokenForOneRtt,
        );
        let mut out = Vec::new();
        envelope.wrap(&[0x40, 0x00, 0x00, 0x00], &mut out);
        assert_eq!(out[6], 1);
        assert_eq!(&out[7..23], &[0x11; 16]);
    }

    #[test]
    fn the_envelope_debug_never_prints_the_token() {
        let envelope = RuppEnvelope::new([0xab; 16], [10, 0, 0, 1, 0, 80]);
        assert!(!format!("{envelope:?}").contains(&"ab".repeat(16)));
    }

    #[derive(Default)]
    struct FakeState {
        opened: RefCell<Vec<(u8, u32)>>,
        sent: RefCell<Vec<(u8, u32, Vec<u8>)>>,
        events: RefCell<VecDeque<RtcioEvent>>,
    }

    #[derive(Clone, Default)]
    struct FakeLink {
        state: Rc<FakeState>,
    }

    struct FakeSender {
        state: Rc<FakeState>,
        app: u8,
        channel: u32,
    }

    impl RtcioSender for FakeSender {
        fn send(&self, payload: &[u8]) -> Result<(), RtcioError> {
            self.state
                .sent
                .borrow_mut()
                .push((self.app, self.channel, payload.to_vec()));
            Ok(())
        }

        fn finish(&self) -> Result<(), RtcioError> {
            Ok(())
        }
    }

    impl RtcioLink for FakeLink {
        fn open_reliable(&self, app: u8, channel: u32) -> Result<Box<dyn RtcioSender>, RtcioError> {
            self.state.opened.borrow_mut().push((app, channel));
            Ok(Box::new(FakeSender {
                state: Rc::clone(&self.state),
                app,
                channel,
            }))
        }

        fn recv(&self, _timeout: Duration) -> Result<Option<RtcioEvent>, RtcioError> {
            Ok(self.state.events.borrow_mut().pop_front())
        }
    }

    fn peer() -> Address {
        Address::V4 {
            address: [128, 116, 5, 33],
            port: 59042,
        }
    }

    fn open_test(link: FakeLink) -> RtcioTransport {
        RtcioTransport::open_with(
            Box::new(link),
            peer(),
            APP_REPLICATION,
            GAME_CHANNEL,
            RtcioHandshakeConfig::default(),
        )
        .expect("open")
    }

    /// Delivers the edge's own app-0 and app-4 uni control streams and the
    /// two 2-byte `00 00` acks (`80 00 00 02 00 00` framing).
    fn push_peer_controls(state: &FakeState) {
        let mut events = state.events.borrow_mut();
        for (index, app) in [APP_CONTROL, APP_REPLICATION].into_iter().enumerate() {
            events.push_back(RtcioEvent::ChannelOpened {
                app,
                channel: rbx_rtcio::channel::CONTROL_CHANNEL_SLOT,
                stream: 2 + index as u64 * 4,
            });
            events.push_back(RtcioEvent::ReliableData {
                app,
                channel: rbx_rtcio::channel::CONTROL_CHANNEL_SLOT,
                stream: 2 + index as u64 * 4,
                data: vec![0x00, 0x00],
            });
        }
    }

    #[test]
    fn opening_opens_the_two_control_streams_and_waits() {
        let link = FakeLink::default();
        let state = Rc::clone(&link.state);
        let transport = open_test(link);
        // The ten reliable channels are opened up front, then both control
        // streams (rtcio-app.md §8.14).
        let mut expected = vec![
            (APP_REPLICATION, 0),
            (APP_REPLICATION, 1),
            (APP_REPLICATION, 2),
            (APP_REPLICATION, 4),
            (APP_REPLICATION, 7),
            (APP_REPLICATION, 8),
            (APP_REPLICATION, 9),
            (APP_REPLICATION, 10),
            (APP_REPLICATION, 12),
            (APP_REPLICATION, 13),
        ];
        expected.push((APP_REPLICATION, CONTROL_CHANNEL_ID));
        expected.push((APP_CONTROL, CONTROL_CHANNEL_ID));
        assert_eq!(state.opened.borrow().as_slice(), expected.as_slice());
        let sent = state.sent.borrow();
        assert_eq!(
            &sent[..2],
            &[
                (APP_REPLICATION, CONTROL_CHANNEL_ID, vec![0, 0]),
                (APP_CONTROL, CONTROL_CHANNEL_ID, vec![0, 0])
            ]
        );
        assert_eq!(sent.len(), 2 + UNRELIABLE_ANNOUNCEMENTS.len());
        assert_eq!(
            transport.handshake_stage(),
            RtcioHandshakeStage::AwaitPeerControl
        );
        assert_eq!(transport.app(), APP_REPLICATION);
        assert_eq!(transport.channel(), GAME_CHANNEL);
    }

    #[test]
    fn data_waits_for_both_peer_streams_and_both_startups() {
        let link = FakeLink::default();
        let state = Rc::clone(&link.state);
        let mut transport = open_test(link);
        transport.send_message(&[0x8a, 1, 2]).expect("queue");

        // The app-0 stream and ack and the app-4 stream are not enough.
        {
            let mut events = state.events.borrow_mut();
            events.push_back(RtcioEvent::ChannelOpened {
                app: APP_CONTROL,
                channel: rbx_rtcio::channel::CONTROL_CHANNEL_SLOT,
                stream: 2,
            });
            events.push_back(RtcioEvent::ReliableData {
                app: APP_CONTROL,
                channel: rbx_rtcio::channel::CONTROL_CHANNEL_SLOT,
                stream: 2,
                data: vec![0x00, 0x00],
            });
            events.push_back(RtcioEvent::ChannelOpened {
                app: APP_REPLICATION,
                channel: rbx_rtcio::channel::CONTROL_CHANNEL_SLOT,
                stream: 6,
            });
        }
        assert_eq!(transport.receive_message().expect("partial"), None);
        assert_eq!(
            transport.handshake_stage(),
            RtcioHandshakeStage::AwaitPeerControl
        );
        assert_eq!(
            state.sent.borrow().len(),
            2 + UNRELIABLE_ANNOUNCEMENTS.len()
        );
        assert_eq!(state.opened.borrow().len(), 12);

        // The app-4 ack completes the gate.
        state
            .events
            .borrow_mut()
            .push_back(RtcioEvent::ReliableData {
                app: APP_REPLICATION,
                channel: rbx_rtcio::channel::CONTROL_CHANNEL_SLOT,
                stream: 6,
                data: vec![0x00, 0x00],
            });
        assert_eq!(transport.receive_message().expect("gate"), None);
        assert_eq!(transport.handshake_stage(), RtcioHandshakeStage::Ready);
        assert_eq!(state.opened.borrow().len(), 12);
        let sent = state.sent.borrow();
        assert_eq!(
            sent.len(),
            2 + UNRELIABLE_ANNOUNCEMENTS.len() + 1,
            "two startups, the announcements and the queued join"
        );
        assert_eq!(
            sent.last()
                .map(|(_, channel, payload)| (*channel, payload.clone())),
            Some((1, vec![0x8a, 1, 2]))
        );
    }

    #[test]
    fn a_control_close_cannot_release_the_join_and_reports_the_disconnect_reason() {
        let link = FakeLink::default();
        let state = Rc::clone(&link.state);
        let mut wire = RtcioClientWire::new(open_test(link));
        wire.start();
        wire.send(&[0x90]).expect("queue");
        push_peer_controls(&state);
        state.events.borrow_mut().pop_back();
        state
            .events
            .borrow_mut()
            .push_back(RtcioEvent::ReliableData {
                app: APP_REPLICATION,
                channel: rbx_rtcio::channel::CONTROL_CHANNEL_SLOT,
                stream: 6,
                data: vec![1, 8, 0, 0, 1, 1, 0, 0, 1, 1],
            });
        wire.receive().expect("receive");
        assert_eq!(state.opened.borrow().len(), 12);
        assert_eq!(
            state.sent.borrow().len(),
            2 + UNRELIABLE_ANNOUNCEMENTS.len()
        );
        assert_eq!(
            wire.take_events(),
            vec![
                RakNetEvent::Connected,
                RakNetEvent::Disconnected(DisconnectReason::Remote { reason: Some(257) })
            ]
        );
    }

    #[test]
    fn the_item_wrapper_is_off_by_default() {
        let link = FakeLink::default();
        let state = Rc::clone(&link.state);
        let mut transport = open_test(link);
        push_peer_controls(&state);
        transport.receive_message().expect("handshake");
        transport.send_message(&[0x90, 0x01]).expect("send");
        let sent = state.sent.borrow();
        assert_eq!(
            sent.last().map(|(_, _, payload)| payload.clone()),
            Some(vec![0x90, 0x01])
        );
    }

    #[test]
    fn the_item_wrapper_prefixes_only_the_join_info_packet() {
        let link = FakeLink::default();
        let state = Rc::clone(&link.state);
        let mut transport = RtcioTransport::open_with(
            Box::new(link),
            peer(),
            APP_REPLICATION,
            GAME_CHANNEL,
            RtcioHandshakeConfig {
                item_wrapper: Some(ItemWrapper::JOIN_INFO),
            },
        )
        .expect("open");
        push_peer_controls(&state);
        transport.receive_message().expect("handshake");
        transport.send_message(&[0x90, 0xaa]).expect("0x90");
        transport.send_message(&[0x8a, 0xbb]).expect("0x8a");
        let sent = state.sent.borrow();
        assert_eq!(
            sent[sent.len() - 2].2,
            vec![0x00, 0x00, 0x00, 0x08, 0x00, 0x00, 0x00, 0x00, 0x90, 0xaa]
        );
        assert_eq!(sent[sent.len() - 1].2, vec![0x8a, 0xbb]);
    }

    #[test]
    fn an_inbound_channel_message_is_one_transport_message() {
        let link = FakeLink::default();
        let state = Rc::clone(&link.state);
        let mut transport = open_test(link);
        {
            let mut events = state.events.borrow_mut();
            events.push_back(RtcioEvent::ReliableData {
                app: APP_REPLICATION,
                channel: 0,
                stream: 11,
                data: vec![0x8a, 0x01],
            });
            events.push_back(RtcioEvent::ReliableData {
                app: APP_REPLICATION,
                channel: 1,
                stream: 11,
                data: vec![0x8d, 0x02],
            });
            // Control-stream messages are not session packets.
            events.push_back(RtcioEvent::ReliableData {
                app: APP_REPLICATION,
                channel: rbx_rtcio::channel::CONTROL_CHANNEL_SLOT,
                stream: 6,
                data: vec![0, 0],
            });
        }
        assert_eq!(
            transport.receive_message().expect("ch0"),
            Some(vec![0x8a, 0x01])
        );
        assert_eq!(
            transport.receive_message().expect("ch1"),
            Some(vec![0x8d, 0x02])
        );
        assert_eq!(transport.receive_message().expect("empty"), None);
    }

    #[test]
    fn a_quic_application_close_alone_preserves_the_remote_reason() {
        let link = FakeLink::default();
        let state = Rc::clone(&link.state);
        let mut wire = RtcioClientWire::new(open_test(link));
        wire.start();
        state
            .events
            .borrow_mut()
            .push_back(RtcioEvent::ConnectionClosed {
                application_code: Some(0x101_0000_0101),
                reason: String::new(),
            });
        wire.receive().expect("receive");
        assert_eq!(
            wire.take_events(),
            vec![
                RakNetEvent::Connected,
                RakNetEvent::Disconnected(DisconnectReason::Remote { reason: Some(257) })
            ]
        );
    }

    #[test]
    fn a_closed_connection_is_a_closed_transport() {
        let link = FakeLink::default();
        let state = Rc::clone(&link.state);
        let mut transport = open_test(link);
        state
            .events
            .borrow_mut()
            .push_back(RtcioEvent::ConnectionClosed {
                application_code: None,
                reason: "closed".to_owned(),
            });
        assert_eq!(transport.receive_message(), Err(TransportError::Closed));
        assert_eq!(transport.send_message(b"x"), Err(TransportError::Closed));
    }

    #[test]
    fn the_session_sends_the_join_over_the_replication_channel() {
        let link = FakeLink::default();
        let state = Rc::clone(&link.state);
        let transport = open_test(link);
        let config = crate::roblox::ClientConfig {
            ticket: b"SYNTHETIC-TICKET".to_vec(),
            player_id: 1,
            ..crate::roblox::ClientConfig::default()
        };
        let mut session = crate::roblox::ClientSession::new_rtcio(transport, config);
        let events = session.poll(0).expect("poll");
        assert!(events.contains(&crate::roblox::ClientEvent::Connected));
        assert_eq!(
            state.sent.borrow().len(),
            2 + UNRELIABLE_ANNOUNCEMENTS.len(),
            "only the control startup and the channel announcements"
        );
        push_peer_controls(&state);
        session.poll(1).expect("poll after handshake");
        let sent = state.sent.borrow();
        assert!(
            sent.iter().any(|(_, channel, payload)| {
                *channel == GAME_CHANNEL && payload.first() == Some(&0x8a)
            }),
            "no 0x8A join message on the data channel: {sent:?}"
        );
    }

    #[test]
    fn stream_fin_and_busy_control_traffic_do_not_lose_other_channels() {
        let link = FakeLink::default();
        let state = Rc::clone(&link.state);
        let mut wire = RtcioClientWire::new(open_test(link));
        wire.start();
        wire.take_events();
        let mut events = state.events.borrow_mut();
        events.push_back(RtcioEvent::ReliableClosed {
            app: APP_REPLICATION,
            channel: GAME_CHANNEL,
            stream: 7,
        });
        for _ in 1..RtcioClientWire::EVENT_BATCH {
            events.push_back(RtcioEvent::ReliableData {
                app: APP_CONTROL,
                channel: rbx_rtcio::channel::CONTROL_CHANNEL_SLOT,
                stream: 9,
                data: vec![0, 0],
            });
        }
        events.push_back(RtcioEvent::ReliableData {
            app: APP_REPLICATION,
            channel: 13,
            stream: 2058,
            data: vec![42],
        });
        drop(events);
        wire.receive().expect("bounded first poll");
        assert!(wire.take_events().is_empty());
        assert_eq!(wire.state(), State::Connected);
        wire.receive().expect("resume");
        assert_eq!(
            wire.take_events(),
            vec![RakNetEvent::Message {
                reliability: Reliability::ReliableOrdered,
                channel: 13,
                payload: vec![42],
            }]
        );
    }

    #[test]
    fn a_large_message_is_delivered_whole_before_yielding() {
        let link = FakeLink::default();
        let state = Rc::clone(&link.state);
        let mut wire = RtcioClientWire::new(open_test(link));
        wire.start();
        wire.take_events();
        let size = RtcioClientWire::BYTE_BATCH + 1;
        for data in [vec![1; size], vec![2]] {
            state
                .events
                .borrow_mut()
                .push_back(RtcioEvent::ReliableData {
                    app: APP_REPLICATION,
                    channel: 0,
                    stream: 1,
                    data,
                });
        }
        wire.receive().expect("first batch");
        assert!(matches!(
            wire.take_events().as_slice(),
            [RakNetEvent::Message { payload, .. }] if payload.len() == size
        ));
        wire.receive().expect("second batch");
        assert!(matches!(
            wire.take_events().as_slice(),
            [RakNetEvent::Message { payload, .. }] if payload == &[2]
        ));
    }

    #[test]
    fn the_client_wire_emits_connected_then_messages() {
        let link = FakeLink::default();
        let state = Rc::clone(&link.state);
        let transport = open_test(link);
        let mut wire = RtcioClientWire::new(transport);
        wire.start();
        wire.start();
        state
            .events
            .borrow_mut()
            .push_back(RtcioEvent::ReliableData {
                app: APP_REPLICATION,
                channel: GAME_CHANNEL,
                stream: 11,
                data: vec![0x8a, 0x01],
            });
        wire.receive().expect("receive");
        let events = wire.take_events();
        assert_eq!(
            events,
            vec![
                RakNetEvent::Connected,
                RakNetEvent::Message {
                    reliability: Reliability::ReliableOrdered,
                    channel: GAME_CHANNEL as u8,
                    payload: vec![0x8a, 0x01],
                }
            ]
        );
        assert_eq!(wire.state(), State::Connected);
    }
}
