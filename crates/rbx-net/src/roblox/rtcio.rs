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
//!   per session datagram: it opens the app-4 (`Replication`) control stream,
//!   sends `OpenReliableChannelControl`, opens data channel 0 and sends every
//!   payload as one size-prefixed RtcIo stream message.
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

/// The first replication data channel. Both 0 and 1 are open before the
/// connection is ready (`rtcio-app.md` §7, §15 Q1); the session uses 0.
pub const GAME_CHANNEL: u32 = 0;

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

    /// Every SNI to try, edge address first.
    pub fn sni_candidates(&self) -> [String; 2] {
        [self.sni_ip(), self.sni_hostname()]
    }

    /// Builds the `rbx-rtcio` client configuration for this join.
    ///
    /// The SNI is the edge address string (`rtcio-prefix.md` §4). Use
    /// [`Self::client_config_with_sni`] to try the qdmux hostname fallback.
    /// The token in the returned configuration is copied once and redacted by
    /// `rbx-rtcio`'s `Debug`.
    pub fn client_config(&self, alpn: &[u8]) -> rbx_rtcio::config::ClientConfig {
        self.client_config_with_sni(&self.sni_ip(), alpn)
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
    /// Always send the join-time `TokenValue` with kind `0x01`.
    KeepJoinToken,
    /// Echo the server token as soon as any reply arrives, including the
    /// Retry. The live probe showed this silences the edge.
    AdoptServerToken,
    /// Keep the join token through the Retry, then echo the server's
    /// kind-`0x02` token after the first non-Retry server datagram. This is
    /// the official client's observed timing and the default.
    #[default]
    AdoptServerTokenAfterFirstServerPacket,
}

impl TokenAdoption {
    /// The value reported by the live probe.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::KeepJoinToken => "keep-join-token",
            Self::AdoptServerToken => "adopt-server-token",
            Self::AdoptServerTokenAfterFirstServerPacket => "adopt-after-first-server-packet",
        }
    }

    /// Whether this policy echoes the server token once one is known.
    const fn adopts(self) -> bool {
        matches!(
            self,
            Self::AdoptServerToken | Self::AdoptServerTokenAfterFirstServerPacket
        )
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
            *join.token(),
            crate::roblox::rupp::RuppHeader::endpoint_value(
                join.machine_address(),
                join.server_port(),
            ),
            adoption,
        )
    }

    /// The token and kind byte the next outbound datagram carries.
    fn outbound_token(&self) -> ([u8; 16], u8) {
        if self.adoption.adopts()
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
        let (token, kind) = self.outbound_token();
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

/// A [`Transport`] over one RtcIo connection using reliable channel messages.
///
/// Construction opens the application's control stream and sends
/// `OpenReliableChannelControl` (`rtcio-app.md` §5, §11), then opens the data
/// channel. Every [`Transport::send`] becomes one size-prefixed message on
/// that channel; every complete inbound message becomes one
/// [`ReceivedDatagram`]. Inbound data channels `0..=13` of the same
/// application are accepted (`rtcio-app.md` §7).
pub struct RtcioTransport {
    link: Box<dyn RtcioLink>,
    /// App-0 (`RbxTransport_Control`) control stream. The live edge opens its
    /// own app-0 and app-4 control streams and signals `connectionReady` once
    /// both directions are present (`RbxTransportClientLog`).
    global_control: Box<dyn RtcioSender>,
    control: Box<dyn RtcioSender>,
    /// The data channel; `None` while delayed until the control acks (G).
    data: Option<Box<dyn RtcioSender>>,
    peer: Address,
    app: u8,
    channel: u32,
    closed: bool,
    /// Session payloads queued until both peer control channels ack.
    pending_sends: VecDeque<Vec<u8>>,
    /// Bit set of applications that delivered a control message.
    server_controls: u32,
    /// Whether both app-0 and app-4 control acks have arrived.
    ready: bool,
    /// When the channels were opened, for probe timing logs.
    opened_at: Instant,
    /// Matrix-only extra data channels (1 and 13) for split join probes.
    split_data: Vec<(u32, Box<dyn RtcioSender>)>,
    /// Drop all payloads once the control acks arrive (experiment A).
    matrix_idle: bool,
    /// Replace the join payloads with one opaque 16-byte message (C).
    matrix_garbage: bool,
    /// Send one queued payload every N ms (B).
    matrix_step_ms: Option<u64>,
    /// Do not open any client channel (D, E).
    matrix_no_open: bool,
    /// Try to write on a server-initiated stream (D).
    matrix_send_on_server: bool,
    /// When the last stepped payload was sent.
    last_step_at: Instant,
    /// Reply to the server's control ack before the join (experiment F).
    matrix_control_reply: Option<String>,
    /// Open the data channel only after both control acks (G).
    matrix_delay_data: bool,
    /// Split-mode extra channels are opened with the data channel.
    matrix_split: bool,
    /// Open the control streams only, no data channel (G).
    matrix_controls_only: bool,
}

/// A sender used by the no-open experiments: server-initiated QUIC streams
/// are one-way, so any write is a typed stream error.
struct NoSender;

impl RtcioSender for NoSender {
    fn send(&self, _payload: &[u8]) -> Result<(), RtcioError> {
        Err(RtcioError::Stream(
            "server-initiated streams are receive-only".to_owned(),
        ))
    }

    fn finish(&self) -> Result<(), RtcioError> {
        Ok(())
    }
}

type ChannelSet = (
    Box<dyn RtcioSender>,
    Box<dyn RtcioSender>,
    Option<Box<dyn RtcioSender>>,
    Vec<(u32, Box<dyn RtcioSender>)>,
);

fn matrix_flag(name: &str) -> bool {
    std::env::var(name).is_ok_and(|value| value == "1" || value == "true")
}

impl fmt::Debug for RtcioTransport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RtcioTransport")
            .field("peer", &self.peer)
            .field("app", &self.app)
            .field("channel", &self.channel)
            .field("closed", &self.closed)
            .field("ready", &self.ready)
            .field("queued", &self.pending_sends.len())
            .finish_non_exhaustive()
    }
}

impl RtcioTransport {
    /// Opens the control and data channels over `link` and returns the
    /// message transport.
    ///
    /// # Errors
    ///
    /// Returns the RtcIo error when a stream cannot be opened or the control
    /// open message cannot be queued.
    pub fn open(
        link: Box<dyn RtcioLink>,
        peer: Address,
        app: u8,
        channel: u32,
    ) -> Result<Self, RtcioError> {
        let matrix_no_open = matrix_flag("RUSTBLOX_MATRIX_NO_OPEN");
        let matrix_delay_data = matrix_flag("RUSTBLOX_MATRIX_DELAY_DATA");
        let matrix_controls_only = matrix_flag("RUSTBLOX_MATRIX_CONTROLS_ONLY");
        let matrix_no_global = matrix_flag("RUSTBLOX_MATRIX_NO_OPEN_GLOBAL");
        let matrix_no_control = matrix_flag("RUSTBLOX_MATRIX_NO_OPEN_CONTROL");
        let matrix_no_open_message = matrix_flag("RUSTBLOX_MATRIX_NO_OPEN_MESSAGE");
        let matrix_split = std::env::var("RUSTBLOX_MATRIX_CHANNELS").as_deref() == Ok("split");
        let (global_control, control, data, split_data): ChannelSet = if matrix_no_open {
            (Box::new(NoSender), Box::new(NoSender), None, Vec::new())
        } else {
            let global_control: Box<dyn RtcioSender> = if matrix_no_global {
                Box::new(NoSender)
            } else {
                link.open_reliable(APP_CONTROL, CONTROL_CHANNEL_ID)?
            };
            let control: Box<dyn RtcioSender> = if matrix_no_control {
                Box::new(NoSender)
            } else {
                link.open_reliable(app, CONTROL_CHANNEL_ID)?
            };
            // OpenReliableChannelControl: tag 0x01, app, channel id
            // (rtcio-app §5).
            if let Ok(ms) = std::env::var("RUSTBLOX_MATRIX_OPEN_MSG_DELAY_MS")
                .ok()
                .and_then(|value| value.parse::<u64>().ok())
                .ok_or(())
            {
                std::thread::sleep(Duration::from_millis(ms));
            }
            if !matrix_no_control && !matrix_no_open_message {
                let open_mode = std::env::var("RUSTBLOX_MATRIX_OPEN_CHANNEL")
                    .unwrap_or_else(|_| "data".to_owned());
                let mut opens = Vec::new();
                if open_mode == "control" || open_mode == "both" {
                    opens.push(rbx_rtcio::channel::ControlMessage::OpenReliable {
                        app,
                        channel: CONTROL_CHANNEL_ID,
                    });
                }
                if open_mode == "data" || open_mode == "both" {
                    opens.push(rbx_rtcio::channel::ControlMessage::OpenReliable { app, channel });
                }
                for open in opens {
                    control.send(&open.encode())?;
                }
                if matrix_flag("RUSTBLOX_MATRIX_OPEN_GLOBAL") {
                    global_control.send(
                        &rbx_rtcio::channel::ControlMessage::OpenReliable {
                            app: APP_CONTROL,
                            channel: CONTROL_CHANNEL_ID,
                        }
                        .encode(),
                    )?;
                }
                if let Some(ms) = std::env::var("RUSTBLOX_MATRIX_AFTER_OPEN_MSG_DELAY_MS")
                    .ok()
                    .and_then(|value| value.parse::<u64>().ok())
                {
                    std::thread::sleep(Duration::from_millis(ms));
                }
            }
            let data = if matrix_delay_data || matrix_controls_only {
                None
            } else {
                Some(link.open_reliable(app, channel)?)
            };
            let mut split_data = Vec::new();
            if !matrix_delay_data
                && !matrix_controls_only
                && matrix_split
                && channel == GAME_CHANNEL
            {
                for extra in [1_u32, 13_u32] {
                    split_data.push((extra, link.open_reliable(app, extra)?));
                }
            }
            (global_control, control, data, split_data)
        };
        Ok(Self {
            link,
            global_control,
            control,
            data,
            peer,
            app,
            channel,
            closed: false,
            pending_sends: VecDeque::new(),
            server_controls: 0,
            ready: false,
            opened_at: Instant::now(),
            split_data,
            matrix_idle: matrix_flag("RUSTBLOX_MATRIX_IDLE"),
            matrix_garbage: matrix_flag("RUSTBLOX_MATRIX_GARBAGE"),
            matrix_step_ms: std::env::var("RUSTBLOX_MATRIX_STEP_MS")
                .ok()
                .and_then(|value| value.parse::<u64>().ok())
                .filter(|value| *value > 0),
            matrix_no_open,
            matrix_send_on_server: matrix_flag("RUSTBLOX_MATRIX_SEND_ON_SERVER"),
            last_step_at: Instant::now(),
            matrix_control_reply: std::env::var("RUSTBLOX_MATRIX_CONTROL_REPLY").ok(),
            matrix_delay_data,
            matrix_split,
            matrix_controls_only,
        })
    }

    /// Opens the replication channels over a live connection.
    ///
    /// The data channel is [`GAME_CHANNEL`]; the join packet `0x8A` and every
    /// later session message travel on it (`rtcio-app.md` §8).
    pub fn from_connection(connection: RtcioConnection, peer: Address) -> Result<Self, RtcioError> {
        // Candidate-matrix override: send the whole join on another data
        // channel id. Unset in production, where the join uses channel 0.
        let channel = std::env::var("RUSTBLOX_MATRIX_CHANNEL")
            .ok()
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(GAME_CHANNEL);
        Self::open(Box::new(connection), peer, APP_REPLICATION, channel)
    }

    /// The application id this transport writes.
    pub fn app(&self) -> u8 {
        self.app
    }

    /// The data channel this transport writes.
    pub fn channel(&self) -> u32 {
        self.channel
    }

    /// Queues one session message on the data channel.
    pub fn send_message(&mut self, payload: &[u8]) -> Result<(), TransportError> {
        if self.closed {
            return Err(TransportError::Closed);
        }
        if self.matrix_idle || self.matrix_controls_only || self.matrix_no_open {
            return Ok(());
        }
        if !self.ready || self.matrix_step_ms.is_some() {
            self.pending_sends.push_back(payload.to_vec());
            return Ok(());
        }
        self.send_on(payload)
    }

    /// Sends one payload on the data channel chosen for it.
    ///
    /// The default is the single join channel. In the matrix split mode the
    /// classic join packets use channels 0, 1 and 13.
    fn send_on(&mut self, payload: &[u8]) -> Result<(), TransportError> {
        let channel = if self.split_data.is_empty() {
            self.channel
        } else {
            match payload.first() {
                Some(0x90) => 0,
                Some(0x92) => 1,
                Some(0x8a) => 13,
                _ => self.channel,
            }
        };
        let Some(data) = self.data.as_ref() else {
            return Err(TransportError::Rtcio(
                "the data channel has not been opened".to_owned(),
            ));
        };
        if channel == self.channel {
            data.send(payload)
                .map_err(|error| TransportError::Rtcio(error.to_string()))
        } else if let Some((_, sender)) = self.split_data.iter().find(|(id, _)| *id == channel) {
            sender
                .send(payload)
                .map_err(|error| TransportError::Rtcio(error.to_string()))
        } else {
            data.send(payload)
                .map_err(|error| TransportError::Rtcio(error.to_string()))
        }
    }

    /// Sends every queued session payload once both peer control channels
    /// have acknowledged their opens.
    fn flush_pending(&mut self) -> Result<(), TransportError> {
        if self.matrix_idle {
            let queued = self.pending_sends.len();
            self.pending_sends.clear();
            log::debug!(
                "rbx-net: matrix idle after acks; dropped {queued} payloads at {} ms",
                self.opened_at.elapsed().as_millis()
            );
            return Ok(());
        }
        if self.matrix_garbage {
            let queued = self.pending_sends.len();
            self.pending_sends.clear();
            let payload = [
                0xde, 0xad, 0xbe, 0xef, 0x51, 0x7a, 0x00, 0x11, 0x23, 0x42, 0x77, 0x99, 0xab, 0xcd,
                0xef, 0x10,
            ];
            self.send_on(&payload)?;
            log::debug!(
                "rbx-net: matrix garbage sent 16 bytes after acks (dropped {queued}) at {} ms",
                self.opened_at.elapsed().as_millis()
            );
            return Ok(());
        }
        if self.matrix_step_ms.is_some() {
            if let Some(payload) = self.pending_sends.pop_front() {
                self.send_on(&payload)?;
                self.last_step_at = Instant::now();
                self.log_step(&payload);
            }
            return Ok(());
        }
        let mut first = true;
        while let Some(payload) = self.pending_sends.pop_front() {
            self.send_on(&payload)?;
            if first {
                log::debug!(
                    "rbx-net: rtcio first data sent after {} ms",
                    self.opened_at.elapsed().as_millis()
                );
                first = false;
            }
        }
        Ok(())
    }

    /// Logs one stepped payload without its body.
    fn log_step(&self, payload: &[u8]) {
        let id = payload.first().copied().unwrap_or(0);
        log::debug!(
            "rbx-net: matrix step id=0x{id:02x} len={} at {} ms",
            payload.len(),
            self.opened_at.elapsed().as_millis()
        );
    }

    /// Sends the next queued payload when the step interval has elapsed.
    fn pump_step(&mut self) -> Result<(), TransportError> {
        let Some(step_ms) = self.matrix_step_ms else {
            return Ok(());
        };
        if !self.ready || self.pending_sends.is_empty() {
            return Ok(());
        }
        if self.last_step_at.elapsed().as_millis() < u128::from(step_ms) {
            return Ok(());
        }
        if let Some(payload) = self.pending_sends.pop_front() {
            self.send_on(&payload)?;
            self.last_step_at = Instant::now();
            self.log_step(&payload);
        }
        Ok(())
    }

    /// Returns the next complete inbound message, or `None`.
    pub fn receive_message(&mut self) -> Result<Option<Vec<u8>>, TransportError> {
        if self.closed {
            return Ok(None);
        }
        self.pump_step()?;
        loop {
            match self.link.recv(Duration::ZERO) {
                Ok(Some(RtcioEvent::ChannelOpened { app, channel })) => {
                    log::debug!("rbx-net: rtcio channel opened app={app} channel=0x{channel:08x}");
                }
                Ok(Some(RtcioEvent::ReliableData { app, channel, data })) => {
                    log::debug!(
                        "rbx-net: rtcio rx-channel app={app} channel=0x{channel:08x} len={}",
                        data.len()
                    );
                    if app == self.app && channel <= REPLICATION_MAX_CHANNEL {
                        return Ok(Some(data));
                    }
                    if channel == rbx_rtcio::channel::CONTROL_CHANNEL_SLOT
                        && (app == APP_CONTROL || app == self.app)
                    {
                        log::debug!("rbx-net: rtcio control app={app} data={:02x?}", data);
                        self.server_controls |= 1u32 << app;
                        log::debug!(
                            "rbx-net: rtcio control ack app={app} after {} ms",
                            self.opened_at.elapsed().as_millis()
                        );
                        if self.matrix_no_open {
                            log::debug!(
                                "rbx-net: matrix no-open received server stream app={app} len={} at {} ms",
                                data.len(),
                                self.opened_at.elapsed().as_millis()
                            );
                            if self.matrix_send_on_server && !self.ready {
                                self.ready = true;
                                log::debug!(
                                    "rbx-net: matrix attempting a write on a server-initiated stream at {} ms",
                                    self.opened_at.elapsed().as_millis()
                                );
                                match self.flush_pending() {
                                    Ok(()) => log::debug!(
                                        "rbx-net: matrix server-stream write was accepted"
                                    ),
                                    Err(error) => {
                                        log::debug!(
                                            "rbx-net: matrix server-stream write failed typed: {error}"
                                        );
                                        return Err(error);
                                    }
                                }
                            }
                        }
                        let needed = (1u32 << APP_CONTROL) | (1u32 << self.app);
                        if !self.matrix_no_open
                            && !self.ready
                            && self.server_controls & needed == needed
                        {
                            self.ready = true;
                            log::debug!(
                                "rbx-net: rtcio gate open after {} ms queued={}",
                                self.opened_at.elapsed().as_millis(),
                                self.pending_sends.len()
                            );
                            if self.matrix_delay_data
                                && !self.matrix_controls_only
                                && self.data.is_none()
                            {
                                let data = self
                                    .link
                                    .open_reliable(self.app, self.channel)
                                    .map_err(|error| TransportError::Rtcio(error.to_string()))?;
                                self.data = Some(data);
                                if self.matrix_split && self.channel == GAME_CHANNEL {
                                    for extra in [1_u32, 13_u32] {
                                        let sender =
                                            self.link.open_reliable(self.app, extra).map_err(
                                                |error| TransportError::Rtcio(error.to_string()),
                                            )?;
                                        self.split_data.push((extra, sender));
                                    }
                                }
                                log::debug!(
                                    "rbx-net: matrix data channel opened after acks at {} ms",
                                    self.opened_at.elapsed().as_millis()
                                );
                            }
                            if let Some(mode) = self.matrix_control_reply.clone() {
                                let reply: &[u8] = if mode == "appcontrol" {
                                    &[0x01, 0x08, 0, 0, 0, 0, 0, 0, 0, 0]
                                } else {
                                    &[0x00, 0x00]
                                };
                                self.control
                                    .send(reply)
                                    .map_err(|error| TransportError::Rtcio(error.to_string()))?;
                                if mode == "both" {
                                    self.global_control.send(reply).map_err(|error| {
                                        TransportError::Rtcio(error.to_string())
                                    })?;
                                }
                                log::debug!(
                                    "rbx-net: matrix control reply mode={mode} len={} at {} ms",
                                    reply.len(),
                                    self.opened_at.elapsed().as_millis()
                                );
                            }
                            self.flush_pending()?;
                        }
                        match rbx_rtcio::channel::ControlMessage::decode(&data) {
                            Some(rbx_rtcio::channel::ControlMessage::AppControl {
                                first,
                                second,
                            }) => {
                                log::debug!(
                                    "rbx-net: rtcio control ack first={first} second={second}"
                                );
                            }
                            Some(rbx_rtcio::channel::ControlMessage::OpenReliable {
                                app: open_app,
                                channel: open_channel,
                            }) => {
                                log::debug!(
                                    "rbx-net: rtcio peer opened channel app={open_app} channel={open_channel}"
                                );
                            }
                            _ => {}
                        }
                    }
                }
                Ok(Some(RtcioEvent::Datagram { .. })) => {}
                Ok(Some(RtcioEvent::ReliableClosed { .. })) => {}
                Ok(Some(RtcioEvent::ConnectionClosed { reason })) => {
                    log::debug!(
                        "rbx-net: rtcio connection closed reason={reason} after {} ms",
                        self.opened_at.elapsed().as_millis()
                    );
                    self.closed = true;
                    return Err(TransportError::Closed);
                }
                Ok(None) => return Ok(None),
                Err(error) => return Err(TransportError::Rtcio(error.to_string())),
            }
        }
    }
}

impl Transport for RtcioTransport {
    fn send(&mut self, _now_ms: u64, _to: Address, datagram: &[u8]) -> Result<(), TransportError> {
        self.send_message(datagram)
    }

    fn receive(&mut self, _now_ms: u64) -> Result<Option<ReceivedDatagram>, TransportError> {
        Ok(self.receive_message()?.map(|bytes| ReceivedDatagram {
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
        for (_, sender) in &self.split_data {
            let _ = sender.finish();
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
        if id == 0x90 && std::env::var_os("RUSTBLOX_MATRIX_DUMP").is_some() {
            let prefix = &payload[..payload.len().min(8)];
            log::debug!("rbx-net: rtcio 0x90 prefix={prefix:02x?}");
        }
    }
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

    /// Reads every buffered channel message into `Message` events.
    pub fn receive(&mut self) -> Result<(), TransportError> {
        if self.closing {
            return Ok(());
        }
        loop {
            match self.transport.receive_message() {
                Ok(Some(payload)) => {
                    log_packet("rx", &payload);
                    self.received = self.received.saturating_add(1);
                    self.pending.push_back(RakNetEvent::Message {
                        reliability: Reliability::ReliableOrdered,
                        channel: 0,
                        payload,
                    });
                }
                Ok(None) => return Ok(()),
                Err(TransportError::Closed) => {
                    self.closing = true;
                    self.pending
                        .push_back(RakNetEvent::Disconnected(DisconnectReason::Remote {
                            reason: None,
                        }));
                    return Ok(());
                }
                Err(error) => return Err(error),
            }
        }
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
        // `rtcio-prefix.md` §4: the live ClientHello carried the edge address.
        assert_eq!(config.sni, "128.116.5.33");
        assert_eq!(
            join.sni_hostname(),
            "99999999999999999999999999999999-0ace118c-cc20.80740521.qdmux.roblox.com"
        );
        assert_eq!(
            join.sni_candidates(),
            [
                "128.116.5.33".to_owned(),
                "99999999999999999999999999999999-0ace118c-cc20.80740521.qdmux.roblox.com"
                    .to_owned()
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
        assert_eq!(&out[7..23], &[0x11; 16]);
        assert_eq!(&out[23..25], &[0x02, 0x06]);
        assert_eq!(&out[25..31], &[10, 206, 17, 140, 0xcc, 0x20]);
        assert_eq!(&out[31..], b"QUIC");
        assert_eq!(envelope.unwrap(&out), Some(b"QUIC".as_slice()));
        let (header, payload) = RuppHeader::decode(&out).expect("decode");
        assert_eq!(header.token_version, 1);
        assert_eq!(header.token, [0x11; 16]);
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
    fn the_default_adoption_waits_for_the_first_non_retry_packet() {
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

        // The server's first Initial is a non-Retry packet: adopt now.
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
    fn the_envelope_debug_never_prints_the_token() {
        let envelope = RuppEnvelope::new([0xab; 16], [10, 0, 0, 1, 0, 80]);
        assert!(!format!("{envelope:?}").contains(&"ab".repeat(16)));
    }

    #[derive(Default)]
    struct FakeState {
        opened: RefCell<Vec<(u8, u32)>>,
        sent: RefCell<Vec<(u32, Vec<u8>)>>,
        events: RefCell<VecDeque<RtcioEvent>>,
    }

    #[derive(Clone, Default)]
    struct FakeLink {
        state: Rc<FakeState>,
    }

    struct FakeSender {
        state: Rc<FakeState>,
        channel: u32,
    }

    impl RtcioSender for FakeSender {
        fn send(&self, payload: &[u8]) -> Result<(), RtcioError> {
            self.state
                .sent
                .borrow_mut()
                .push((self.channel, payload.to_vec()));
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

    /// Delivers the two 2-byte control acks the live edge sends on app 0 and
    /// app 4 (7-byte channel header, `80 00 00 02 00 00` framing).
    fn push_control_acks(state: &FakeState) {
        let mut events = state.events.borrow_mut();
        for app in [APP_CONTROL, APP_REPLICATION] {
            events.push_back(RtcioEvent::ReliableData {
                app,
                channel: rbx_rtcio::channel::CONTROL_CHANNEL_SLOT,
                data: vec![0x00, 0x00],
            });
        }
    }

    #[test]
    fn opening_announces_the_control_channel_then_the_game_channel() {
        let link = FakeLink::default();
        let state = Rc::clone(&link.state);
        let transport = RtcioTransport::open(Box::new(link), peer(), APP_REPLICATION, GAME_CHANNEL)
            .expect("open");
        assert_eq!(
            state.opened.borrow().as_slice(),
            &[
                (APP_CONTROL, CONTROL_CHANNEL_ID),
                (APP_REPLICATION, CONTROL_CHANNEL_ID),
                (APP_REPLICATION, GAME_CHANNEL)
            ]
        );
        // `ControlMessage::OpenReliable` is framed by the channel itself.
        assert_eq!(
            state.sent.borrow().as_slice(),
            &[(
                CONTROL_CHANNEL_ID,
                vec![0x01, APP_REPLICATION, 0x00, 0x00, 0x00, 0x00]
            )]
        );
        assert_eq!(transport.app(), APP_REPLICATION);
        assert_eq!(transport.channel(), GAME_CHANNEL);
    }

    #[test]
    fn a_sent_message_reaches_the_data_channel() {
        let link = FakeLink::default();
        let state = Rc::clone(&link.state);
        let mut transport =
            RtcioTransport::open(Box::new(link), peer(), APP_REPLICATION, GAME_CHANNEL)
                .expect("open");
        transport.send_message(&[0x8a, 1, 2]).expect("gate");
        assert_eq!(state.sent.borrow().len(), 1, "data must wait for the acks");
        push_control_acks(&state);
        assert_eq!(transport.receive_message().expect("acks"), None);
        let sent = state.sent.borrow();
        // The first record is the control open; the second is the message.
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1].0, GAME_CHANNEL);
        assert_eq!(sent[1].1, vec![0x8a, 1, 2]);
    }

    #[test]
    fn an_inbound_channel_message_is_one_transport_message() {
        let link = FakeLink::default();
        let state = Rc::clone(&link.state);
        let mut transport =
            RtcioTransport::open(Box::new(link), peer(), APP_REPLICATION, GAME_CHANNEL)
                .expect("open");
        {
            let mut events = state.events.borrow_mut();
            events.push_back(RtcioEvent::ReliableData {
                app: APP_REPLICATION,
                channel: 0,
                data: vec![0x8a, 0x01],
            });
            events.push_back(RtcioEvent::ReliableData {
                app: APP_REPLICATION,
                channel: 1,
                data: vec![0x8d, 0x02],
            });
            // Control-stream messages are not session packets.
            events.push_back(RtcioEvent::ReliableData {
                app: APP_REPLICATION,
                channel: rbx_rtcio::channel::CONTROL_CHANNEL_SLOT,
                data: vec![0x01, 0x08, 0, 0, 0, 0, 0, 0, 0, 0],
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
    fn a_closed_connection_is_a_closed_transport() {
        let link = FakeLink::default();
        let state = Rc::clone(&link.state);
        let mut transport =
            RtcioTransport::open(Box::new(link), peer(), APP_REPLICATION, GAME_CHANNEL)
                .expect("open");
        state
            .events
            .borrow_mut()
            .push_back(RtcioEvent::ConnectionClosed {
                reason: "closed".to_owned(),
            });
        assert_eq!(transport.receive_message(), Err(TransportError::Closed));
        assert_eq!(transport.send_message(b"x"), Err(TransportError::Closed));
    }

    #[test]
    fn the_session_sends_the_join_over_the_replication_channel() {
        let link = FakeLink::default();
        let state = Rc::clone(&link.state);
        let transport = RtcioTransport::open(Box::new(link), peer(), APP_REPLICATION, GAME_CHANNEL)
            .expect("open");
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
            1,
            "join waits for both control acks"
        );
        push_control_acks(&state);
        session.poll(1).expect("poll after acks");
        let sent = state.sent.borrow();
        // Entry 0 is the control open. The join messages follow on the data
        // channel; the submit-ticket packet is 0x8A (rtcio-app §8).
        assert!(
            sent.iter().skip(1).any(|(channel, payload)| {
                *channel == GAME_CHANNEL && payload.first() == Some(&0x8a)
            }),
            "no 0x8A join message on the data channel: {sent:?}"
        );
    }

    #[test]
    fn the_client_wire_emits_connected_then_messages() {
        let link = FakeLink::default();
        let state = Rc::clone(&link.state);
        let transport = RtcioTransport::open(Box::new(link), peer(), APP_REPLICATION, GAME_CHANNEL)
            .expect("open");
        let mut wire = RtcioClientWire::new(transport);
        wire.start();
        wire.start();
        state
            .events
            .borrow_mut()
            .push_back(RtcioEvent::ReliableData {
                app: APP_REPLICATION,
                channel: GAME_CHANNEL,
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
                    channel: 0,
                    payload: vec![0x8a, 0x01],
                }
            ]
        );
        assert_eq!(wire.state(), State::Connected);
    }
}
