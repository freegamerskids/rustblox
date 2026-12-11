//! Offline (unconnected) RakNet messages and the MTU negotiation exchange.
//!
//! Two ID generations exist: the legacy stock IDs (`0x05`-`0x08`) and the
//! current Roblox IDs (`0x7B`/`0x7E`/`0x78`/`0x7D`). Decoders accept both; a
//! configuration switch chooses which generation an encoder emits.

use crate::Limits;
use crate::address::{Address, MAGIC, NULL_ADDRESS};
use crate::error::{Error, Result};
use crate::wire::{Reader, Writer};

/// Stock/legacy Open Connection Request 1.
pub const ID_OCR1_LEGACY: u8 = 0x05;
/// Stock/legacy Open Connection Reply 1.
pub const ID_OCR2_REPLY1_LEGACY: u8 = 0x06;
/// Stock/legacy Open Connection Request 2.
pub const ID_OCR2_LEGACY: u8 = 0x07;
/// Stock/legacy Open Connection Reply 2.
pub const ID_REPLY2_LEGACY: u8 = 0x08;
/// Current Open Connection Request 1.
pub const ID_OCR1: u8 = 0x7B;
/// Current Open Connection Reply 1.
pub const ID_REPLY1: u8 = 0x7E;
/// Current Open Connection Request 2.
pub const ID_OCR2: u8 = 0x78;
/// Current Open Connection Reply 2.
pub const ID_REPLY2: u8 = 0x7D;
/// Unconnected ping.
pub const ID_UNCONNECTED_PING: u8 = 0x01;
/// Unconnected ping for a server that already has an open connection.
pub const ID_UNCONNECTED_PING_OPEN: u8 = 0x02;
/// Unconnected pong.
pub const ID_UNCONNECTED_PONG: u8 = 0x1C;
/// Connection Request.
pub const ID_CONNECTION_REQUEST: u8 = 0x09;
/// Connection Request Accepted.
pub const ID_CONNECTION_REQUEST_ACCEPTED: u8 = 0x10;
/// New Incoming Connection.
pub const ID_NEW_INCOMING_CONNECTION: u8 = 0x13;
/// Disconnection Notification.
pub const ID_DISCONNECTION_NOTIFICATION: u8 = 0x15;
/// Connection Attempt Failed.
pub const ID_CONNECTION_ATTEMPT_FAILED: u8 = 0x11;
/// Already Connected.
pub const ID_ALREADY_CONNECTED: u8 = 0x12;
/// No Free Incoming Connections.
pub const ID_NO_FREE_INCOMING_CONNECTIONS: u8 = 0x14;
/// Connection Banned.
pub const ID_CONNECTION_BANNED: u8 = 0x17;
/// Invalid Password.
pub const ID_INVALID_PASSWORD: u8 = 0x18;
/// Incompatible Protocol Version.
pub const ID_INCOMPATIBLE_PROTOCOL_VERSION: u8 = 0x19;
/// First Roblox MTU/clock probe ID.
pub const ID_MTU_PING_1: u8 = 0x51;
/// Third Roblox MTU/clock probe reply ID.
pub const ID_MTU_PONG_3: u8 = 0x56;

/// MTU candidates a client probes, in descending order.
pub const MTU_CANDIDATES: [u16; 3] = [1492, 1200, 576];
/// Smallest legal MTU.
pub const MIN_MTU: u16 = 576;
/// IPv4 + UDP overhead added to a UDP payload to obtain the MTU.
pub const IPV4_OVERHEAD: u32 = 28;
/// IPv6 + UDP overhead added to a UDP payload to obtain the MTU.
pub const IPV6_OVERHEAD: u32 = 48;
/// The RakNet protocol version carried in OCR1.
pub const RAKNET_PROTOCOL_VERSION: u8 = 5;
/// The Roblox product password sent by the Player client.
pub const PLAYER_PASSWORD: [u8; 6] = [0x37, 0x4F, 0x5E, 0x11, 0x6C, 0x45];
/// The Roblox product password sent by Studio.
pub const STUDIO_PASSWORD: [u8; 2] = [0x5E, 0x11];

/// Which offline ID generation a peer emits.
///
/// Decoders always accept both generations, as the transport spec requires;
/// this value only selects the IDs an encoder writes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OfflineProfile {
    /// The 2025-2026 Roblox generation (`0x7B`/`0x7E`/`0x78`/`0x7D`).
    #[default]
    Current,
    /// The 2019-2020 generation (`0x05`-`0x08`).
    Legacy,
    /// Emit the current generation (the decoder accepts both regardless).
    Dual,
}

impl OfflineProfile {
    fn ocr1(self) -> u8 {
        match self {
            Self::Legacy => ID_OCR1_LEGACY,
            Self::Current | Self::Dual => ID_OCR1,
        }
    }

    fn reply1(self) -> u8 {
        match self {
            Self::Legacy => ID_OCR2_REPLY1_LEGACY,
            Self::Current | Self::Dual => ID_REPLY1,
        }
    }

    fn ocr2(self) -> u8 {
        match self {
            Self::Legacy => ID_OCR2_LEGACY,
            Self::Current | Self::Dual => ID_OCR2,
        }
    }

    fn reply2(self) -> u8 {
        match self {
            Self::Legacy => ID_REPLY2_LEGACY,
            Self::Current | Self::Dual => ID_REPLY2,
        }
    }
}

/// An unconnected ping (`0x01` or `0x02`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnconnectedPing {
    /// True for the open-connection form (`0x02`), which a server answers only
    /// while it accepts new connections.
    pub open: bool,
    /// Sender's millisecond timestamp.
    pub time: u64,
    /// Sender's GUID.
    pub guid: u64,
}

impl UnconnectedPing {
    /// Encodes the ping.
    pub fn encode(&self, profile: OfflineProfile) -> Vec<u8> {
        let mut writer = Writer::with_capacity(33);
        writer
            .u8(if self.open {
                ID_UNCONNECTED_PING_OPEN
            } else {
                ID_UNCONNECTED_PING
            })
            .u64_be(self.time)
            .bytes(&MAGIC)
            .u64_be(self.guid);
        let _ = profile;
        writer.into_inner()
    }
}

/// An unconnected pong (`0x1C`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnconnectedPong<'a> {
    /// Echo of the ping timestamp.
    pub time: u64,
    /// Server GUID.
    pub server_guid: u64,
    /// Opaque server advertisement string.
    pub server_id: &'a [u8],
}

impl UnconnectedPong<'_> {
    /// Encodes the pong. The caller must keep `server_id` within the limits
    /// accepted by [`decode_offline`].
    pub fn encode(&self, profile: OfflineProfile) -> Result<Vec<u8>> {
        if self.server_id.len() > u16::MAX as usize {
            return Err(Error::LimitExceeded {
                what: "server id length",
                limit: u16::MAX as usize,
            });
        }
        let mut writer = Writer::with_capacity(35 + self.server_id.len());
        writer
            .u8(ID_UNCONNECTED_PONG)
            .u64_be(self.time)
            .u64_be(self.server_guid)
            .bytes(&MAGIC)
            .u16_be(self.server_id.len() as u16)
            .bytes(self.server_id);
        let _ = profile;
        Ok(writer.into_inner())
    }
}

/// Open Connection Request 1 (`0x7B` current, `0x05` legacy).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenConnectionRequest1 {
    /// RakNet protocol version, normally [`RAKNET_PROTOCOL_VERSION`].
    pub protocol_version: u8,
    /// Zero padding length after the magic and version.
    pub padding_len: usize,
}

impl OpenConnectionRequest1 {
    /// Builds a request whose UDP payload is sized for `mtu`.
    pub fn for_mtu(mtu: u16, protocol_version: u8) -> Result<Self> {
        if mtu < MIN_MTU {
            return Err(Error::Malformed("MTU below the 576-byte minimum"));
        }
        let payload_len = mtu as usize - IPV4_OVERHEAD as usize;
        let padding_len = payload_len
            .checked_sub(18)
            .ok_or(Error::Malformed("MTU too small for OCR1"))?;
        Ok(Self {
            protocol_version,
            padding_len,
        })
    }

    /// Encodes the request.
    pub fn encode(&self, profile: OfflineProfile) -> Vec<u8> {
        let mut writer = Writer::with_capacity(18 + self.padding_len);
        writer
            .u8(profile.ocr1())
            .bytes(&MAGIC)
            .u8(self.protocol_version)
            .zeros(self.padding_len);
        writer.into_inner()
    }

    /// The MTU inferred from a datagram of `payload_len` bytes.
    pub fn inferred_mtu(payload_len: usize) -> u32 {
        payload_len as u32 + IPV4_OVERHEAD
    }
}

/// Open Connection Reply 1 (`0x7E` current, `0x06` legacy).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenConnectionReply1 {
    /// Server GUID.
    pub server_guid: u64,
    /// Stock RakNet's security branch. Roblox sends `false`.
    pub use_security: bool,
    /// Negotiated MTU.
    pub mtu: u16,
}

impl OpenConnectionReply1 {
    /// Encodes the reply.
    pub fn encode(&self, profile: OfflineProfile) -> Vec<u8> {
        let mut writer = Writer::with_capacity(28);
        writer
            .u8(profile.reply1())
            .bytes(&MAGIC)
            .u64_be(self.server_guid)
            .u8(u8::from(self.use_security))
            .u16_be(self.mtu);
        writer.into_inner()
    }
}

/// Open Connection Request 2 (`0x78` current, `0x07` legacy).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenConnectionRequest2 {
    /// The server address as the client sees it.
    pub server: Address,
    /// Chosen MTU from Reply 1, repeated by the client.
    pub mtu: u16,
    /// Client GUID.
    pub client_guid: u64,
    /// Roblox's supported-version word (candidate 36).
    pub supported_version: u32,
    /// Roblox's capability bitmap.
    pub capabilities: u64,
}

impl OpenConnectionRequest2 {
    /// Encodes the plaintext (security-off) form.
    pub fn encode(&self, profile: OfflineProfile) -> Vec<u8> {
        let mut writer = Writer::with_capacity(46);
        writer.u8(profile.ocr2()).bytes(&MAGIC);
        self.server.encode(&mut writer);
        writer
            .u16_be(self.mtu)
            .u64_be(self.client_guid)
            .u32_be(self.supported_version)
            .u64_be(self.capabilities);
        writer.into_inner()
    }
}

/// Open Connection Reply 2 (`0x7D` current, `0x08` legacy).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenConnectionReply2 {
    /// Server GUID.
    pub server_guid: u64,
    /// The client address as the server sees it.
    pub client: Address,
    /// Negotiated MTU.
    pub mtu: u16,
    /// Stock security branch. Roblox sends `false`.
    pub use_security: bool,
    /// Roblox's supported-version word.
    pub supported_version: u32,
    /// Roblox's capability bitmap.
    pub capabilities: u64,
}

impl OpenConnectionReply2 {
    /// Encodes the plaintext (security-off) form.
    pub fn encode(&self, profile: OfflineProfile) -> Vec<u8> {
        let mut writer = Writer::with_capacity(47);
        writer
            .u8(profile.reply2())
            .bytes(&MAGIC)
            .u64_be(self.server_guid);
        self.client.encode(&mut writer);
        writer
            .u16_be(self.mtu)
            .u8(u8::from(self.use_security))
            .u32_be(self.supported_version)
            .u64_be(self.capabilities);
        writer.into_inner()
    }
}

/// Connection Request (`0x09`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionRequest<'a> {
    /// Client GUID.
    pub client_guid: u64,
    /// Client timestamp in milliseconds.
    pub time: u64,
    /// Stock security flag; must be zero.
    pub use_security: bool,
    /// Product marker (Studio or Player) or a local-policy password.
    pub password: &'a [u8],
}

impl ConnectionRequest<'_> {
    /// Encodes the request. The password is the raw remainder, without a length byte.
    pub fn encode(&self, profile: OfflineProfile) -> Vec<u8> {
        let mut writer = Writer::with_capacity(18 + self.password.len());
        writer
            .u8(ID_CONNECTION_REQUEST)
            .u64_be(self.client_guid)
            .u64_be(self.time)
            .u8(u8::from(self.use_security))
            .bytes(self.password);
        let _ = profile;
        writer.into_inner()
    }
}

/// Connection Request Accepted (`0x10`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConnectionRequestAccepted {
    /// The client address as the server sees it.
    pub client: Address,
    /// Server-assigned connection-table index.
    pub system_index: u16,
    /// Ten internal addresses; unused slots are [`NULL_ADDRESS`].
    pub internal: [Address; 10],
    /// Echo of the Connection Request time.
    pub ping_time: u64,
    /// Server's current time.
    pub pong_time: u64,
}

impl ConnectionRequestAccepted {
    /// The Roblox profile's ten unused internal addresses.
    pub const NULL_INTERNAL: [Address; 10] = [NULL_ADDRESS; 10];

    /// Encodes the message.
    pub fn encode(&self, profile: OfflineProfile) -> Vec<u8> {
        let mut writer = Writer::with_capacity(96);
        writer.u8(ID_CONNECTION_REQUEST_ACCEPTED);
        self.client.encode(&mut writer);
        writer.u16_be(self.system_index);
        for address in self.internal {
            address.encode(&mut writer);
        }
        writer.u64_be(self.ping_time).u64_be(self.pong_time);
        let _ = profile;
        writer.into_inner()
    }
}

/// New Incoming Connection (`0x13`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewIncomingConnection {
    /// The server address as the client sees it.
    pub server: Address,
    /// Ten internal addresses; unused slots are [`NULL_ADDRESS`].
    pub internal: [Address; 10],
    /// Echo of the Accepted message's `pong_time`.
    pub ping_time: u64,
    /// Client's current time.
    pub pong_time: u64,
}

impl NewIncomingConnection {
    /// Encodes the message.
    pub fn encode(&self, profile: OfflineProfile) -> Vec<u8> {
        let mut writer = Writer::with_capacity(94);
        writer.u8(ID_NEW_INCOMING_CONNECTION);
        self.server.encode(&mut writer);
        for address in self.internal {
            address.encode(&mut writer);
        }
        writer.u64_be(self.ping_time).u64_be(self.pong_time);
        let _ = profile;
        writer.into_inner()
    }
}

/// A stock/Roblox connection rejection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rejection {
    /// `0x11`: the attempt failed.
    ConnectionAttemptFailed,
    /// `0x12`: the peer is already connected.
    AlreadyConnected {
        /// Server GUID.
        server_guid: u64,
    },
    /// `0x14`: the server has no free incoming connections.
    NoFreeIncomingConnections,
    /// `0x17`: the peer is banned.
    Banned,
    /// `0x18`: the product password is invalid.
    InvalidPassword,
}

impl Rejection {
    /// The wire message ID for this rejection.
    pub const fn id(self) -> u8 {
        match self {
            Self::ConnectionAttemptFailed => ID_CONNECTION_ATTEMPT_FAILED,
            Self::AlreadyConnected { .. } => ID_ALREADY_CONNECTED,
            Self::NoFreeIncomingConnections => ID_NO_FREE_INCOMING_CONNECTIONS,
            Self::Banned => ID_CONNECTION_BANNED,
            Self::InvalidPassword => ID_INVALID_PASSWORD,
        }
    }

    /// Encodes the rejection.
    pub fn encode(self, profile: OfflineProfile) -> Vec<u8> {
        let mut writer = Writer::with_capacity(25);
        writer.u8(self.id());
        if let Self::AlreadyConnected { server_guid } = self {
            writer.bytes(&MAGIC).u64_be(server_guid);
        }
        let _ = profile;
        writer.into_inner()
    }
}

/// A decoded offline message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OfflinePacket<'a> {
    /// Unconnected ping.
    UnconnectedPing {
        /// True for the open-connection form.
        open: bool,
        /// Sender timestamp.
        time: u64,
        /// Sender GUID.
        guid: u64,
    },
    /// Unconnected pong with an opaque advertisement string.
    UnconnectedPong {
        /// Echoed timestamp.
        time: u64,
        /// Server GUID.
        server_guid: u64,
        /// Server advertisement string.
        server_id: &'a [u8],
    },
    /// Open Connection Request 1.
    OpenConnectionRequest1 {
        /// RakNet protocol version.
        protocol_version: u8,
        /// Padding length.
        padding_len: usize,
        /// MTU inferred from the datagram length.
        inferred_mtu: u32,
    },
    /// Open Connection Reply 1.
    OpenConnectionReply1 {
        /// Server GUID.
        server_guid: u64,
        /// Security branch flag (must be false).
        use_security: bool,
        /// Negotiated MTU.
        mtu: u16,
    },
    /// Open Connection Request 2.
    OpenConnectionRequest2(OpenConnectionRequest2),
    /// Open Connection Reply 2.
    OpenConnectionReply2(OpenConnectionReply2),
    /// Connection Request.
    ConnectionRequest {
        /// Client GUID.
        client_guid: u64,
        /// Client timestamp.
        time: u64,
        /// Security flag (must be false).
        use_security: bool,
        /// Raw password remainder.
        password: &'a [u8],
    },
    /// Connection Request Accepted.
    ConnectionRequestAccepted(ConnectionRequestAccepted),
    /// New Incoming Connection.
    NewIncomingConnection(NewIncomingConnection),
    /// Disconnection notification with an optional Roblox reason.
    Disconnect {
        /// The 32-bit reason when present.
        reason: Option<i32>,
    },
    /// A connection rejection.
    Rejection(Rejection),
    /// Incompatible Protocol Version.
    IncompatibleProtocolVersion {
        /// The server's RakNet protocol version.
        protocol_version: u8,
        /// Server GUID.
        server_guid: u64,
    },
    /// A Roblox MTU/clock probe (`0x51`-`0x56`), passed through opaquely.
    MtuProbe {
        /// Probe message ID.
        id: u8,
        /// Opaque probe body.
        body: &'a [u8],
    },
    /// A bare connected ping/pong padding datagram observed before the join.
    Pad {
        /// Message ID (`0x00` or `0x03`).
        id: u8,
        /// Opaque remainder.
        body: &'a [u8],
    },
}

/// Decodes one offline UDP payload, accepting both ID generations and
/// enforcing `limits`.
pub fn decode_offline<'a>(data: &'a [u8], limits: &Limits) -> Result<OfflinePacket<'a>> {
    let mut reader = Reader::new(data);
    let id = reader.u8()?;
    match id {
        ID_UNCONNECTED_PING | ID_UNCONNECTED_PING_OPEN => {
            let time = reader.u64_be()?;
            let magic = reader.bytes(16)?;
            if magic != MAGIC {
                return Err(Error::InvalidMagic);
            }
            let guid = reader.u64_be()?;
            require_empty(&reader)?;
            Ok(OfflinePacket::UnconnectedPing {
                open: id == ID_UNCONNECTED_PING_OPEN,
                time,
                guid,
            })
        }
        ID_UNCONNECTED_PONG => {
            let time = reader.u64_be()?;
            let server_guid = reader.u64_be()?;
            let magic = reader.bytes(16)?;
            if magic != MAGIC {
                return Err(Error::InvalidMagic);
            }
            let len = reader.u16_be()? as usize;
            if len > limits.max_server_id_bytes {
                return Err(Error::LimitExceeded {
                    what: "server advertisement string",
                    limit: limits.max_server_id_bytes,
                });
            }
            let server_id = reader.bytes(len)?;
            require_empty(&reader)?;
            Ok(OfflinePacket::UnconnectedPong {
                time,
                server_guid,
                server_id,
            })
        }
        ID_OCR1 | ID_OCR1_LEGACY => {
            let magic = reader.bytes(16)?;
            if magic != MAGIC {
                return Err(Error::InvalidMagic);
            }
            let protocol_version = reader.u8()?;
            let padding_len = reader.remaining();
            let inferred_mtu = OpenConnectionRequest1::inferred_mtu(data.len());
            Ok(OfflinePacket::OpenConnectionRequest1 {
                protocol_version,
                padding_len,
                inferred_mtu,
            })
        }
        ID_REPLY1 | ID_OCR2_REPLY1_LEGACY => {
            let magic = reader.bytes(16)?;
            if magic != MAGIC {
                return Err(Error::InvalidMagic);
            }
            let server_guid = reader.u64_be()?;
            let use_security = read_bool(&mut reader)?;
            let mtu = reader.u16_be()?;
            require_empty(&reader)?;
            Ok(OfflinePacket::OpenConnectionReply1 {
                server_guid,
                use_security,
                mtu,
            })
        }
        ID_OCR2 | ID_OCR2_LEGACY => {
            let magic = reader.bytes(16)?;
            if magic != MAGIC {
                return Err(Error::InvalidMagic);
            }
            let server = Address::decode(&mut reader)?;
            let mtu = reader.u16_be()?;
            let client_guid = reader.u64_be()?;
            let supported_version = reader.u32_be()?;
            let capabilities = reader.u64_be()?;
            require_empty(&reader)?;
            Ok(OfflinePacket::OpenConnectionRequest2(
                OpenConnectionRequest2 {
                    server,
                    mtu,
                    client_guid,
                    supported_version,
                    capabilities,
                },
            ))
        }
        ID_REPLY2 | ID_REPLY2_LEGACY => {
            let magic = reader.bytes(16)?;
            if magic != MAGIC {
                return Err(Error::InvalidMagic);
            }
            let server_guid = reader.u64_be()?;
            let client = Address::decode(&mut reader)?;
            let mtu = reader.u16_be()?;
            let use_security = read_bool(&mut reader)?;
            let supported_version = reader.u32_be()?;
            let capabilities = reader.u64_be()?;
            require_empty(&reader)?;
            Ok(OfflinePacket::OpenConnectionReply2(OpenConnectionReply2 {
                server_guid,
                client,
                mtu,
                use_security,
                supported_version,
                capabilities,
            }))
        }
        ID_CONNECTION_REQUEST => {
            let client_guid = reader.u64_be()?;
            let time = reader.u64_be()?;
            let use_security = read_bool(&mut reader)?;
            let password = reader.rest_bounded(limits.max_password_bytes)?;
            Ok(OfflinePacket::ConnectionRequest {
                client_guid,
                time,
                use_security,
                password,
            })
        }
        ID_CONNECTION_REQUEST_ACCEPTED => {
            let client = Address::decode(&mut reader)?;
            let system_index = reader.u16_be()?;
            let mut internal = [NULL_ADDRESS; 10];
            for address in &mut internal {
                *address = Address::decode(&mut reader)?;
            }
            let ping_time = reader.u64_be()?;
            let pong_time = reader.u64_be()?;
            // A server may append a connected-pong payload; ignore it.
            Ok(OfflinePacket::ConnectionRequestAccepted(
                ConnectionRequestAccepted {
                    client,
                    system_index,
                    internal,
                    ping_time,
                    pong_time,
                },
            ))
        }
        ID_NEW_INCOMING_CONNECTION => {
            let server = Address::decode(&mut reader)?;
            let mut internal = [NULL_ADDRESS; 10];
            for address in &mut internal {
                *address = Address::decode(&mut reader)?;
            }
            let ping_time = reader.u64_be()?;
            let pong_time = reader.u64_be()?;
            Ok(OfflinePacket::NewIncomingConnection(
                NewIncomingConnection {
                    server,
                    internal,
                    ping_time,
                    pong_time,
                },
            ))
        }
        ID_DISCONNECTION_NOTIFICATION => {
            let reason = if reader.is_empty() {
                None
            } else {
                Some(reader.i32_be()?)
            };
            require_empty(&reader)?;
            Ok(OfflinePacket::Disconnect { reason })
        }
        ID_CONNECTION_ATTEMPT_FAILED => {
            require_empty(&reader)?;
            Ok(OfflinePacket::Rejection(Rejection::ConnectionAttemptFailed))
        }
        ID_ALREADY_CONNECTED => {
            let magic = reader.bytes(16)?;
            if magic != MAGIC {
                return Err(Error::InvalidMagic);
            }
            let server_guid = reader.u64_be()?;
            require_empty(&reader)?;
            Ok(OfflinePacket::Rejection(Rejection::AlreadyConnected {
                server_guid,
            }))
        }
        ID_NO_FREE_INCOMING_CONNECTIONS => {
            require_empty(&reader)?;
            Ok(OfflinePacket::Rejection(
                Rejection::NoFreeIncomingConnections,
            ))
        }
        ID_CONNECTION_BANNED => {
            require_empty(&reader)?;
            Ok(OfflinePacket::Rejection(Rejection::Banned))
        }
        ID_INVALID_PASSWORD => {
            require_empty(&reader)?;
            Ok(OfflinePacket::Rejection(Rejection::InvalidPassword))
        }
        ID_INCOMPATIBLE_PROTOCOL_VERSION => {
            let protocol_version = reader.u8()?;
            let magic = reader.bytes(16)?;
            if magic != MAGIC {
                return Err(Error::InvalidMagic);
            }
            let server_guid = reader.u64_be()?;
            require_empty(&reader)?;
            Ok(OfflinePacket::IncompatibleProtocolVersion {
                protocol_version,
                server_guid,
            })
        }
        ID_MTU_PING_1..=ID_MTU_PONG_3 => {
            let body = reader.rest_bounded(limits.max_message_bytes)?;
            Ok(OfflinePacket::MtuProbe { id, body })
        }
        0x00 | 0x03 => {
            let body = reader.rest_bounded(limits.max_message_bytes)?;
            Ok(OfflinePacket::Pad { id, body })
        }
        other => Err(Error::UnknownPacketId(other)),
    }
}

fn read_bool(reader: &mut Reader<'_>) -> Result<bool> {
    let value = reader.u8()?;
    match value {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(Error::Malformed("boolean byte is neither 0 nor 1")),
    }
}

fn require_empty(reader: &Reader<'_>) -> Result<()> {
    if reader.is_empty() {
        Ok(())
    } else {
        Err(Error::Malformed("unexpected trailing bytes"))
    }
}

/// Encodes a disconnection notification with an optional Roblox reason.
pub fn encode_disconnect(reason: Option<i32>, profile: OfflineProfile) -> Vec<u8> {
    let mut writer = Writer::with_capacity(5);
    writer.u8(ID_DISCONNECTION_NOTIFICATION);
    if let Some(reason) = reason {
        writer.u32_be(reason as u32);
    }
    let _ = profile;
    writer.into_inner()
}

/// Encodes an Incompatible Protocol Version message.
pub fn encode_incompatible_protocol(protocol_version: u8, server_guid: u64) -> Vec<u8> {
    let mut writer = Writer::with_capacity(26);
    writer
        .u8(ID_INCOMPATIBLE_PROTOCOL_VERSION)
        .u8(protocol_version)
        .bytes(&MAGIC)
        .u64_be(server_guid);
    writer.into_inner()
}

/// Maps an MTU ping ID to its matching pong ID.
pub const fn mtu_pong_id(ping: u8) -> Option<u8> {
    match ping {
        ID_MTU_PING_1 => Some(0x54),
        0x52 => Some(0x55),
        0x53 => Some(0x56),
        _ => None,
    }
}

/// The largest UDP payload that fits `mtu` with the stated IP overhead.
pub fn payload_limit(mtu: u16, ipv6: bool) -> u16 {
    let overhead = if ipv6 { IPV6_OVERHEAD } else { IPV4_OVERHEAD };
    mtu.saturating_sub(overhead as u16)
}

/// Selects the largest standard MTU candidate that fits both the path and the
/// server's configured maximum.
pub fn select_mtu(inferred: u32, maximum: u16) -> Result<u16> {
    if maximum < MIN_MTU {
        return Err(Error::Malformed(
            "configured MTU maximum is below 576 bytes",
        ));
    }
    let path = inferred.min(u32::from(maximum));
    MTU_CANDIDATES
        .iter()
        .copied()
        .find(|candidate| u32::from(*candidate) <= path)
        .ok_or(Error::Malformed("path MTU is below 576 bytes"))
}

/// Client-side MTU candidate sequencing for the OCR1 probe.
#[derive(Debug, Clone)]
pub struct MtuDiscovery {
    candidates: Vec<u16>,
    index: usize,
    attempts: u32,
}

impl Default for MtuDiscovery {
    fn default() -> Self {
        Self::new()
    }
}

impl MtuDiscovery {
    /// Probes the stock trio 1492, 1200, 576.
    pub fn new() -> Self {
        Self {
            candidates: MTU_CANDIDATES.to_vec(),
            index: 0,
            attempts: 0,
        }
    }

    /// Probes only candidates that do not exceed `maximum`.
    pub fn with_maximum(maximum: u16) -> Result<Self> {
        let candidates: Vec<u16> = MTU_CANDIDATES
            .iter()
            .copied()
            .filter(|candidate| *candidate <= maximum)
            .collect();
        if candidates.is_empty() {
            return Err(Error::Malformed("server maximum MTU is below 576 bytes"));
        }
        Ok(Self {
            candidates,
            index: 0,
            attempts: 0,
        })
    }

    /// The MTU currently being probed.
    pub fn current(&self) -> Option<u16> {
        self.candidates.get(self.index).copied()
    }

    /// The number of sends already made at the current candidate.
    pub fn attempts(&self) -> u32 {
        self.attempts
    }

    /// Records one send. Returns `true` when the candidate changed, and
    /// `false` when the probe is exhausted.
    pub fn record_attempt(&mut self, attempts_per_size: u32) -> bool {
        self.attempts += 1;
        if self.attempts < attempts_per_size.max(1) {
            return true;
        }
        self.attempts = 0;
        self.index += 1;
        self.index < self.candidates.len()
    }

    /// Builds the OCR1 request for the current candidate.
    pub fn request(&self, protocol_version: u8) -> Result<OpenConnectionRequest1> {
        let mtu = self
            .current()
            .ok_or(Error::TimedOut("all MTU candidates were probed"))?;
        OpenConnectionRequest1::for_mtu(mtu, protocol_version)
    }

    /// Accepts a Reply 1 MTU, clamped to `maximum`.
    pub fn accept_reply(&self, reply_mtu: u16, maximum: u16) -> Result<u16> {
        if reply_mtu < MIN_MTU {
            return Err(Error::Malformed("negotiated MTU is below 576 bytes"));
        }
        Ok(reply_mtu.min(maximum.max(MIN_MTU)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        text.split_whitespace()
            .map(|byte| u8::from_str_radix(byte, 16).unwrap())
            .collect()
    }

    const LIMITS: Limits = Limits::DEFAULT;

    #[test]
    fn v1_unconnected_ping() {
        let bytes = hex("01 00 00 00 00 00 00 04 D2 \
             00 FF FF 00 FE FE FE FE FD FD FD FD 12 34 56 78 \
             01 23 45 67 89 AB CD EF");
        let ping = UnconnectedPing {
            open: false,
            time: 1234,
            guid: 0x0123_4567_89AB_CDEF,
        };
        assert_eq!(ping.encode(OfflineProfile::Current), bytes);
        assert_eq!(
            decode_offline(&bytes, &LIMITS).unwrap(),
            OfflinePacket::UnconnectedPing {
                open: false,
                time: 1234,
                guid: 0x0123_4567_89AB_CDEF
            }
        );
    }

    #[test]
    fn v2_unconnected_pong() {
        let bytes = hex("1C 00 00 00 00 00 00 04 D2 \
             0F ED CB A9 87 65 43 21 \
             00 FF FF 00 FE FE FE FE FD FD FD FD 12 34 56 78 \
             00 15 \
             72 75 73 74 62 6C 6F 78 3B 30 3B 31 38 31 38 3B 30 3B 30 3B 30");
        let pong = UnconnectedPong {
            time: 1234,
            server_guid: 0x0FED_CBA9_8765_4321,
            server_id: b"rustblox;0;1818;0;0;0",
        };
        assert_eq!(pong.encode(OfflineProfile::Current).unwrap(), bytes);
        match decode_offline(&bytes, &LIMITS).unwrap() {
            OfflinePacket::UnconnectedPong {
                time,
                server_guid,
                server_id,
            } => {
                assert_eq!(time, 1234);
                assert_eq!(server_guid, 0x0FED_CBA9_8765_4321);
                assert_eq!(server_id, b"rustblox;0;1818;0;0;0");
            }
            other => panic!("unexpected packet: {other:?}"),
        }
    }

    #[test]
    fn v3_ocr1_current_and_legacy() {
        let bytes =
            hex("7B 00 FF FF 00 FE FE FE FE FD FD FD FD 12 34 56 78 05 00 00 00 00 00 00 00 00");
        let request = OpenConnectionRequest1 {
            protocol_version: 5,
            padding_len: 8,
        };
        assert_eq!(request.encode(OfflineProfile::Current), bytes);
        assert_eq!(
            decode_offline(&bytes, &LIMITS).unwrap(),
            OfflinePacket::OpenConnectionRequest1 {
                protocol_version: 5,
                padding_len: 8,
                inferred_mtu: 54
            }
        );
        let mut legacy = bytes.clone();
        legacy[0] = ID_OCR1_LEGACY;
        assert!(decode_offline(&legacy, &LIMITS).is_ok());
        let current = bytes.clone();
        assert!(decode_offline(&current, &LIMITS).is_ok());
    }

    #[test]
    fn v4_reply1() {
        let bytes = hex("7E 00 FF FF 00 FE FE FE FE FD FD FD FD 12 34 56 78 \
             0F ED CB A9 87 65 43 21 00 04 B0");
        let reply = OpenConnectionReply1 {
            server_guid: 0x0FED_CBA9_8765_4321,
            use_security: false,
            mtu: 1200,
        };
        assert_eq!(reply.encode(OfflineProfile::Current), bytes);
        match decode_offline(&bytes, &LIMITS).unwrap() {
            OfflinePacket::OpenConnectionReply1 {
                server_guid,
                use_security,
                mtu,
            } => {
                assert_eq!(server_guid, 0x0FED_CBA9_8765_4321);
                assert!(!use_security);
                assert_eq!(mtu, 1200);
            }
            other => panic!("unexpected packet: {other:?}"),
        }
    }

    #[test]
    fn v5_ocr2() {
        let bytes = hex("78 00 FF FF 00 FE FE FE FE FD FD FD FD 12 34 56 78 \
             04 3F FF FD FE D1 88 \
             04 B0 \
             01 23 45 67 89 AB CD EF \
             00 00 00 24 \
             00 00 00 00 00 00 2C FE");
        let request = OpenConnectionRequest2 {
            server: Address::ipv4([192, 0, 2, 1], 53640),
            mtu: 1200,
            client_guid: 0x0123_4567_89AB_CDEF,
            supported_version: 36,
            capabilities: 0x2CFE,
        };
        assert_eq!(request.encode(OfflineProfile::Current), bytes);
        match decode_offline(&bytes, &LIMITS).unwrap() {
            OfflinePacket::OpenConnectionRequest2(decoded) => assert_eq!(decoded, request),
            other => panic!("unexpected packet: {other:?}"),
        }
    }

    #[test]
    fn v6_reply2() {
        let bytes = hex("7D 00 FF FF 00 FE FE FE FE FD FD FD FD 12 34 56 78 \
             0F ED CB A9 87 65 43 21 \
             04 3F FF FD FE D1 88 \
             04 B0 00 00 00 00 24 00 00 00 00 00 00 2C FE");
        let reply = OpenConnectionReply2 {
            server_guid: 0x0FED_CBA9_8765_4321,
            client: Address::ipv4([192, 0, 2, 1], 53640),
            mtu: 1200,
            use_security: false,
            supported_version: 36,
            capabilities: 0x2CFE,
        };
        assert_eq!(reply.encode(OfflineProfile::Current), bytes);
        match decode_offline(&bytes, &LIMITS).unwrap() {
            OfflinePacket::OpenConnectionReply2(decoded) => assert_eq!(decoded, reply),
            other => panic!("unexpected packet: {other:?}"),
        }
    }

    #[test]
    fn v7_connection_request() {
        let bytes = hex("09 01 23 45 67 89 AB CD EF \
             00 00 00 00 00 00 04 D2 \
             00 \
             5E 11");
        let request = ConnectionRequest {
            client_guid: 0x0123_4567_89AB_CDEF,
            time: 1234,
            use_security: false,
            password: &STUDIO_PASSWORD,
        };
        assert_eq!(request.encode(OfflineProfile::Current), bytes);
        match decode_offline(&bytes, &LIMITS).unwrap() {
            OfflinePacket::ConnectionRequest {
                client_guid,
                time,
                use_security,
                password,
            } => {
                assert_eq!(client_guid, 0x0123_4567_89AB_CDEF);
                assert_eq!(time, 1234);
                assert!(!use_security);
                assert_eq!(password, &STUDIO_PASSWORD);
            }
            other => panic!("unexpected packet: {other:?}"),
        }
    }

    #[test]
    fn v8_connection_request_accepted() {
        let mut bytes = hex("10 04 3F FF FD FE D1 88 00 00");
        for _ in 0..10 {
            bytes.extend_from_slice(&hex("04 FF FF FF FF 00 00"));
        }
        bytes.extend_from_slice(&hex("00 00 00 00 00 00 04 D2 00 00 00 00 00 00 04 D3"));
        assert_eq!(bytes.len(), 96);
        let accepted = ConnectionRequestAccepted {
            client: Address::ipv4([192, 0, 2, 1], 53640),
            system_index: 0,
            internal: ConnectionRequestAccepted::NULL_INTERNAL,
            ping_time: 1234,
            pong_time: 1235,
        };
        assert_eq!(accepted.encode(OfflineProfile::Current), bytes);
        match decode_offline(&bytes, &LIMITS).unwrap() {
            OfflinePacket::ConnectionRequestAccepted(decoded) => assert_eq!(decoded, accepted),
            other => panic!("unexpected packet: {other:?}"),
        }
    }

    #[test]
    fn v9_new_incoming_connection() {
        let mut bytes = hex("13 04 3F FF FD FE D1 88");
        for _ in 0..10 {
            bytes.extend_from_slice(&hex("04 FF FF FF FF 00 00"));
        }
        bytes.extend_from_slice(&hex("00 00 00 00 00 00 04 D3 00 00 00 00 00 00 04 D4"));
        assert_eq!(bytes.len(), 94);
        let incoming = NewIncomingConnection {
            server: Address::ipv4([192, 0, 2, 1], 53640),
            internal: ConnectionRequestAccepted::NULL_INTERNAL,
            ping_time: 1235,
            pong_time: 1236,
        };
        assert_eq!(incoming.encode(OfflineProfile::Current), bytes);
        match decode_offline(&bytes, &LIMITS).unwrap() {
            OfflinePacket::NewIncomingConnection(decoded) => assert_eq!(decoded, incoming),
            other => panic!("unexpected packet: {other:?}"),
        }
    }

    #[test]
    fn rejections_and_disconnect() {
        let banned = Rejection::Banned.encode(OfflineProfile::Current);
        assert_eq!(banned, [ID_CONNECTION_BANNED]);
        assert_eq!(
            decode_offline(&banned, &LIMITS).unwrap(),
            OfflinePacket::Rejection(Rejection::Banned)
        );

        let already = Rejection::AlreadyConnected {
            server_guid: 0x0FED_CBA9_8765_4321,
        }
        .encode(OfflineProfile::Current);
        assert_eq!(
            decode_offline(&already, &LIMITS).unwrap(),
            OfflinePacket::Rejection(Rejection::AlreadyConnected {
                server_guid: 0x0FED_CBA9_8765_4321
            })
        );

        let disconnect = encode_disconnect(Some(0x0104), OfflineProfile::Current);
        assert_eq!(
            decode_offline(&disconnect, &LIMITS).unwrap(),
            OfflinePacket::Disconnect {
                reason: Some(0x0104)
            }
        );
        assert_eq!(
            decode_offline(&[ID_DISCONNECTION_NOTIFICATION], &LIMITS).unwrap(),
            OfflinePacket::Disconnect { reason: None }
        );
    }

    #[test]
    fn incompatible_version() {
        let bytes = encode_incompatible_protocol(5, 0x0FED_CBA9_8765_4321);
        assert_eq!(
            decode_offline(&bytes, &LIMITS).unwrap(),
            OfflinePacket::IncompatibleProtocolVersion {
                protocol_version: 5,
                server_guid: 0x0FED_CBA9_8765_4321
            }
        );
    }

    #[test]
    fn mtu_negotiation() {
        assert_eq!(select_mtu(1492, 1200).unwrap(), 1200);
        assert_eq!(select_mtu(1492, 1492).unwrap(), 1492);
        assert_eq!(select_mtu(1200, 9000).unwrap(), 1200);
        assert_eq!(select_mtu(600, 9000).unwrap(), 576);
        assert!(select_mtu(575, 9000).is_err());

        let request = OpenConnectionRequest1::for_mtu(1200, 5).unwrap();
        assert_eq!(request.padding_len, 1154);
        assert_eq!(
            OpenConnectionRequest1::inferred_mtu(18 + request.padding_len),
            1200
        );

        let mut discovery = MtuDiscovery::new();
        assert_eq!(discovery.current(), Some(1492));
        assert_eq!(discovery.request(5).unwrap().padding_len, 1446);
        assert!(discovery.record_attempt(12));
        for _ in 1..12 {
            assert!(discovery.record_attempt(12));
        }
        assert_eq!(discovery.current(), Some(1200));
        for _ in 0..12 {
            assert!(discovery.record_attempt(12));
        }
        assert_eq!(discovery.current(), Some(576));
        for _ in 0..11 {
            assert!(discovery.record_attempt(12));
        }
        assert!(!discovery.record_attempt(12));
        assert_eq!(discovery.current(), None);
        assert!(discovery.request(5).is_err());
    }

    #[test]
    fn malformed_offline_inputs_are_errors() {
        let bytes = hex("7E 00 FF FF 00 FE FE FE FE FD FD FD FD 12 34 56 78 \
             0F ED CB A9 87 65 43 21 00 04 B0");
        for cut in 0..bytes.len() {
            assert!(decode_offline(&bytes[..cut], &LIMITS).is_err());
        }
        let mut bad_magic = bytes.clone();
        bad_magic[1] = 0xAA;
        assert_eq!(
            decode_offline(&bad_magic, &LIMITS).unwrap_err(),
            Error::InvalidMagic
        );
        assert_eq!(
            decode_offline(&[0xEE], &LIMITS).unwrap_err(),
            Error::UnknownPacketId(0xEE)
        );
        let oversized = hex(
            "1C 00 00 00 00 00 00 00 01 00 00 00 00 00 00 00 02 00 FF FF 00 FE FE FE FE FD FD FD FD 12 34 56 78 10 01",
        );
        assert!(matches!(
            decode_offline(&oversized, &LIMITS),
            Err(Error::LimitExceeded { .. })
        ));
    }
}
