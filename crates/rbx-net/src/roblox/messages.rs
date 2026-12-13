//! The join and post-join messages carried above RakNet.
//!
//! These are the opaque `0x81`-`0xA7` application messages the session layer
//! owns: the client's `0xA7`/`0x90`/`0x92`/`0x8A`/`0x8F` join, the server's
//! `0x93`/`0x9B`/`0x81`/`0x97`/`0x84` reply, the `0x04` marker echo and the
//! `0x98` kick text.
//!
//! # Confidence
//!
//! The layouts follow `docs/spec/net-transport-roblox.md` section 8 and
//! `docs/spec/net-application-roblox.md` section 5. Where those documents
//! label a choice OPEN or LOW, the choice is isolated in a constant or a
//! single function:
//!
//! - [`CLIENT_INFO_FLAGS`] fixes the pre-JSON flag-list width of `0x90` to one
//!   byte, the run-together "short flags list" of section 8.4 (`[INFERENCE]`).
//! - [`TICKET_HASH_OFFSET`] and [`ticket_hash`] define the `0x8A` self-check.
//!   The writer and hash are recovered: XXH32 with seed 1, then the build
//!   mixer in [`crate::roblox::build_security`].
//! - [`SCHEMA_MAGIC`] is the two-byte `0x97` codec selector this crate writes.
//!   Observed pairs differ per place; the decoder accepts any pair through the
//!   shape check in `rbx-raknet`.
//! - [`MARKER_LITTLE_ENDIAN`] selects the `0x84`/`0x04` byte order. The current
//!   observation is little-endian; the legacy dissector is big-endian.
//! - [`Globals`] writes and reads the fully documented six-flag Player layout
//!   with both script keys present. The current profile's longer prefix and
//!   optional trailing byte are OPEN and are not guessed here.
//! - [`SubmitTicket`] has separate current (little-endian version word and
//!   trailing `0xC001CAFE`) and legacy (big-endian, extra data-model and Luau
//!   fields) forms. The encoder writes the current form; the decoder accepts
//!   both and chooses by the trailing magic.

use std::fmt;

use zeroize::Zeroize as _;

use rbx_raknet::roblox::{BatchData, SchemaFormat};
use rbx_raknet::wire::{Reader, Writer};

use crate::roblox::build_security::{CRYPTO_HASH, SECURITY_KEY, ticket_hash, ticket_hash_xor};
use crate::roblox::error::{DecodeError, Error};

/// Client information (`0x90`).
pub const ID_CLIENT_INFO: u8 = 0x90;
/// Place/nonce verification (`0x92`).
pub const ID_PLACE_NONCE: u8 = 0x92;
/// Join request / submit ticket (`0x8A`).
pub const ID_SUBMIT_TICKET: u8 = 0x8A;
/// Preferred spawn name (`0x8F`).
pub const ID_SPAWN_NAME: u8 = 0x8F;
/// Early shared-string hashes / data ping (`0xA7`).
pub const ID_EARLY_DATA: u8 = 0xA7;
/// Ticket proof (`0xA8`), sent before `0x90`.
pub const ID_TICKET_PROOF: u8 = 0xA8;
/// Feature/network-settings reply (`0x93`).
pub const ID_FEATURE_REPLY: u8 = 0x93;
/// Luau challenge (`0x9B`).
pub const ID_CHALLENGE: u8 = 0x9B;
/// Globals, peer id and service roots (`0x81`).
pub const ID_GLOBALS: u8 = 0x81;
/// Schema and join snapshot (`0x97`).
pub const ID_SCHEMA: u8 = 0x97;
/// Server marker (`0x84`).
pub const ID_MARKER: u8 = 0x84;
/// Marker acknowledgement (`0x04`).
pub const ID_MARKER_ACK: u8 = 0x04;
/// Kick message (`0x98`).
pub const ID_KICK: u8 = 0x98;

/// The fixed offset between the two `0x8A` ticket self-check words.
///
/// The second word is `first + 0xF4520FF3` mod 2^32, which is the same as
/// `first - 0x0BADF00D` mod 2^32; the check below is therefore 32-bit.
pub const TICKET_HASH_OFFSET: u64 = 0x0BAD_F00D;

/// The number of flag bytes before the `0x90` JSON document.
///
/// Section 8.4 says "a short flags list"; one byte is the simplest reading and
/// is isolated here (`[INFERENCE]`).
pub const CLIENT_INFO_FLAGS: usize = 1;

/// The `0x97` codec/version selector this crate writes (`[INFERENCE]`).
pub const SCHEMA_MAGIC: [u8; 2] = [0xA3, 0xCF];

/// Whether the `0x84`/`0x04` marker is little-endian.
///
/// The current profile is little-endian (`[INFERENCE]` from one observation);
/// the legacy dissector is big-endian. Isolated so a capture can switch it.
pub const MARKER_LITTLE_ENDIAN: bool = true;

/// Policy caps for the join-message decoders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JoinLimits {
    /// Largest accepted `0x8A` client ticket.
    pub max_ticket_bytes: usize,
    /// Largest accepted `0x90` JSON document.
    pub max_client_info_bytes: usize,
    /// Largest accepted `0x8A` security key.
    pub max_security_key_bytes: usize,
    /// Largest accepted platform or product string.
    pub max_product_bytes: usize,
    /// Largest accepted `0x8A` session id.
    pub max_session_id_bytes: usize,
    /// Largest accepted `0x8F` spawn name.
    pub max_spawn_name_bytes: usize,
    /// Largest accepted `0x9B` challenge script.
    pub max_challenge_bytes: usize,
    /// Largest accepted `0x98` kick message.
    pub max_kick_bytes: usize,
    /// Largest accepted `0x93` entry count.
    pub max_feature_entries: usize,
    /// Largest accepted `0x93` name or value.
    pub max_feature_text_bytes: usize,
    /// Largest accepted `0xA7` body.
    pub max_early_data_bytes: usize,
    /// Largest accepted `0x81` service count.
    pub max_services: usize,
    /// Largest accepted decompressed `0x97` payload.
    pub max_schema_bytes: usize,
}

impl JoinLimits {
    /// The defaults documented on this type.
    pub const DEFAULT: Self = Self {
        max_ticket_bytes: 16 * 1024,
        max_client_info_bytes: 64 * 1024,
        max_security_key_bytes: 1024,
        max_product_bytes: 256,
        max_session_id_bytes: 8 * 1024,
        max_spawn_name_bytes: 1024,
        max_challenge_bytes: 16 * 1024,
        max_kick_bytes: 4 * 1024,
        max_feature_entries: 4096,
        max_feature_text_bytes: 8 * 1024,
        max_early_data_bytes: 4 * 1024,
        max_services: 1024,
        max_schema_bytes: 8 * 1024 * 1024,
    };
}

impl Default for JoinLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

fn check_limit(field: &'static str, length: usize, limit: usize) -> Result<(), Error> {
    if length > limit {
        Err(Error::LimitExceeded { field, limit })
    } else {
        Ok(())
    }
}

fn strip_id(message: &[u8], expected: u8) -> Result<&[u8], DecodeError> {
    match message.split_first() {
        Some((found, body)) if *found == expected => Ok(body),
        Some((found, _)) => Err(DecodeError::UnexpectedId {
            expected,
            found: *found,
        }),
        None => Err(DecodeError::Truncated {
            needed: 1,
            remaining: 0,
        }),
    }
}

fn finish(reader: &Reader<'_>) -> Result<(), DecodeError> {
    if reader.is_empty() {
        Ok(())
    } else {
        Err(DecodeError::TrailingBytes {
            remaining: reader.remaining(),
        })
    }
}

fn decode_bool(byte: u8, field: &'static str) -> Result<bool, DecodeError> {
    match byte {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(DecodeError::InvalidField(field)),
    }
}

/// A 0x83-chain referent: a peer namespace plus an instance id.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Referent {
    /// Peer namespace. Zero is the null referent.
    pub peer: u32,
    /// Instance id within the namespace.
    pub instance: u32,
}

impl Referent {
    /// The null referent.
    pub const NULL: Self = Self {
        peer: 0,
        instance: 0,
    };

    /// True for the null referent.
    pub const fn is_null(self) -> bool {
        self.peer == 0
    }

    /// Reads one referent.
    pub fn decode(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let peer = u32::try_from(reader.var_uint()?)
            .map_err(|_| DecodeError::InvalidField("referent peer"))?;
        if peer == 0 {
            return Ok(Self::NULL);
        }
        Ok(Self {
            peer,
            instance: reader.u32_le()?,
        })
    }

    /// Writes one referent.
    pub fn encode(&self, writer: &mut Writer) {
        writer.var_uint(u64::from(self.peer));
        if self.peer != 0 {
            writer.u32_le(self.instance);
        }
    }
}

/// `0xA7` early data: a `u16` count of 16-byte shared-string hashes.
///
/// Section 8.2 records two candidate identities (`ID_EARLY_DATA_PING` and
/// `SharedStringHashes`). The observed current body is the count/hash form; a
/// rustblox peer must accept any bounded body and must not require this
/// message before joining, so the session treats it as optional.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EarlyData {
    /// The hashes, in order.
    pub hashes: Vec<[u8; 16]>,
}

impl EarlyData {
    /// Encodes the full message.
    pub fn encode(&self, limits: &JoinLimits) -> Result<Vec<u8>, Error> {
        let body_length = self
            .hashes
            .len()
            .checked_mul(16)
            .and_then(|length| length.checked_add(2))
            .ok_or(Error::LimitExceeded {
                field: "early data",
                limit: limits.max_early_data_bytes,
            })?;
        check_limit("early data", body_length, limits.max_early_data_bytes)?;
        let count = u16::try_from(self.hashes.len()).map_err(|_| Error::LimitExceeded {
            field: "early data hashes",
            limit: usize::from(u16::MAX),
        })?;
        let mut writer = Writer::with_capacity(1 + body_length);
        writer.u8(ID_EARLY_DATA).u16_le(count);
        for hash in &self.hashes {
            writer.bytes(hash);
        }
        Ok(writer.into_inner())
    }

    /// Decodes the full message.
    pub fn decode(message: &[u8], limits: &JoinLimits) -> Result<Self, DecodeError> {
        let body = strip_id(message, ID_EARLY_DATA)?;
        if body.len() > limits.max_early_data_bytes {
            return Err(DecodeError::LimitExceeded {
                field: "early data",
                limit: limits.max_early_data_bytes,
            });
        }
        let mut reader = Reader::new(body);
        let count = usize::from(reader.u16_le()?);
        let expected = count
            .checked_mul(16)
            .ok_or(DecodeError::InvalidField("early data count"))?;
        if reader.remaining() < expected {
            return Err(DecodeError::Truncated {
                needed: expected,
                remaining: reader.remaining(),
            });
        }
        let mut hashes = Vec::with_capacity(count);
        for _ in 0..count {
            let mut hash = [0u8; 16];
            hash.copy_from_slice(reader.bytes(16)?);
            hashes.push(hash);
        }
        finish(&reader)?;
        Ok(Self { hashes })
    }
}

/// The version-1 `0x90` envelope the current official clients write.
///
/// Layout after the id: `01`, the protocol version (`u32` LE), zero to two
/// capability bytes, a `u16` LE count of synchronised flag names (each a
/// one-byte length and the name), the JSON document as a varstring, and a
/// per-build trailer of 32-bit words (`docs/spec/rtcio-app.md` §8.14).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientInfoV1 {
    /// The protocol version word, the same value `0x8A` carries.
    pub protocol_version: u32,
    /// The capability bytes between the version word and the flag list.
    pub capabilities: Vec<u8>,
    /// The synchronised flag names.
    pub sync_flags: Vec<Vec<u8>>,
    /// The per-build trailer after the document.
    pub trailer: Vec<u8>,
}

/// Builds the `0xA8` ticket proof from a client ticket.
///
/// The ticket is `;`-separated: an ISO timestamp, three base64 fields and a
/// decimal version. The message is `A8`, the version as one byte, then the
/// decoded third and fourth fields, each behind a one-byte length
/// (`docs/spec/rtcio-app.md` §8.14). Returns `None` when the ticket does not
/// have that shape; the official client then sends no `0xA8`.
#[must_use]
pub fn encode_ticket_proof(ticket: &[u8]) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(ticket).ok()?;
    let parts: Vec<&str> = text.split(';').collect();
    if parts.len() < 5 {
        return None;
    }
    let version = parts.last()?.parse::<u8>().ok()?;
    let first = base64_decode(parts[2])?;
    let second = base64_decode(parts[3])?;
    let mut message = Vec::with_capacity(4 + first.len() + second.len());
    message.push(ID_TICKET_PROOF);
    message.push(version);
    for field in [&first, &second] {
        message.push(u8::try_from(field.len()).ok()?);
        message.extend_from_slice(field);
    }
    Some(message)
}

/// Standard padded base64, as the ticket fields use.
fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    let value = |byte: u8| -> Option<u32> {
        Some(u32::from(match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        }))
    };
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for (index, chunk) in bytes.chunks(4).enumerate() {
        let last = index + 1 == bytes.len() / 4;
        let padding = chunk.iter().rev().take_while(|byte| **byte == b'=').count();
        if padding > 2 || (padding > 0 && !last) {
            return None;
        }
        let mut word = 0u32;
        for byte in &chunk[..4 - padding] {
            word = (word << 6) | value(*byte)?;
        }
        word <<= 6 * padding as u32;
        let decoded = word.to_be_bytes();
        out.extend_from_slice(&decoded[1..4 - padding]);
    }
    Some(out)
}

/// `0x90` client information: a flag list followed by an opaque JSON document.
#[derive(Clone, PartialEq, Eq)]
pub struct ClientInfo {
    /// The flag bytes before the JSON document (legacy envelope only).
    pub flags: Vec<u8>,
    /// The opaque JSON document.
    pub json: Vec<u8>,
    /// The version-1 envelope; `None` writes the legacy one-byte form.
    pub v1: Option<ClientInfoV1>,
}

impl Drop for ClientInfo {
    fn drop(&mut self) {
        self.json.zeroize();
    }
}

impl fmt::Debug for ClientInfo {
    /// The document carries session material (the join ticket and API token),
    /// so only its shape is printed.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClientInfo")
            .field("flags", &self.flags)
            .field(
                "json",
                &format_args!("<redacted; {} bytes>", self.json.len()),
            )
            .field("v1", &self.v1)
            .finish()
    }
}

impl ClientInfo {
    /// Builds a client info message with the default one-byte flag list.
    pub fn new(json: impl Into<Vec<u8>>) -> Self {
        Self {
            flags: vec![0; CLIENT_INFO_FLAGS],
            json: json.into(),
            v1: None,
        }
    }

    /// Builds a client info message in the version-1 envelope.
    pub fn v1(json: impl Into<Vec<u8>>, envelope: ClientInfoV1) -> Self {
        Self {
            flags: Vec::new(),
            json: json.into(),
            v1: Some(envelope),
        }
    }

    /// Length of the opaque JSON document, in bytes.
    pub fn document_len(&self) -> usize {
        self.json.len()
    }

    /// Encodes the full message.
    pub fn encode(&self, limits: &JoinLimits) -> Result<Vec<u8>, Error> {
        check_limit("client info", self.json.len(), limits.max_client_info_bytes)?;
        if let Some(v1) = &self.v1 {
            return encode_client_info_v1(&self.json, v1);
        }
        if self.flags.len() != CLIENT_INFO_FLAGS {
            return Err(Error::State("client info must carry exactly one flag byte"));
        }
        let mut writer = Writer::with_capacity(1 + self.flags.len() + 5 + self.json.len());
        writer
            .u8(ID_CLIENT_INFO)
            .bytes(&self.flags)
            .var_string(&self.json);
        Ok(writer.into_inner())
    }

    /// Decodes the full message.
    pub fn decode(message: &[u8], limits: &JoinLimits) -> Result<Self, DecodeError> {
        let body = strip_id(message, ID_CLIENT_INFO)?;
        if body.first() == Some(&1) {
            return decode_client_info_v1(body, limits);
        }
        let mut reader = Reader::new(body);
        let flags = reader.bytes(CLIENT_INFO_FLAGS)?.to_vec();
        let json = reader.var_string(limits.max_client_info_bytes)?.to_vec();
        finish(&reader)?;
        Ok(Self {
            flags,
            json,
            v1: None,
        })
    }
}

/// The longest `0x90` version-1 trailer this decoder accepts.
const CLIENT_INFO_V1_MAX_TRAILER: usize = 64;

fn encode_client_info_v1(json: &[u8], v1: &ClientInfoV1) -> Result<Vec<u8>, Error> {
    let count = u16::try_from(v1.sync_flags.len()).map_err(|_| Error::LimitExceeded {
        field: "client info flags",
        limit: usize::from(u16::MAX),
    })?;
    let names: usize = v1.sync_flags.iter().map(|name| 1 + name.len()).sum();
    let mut writer = Writer::with_capacity(
        8 + v1.capabilities.len() + names + 5 + json.len() + v1.trailer.len(),
    );
    writer
        .u8(ID_CLIENT_INFO)
        .u8(1)
        .u32_le(v1.protocol_version)
        .bytes(&v1.capabilities)
        .u16_le(count);
    for name in &v1.sync_flags {
        let length = u8::try_from(name.len()).map_err(|_| Error::LimitExceeded {
            field: "client info flag name",
            limit: usize::from(u8::MAX),
        })?;
        writer.u8(length).bytes(name);
    }
    writer.var_string(json).bytes(&v1.trailer);
    Ok(writer.into_inner())
}

/// Decodes a version-1 body. The capability bytes carry no length, so each
/// width the writer can produce is tried and the first that parses wins.
fn decode_client_info_v1(body: &[u8], limits: &JoinLimits) -> Result<ClientInfo, DecodeError> {
    let mut last = DecodeError::InvalidField("client info envelope");
    for capability_width in [2, 1, 0] {
        match decode_client_info_v1_with(body, capability_width, limits) {
            Ok(info) => return Ok(info),
            Err(error) => last = error,
        }
    }
    Err(last)
}

fn decode_client_info_v1_with(
    body: &[u8],
    capability_width: usize,
    limits: &JoinLimits,
) -> Result<ClientInfo, DecodeError> {
    let mut reader = Reader::new(body);
    reader.u8()?;
    let protocol_version = reader.u32_le()?;
    let capabilities = reader.bytes(capability_width)?.to_vec();
    let count = usize::from(reader.u16_le()?);
    let mut sync_flags = Vec::with_capacity(count.min(256));
    for _ in 0..count {
        let length = usize::from(reader.u8()?);
        let name = reader.bytes(length)?;
        if name.is_empty() || !name.iter().all(u8::is_ascii_graphic) {
            return Err(DecodeError::InvalidField("client info flag name"));
        }
        sync_flags.push(name.to_vec());
    }
    let json = reader.var_string(limits.max_client_info_bytes)?.to_vec();
    if json.first() != Some(&b'{') {
        return Err(DecodeError::InvalidField("client info document"));
    }
    let trailer_length = reader.remaining();
    if trailer_length > CLIENT_INFO_V1_MAX_TRAILER {
        return Err(DecodeError::InvalidField("client info trailer"));
    }
    let trailer = reader.bytes(trailer_length)?.to_vec();
    Ok(ClientInfo {
        flags: Vec::new(),
        json,
        v1: Some(ClientInfoV1 {
            protocol_version,
            capabilities,
            sync_flags,
            trailer,
        }),
    })
}

/// `0x92` place/nonce verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaceNonce {
    /// The announced place id or derived nonce.
    pub value: i64,
}

impl PlaceNonce {
    /// Builds `build`'s `0x92` nonce from one fresh random word.
    ///
    /// The official writer (`0x1057c772e`) draws a 32-bit random value and
    /// writes `(random << 32) | (random ^ build_word)` as a zigzag varint.
    /// The per-build mixer is in [`crate::roblox::build_security`].
    #[must_use]
    pub fn fresh(build: crate::roblox::ClientBuild) -> Option<Self> {
        let mut word = [0u8; 4];
        getrandom::fill(&mut word).ok()?;
        Some(Self::from_random(build, u32::from_le_bytes(word)))
    }

    /// Builds `build`'s `0x92` nonce from a supplied random word.
    #[must_use]
    pub fn from_random(build: crate::roblox::ClientBuild, random: u32) -> Self {
        Self {
            value: build.place_nonce(random) as i64,
        }
    }

    /// Encodes the current (zigzag LEB128) form.
    pub fn encode(self) -> Vec<u8> {
        let mut writer = Writer::with_capacity(10);
        writer.u8(ID_PLACE_NONCE).var_int(self.value);
        writer.into_inner()
    }

    /// Decodes the current form, falling back to the legacy eight-byte
    /// big-endian place id when the body is not a single varint.
    pub fn decode(message: &[u8]) -> Result<Self, DecodeError> {
        let body = strip_id(message, ID_PLACE_NONCE)?;
        if let Ok(value) = decode_current_nonce(body) {
            return Ok(Self { value });
        }
        if body.len() != 8 {
            return Err(DecodeError::InvalidField("place nonce"));
        }
        let mut reader = Reader::new(body);
        Ok(Self {
            value: reader.u64_be()? as i64,
        })
    }
}

fn decode_current_nonce(body: &[u8]) -> Result<i64, DecodeError> {
    let mut reader = Reader::new(body);
    let value = reader.var_int()?;
    finish(&reader)?;
    Ok(value)
}

/// `0x8F` preferred spawn name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpawnName {
    /// The opaque spawn name; empty is legal.
    pub name: Vec<u8>,
}

impl SpawnName {
    /// Encodes the full message.
    pub fn encode(&self, limits: &JoinLimits) -> Result<Vec<u8>, Error> {
        check_limit("spawn name", self.name.len(), limits.max_spawn_name_bytes)?;
        let mut writer = Writer::with_capacity(1 + 5 + self.name.len());
        writer.u8(ID_SPAWN_NAME).var_string(&self.name);
        Ok(writer.into_inner())
    }

    /// Decodes the full message.
    pub fn decode(message: &[u8], limits: &JoinLimits) -> Result<Self, DecodeError> {
        let body = strip_id(message, ID_SPAWN_NAME)?;
        let mut reader = Reader::new(body);
        let name = reader.var_string(limits.max_spawn_name_bytes)?.to_vec();
        finish(&reader)?;
        Ok(Self { name })
    }
}

/// The current `0x8A` plaintext layout.
///
/// The ticket bytes are opaque and are redacted from [`fmt::Debug`].
#[derive(Clone, PartialEq, Eq)]
pub struct CurrentTicket {
    /// Claimed Roblox user id.
    pub player_id: i64,
    /// The caller-supplied opaque ticket.
    pub client_ticket: Vec<u8>,
    /// Little-endian protocol version word.
    pub protocol_version: u32,
    /// Opaque engine security key.
    pub security_key: Vec<u8>,
    /// Platform string.
    pub platform: Vec<u8>,
    /// Product/build string.
    pub product_name: Vec<u8>,
    /// Self-check word.
    pub ticket_hash: u64,
    /// Self-check word, nominally `ticket_hash - TICKET_HASH_OFFSET`.
    pub ticket_hash_xor: u64,
    /// Opaque ticket-derived hash.
    pub crypto_hash: Vec<u8>,
    /// Opaque session identity.
    pub session_id: Vec<u8>,
}

impl Drop for CurrentTicket {
    fn drop(&mut self) {
        self.client_ticket.zeroize();
        self.security_key.zeroize();
        self.crypto_hash.zeroize();
        self.session_id.zeroize();
    }
}

impl fmt::Debug for CurrentTicket {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CurrentTicket")
            .field("player_id", &self.player_id)
            .field("client_ticket", &"<redacted>")
            .field("protocol_version", &self.protocol_version)
            .field("security_key", &"<redacted>")
            .field("platform", &String::from_utf8_lossy(&self.platform))
            .field("product_name", &String::from_utf8_lossy(&self.product_name))
            .field("ticket_hash", &self.ticket_hash)
            .field("ticket_hash_xor", &self.ticket_hash_xor)
            .field("crypto_hash", &"<redacted>")
            .field("session_id", &"<redacted>")
            .finish()
    }
}

/// The legacy `0x8A` plaintext layout.
#[derive(Clone, PartialEq, Eq)]
pub struct LegacyTicket {
    /// Claimed Roblox user id.
    pub player_id: i64,
    /// The caller-supplied opaque ticket.
    pub client_ticket: Vec<u8>,
    /// Legacy data-model hash.
    pub data_model_hash: Vec<u8>,
    /// Big-endian protocol version word.
    pub protocol_version: u32,
    /// Opaque engine security key.
    pub security_key: Vec<u8>,
    /// Platform string.
    pub platform: Vec<u8>,
    /// Product/build string.
    pub product_name: Vec<u8>,
    /// Self-check word.
    pub ticket_hash: u64,
    /// Self-check word, nominally `ticket_hash - TICKET_HASH_OFFSET`.
    pub ticket_hash_xor: u64,
    /// Legacy Luau challenge response.
    pub luau_response: i32,
    /// Opaque ticket-derived hash.
    pub crypto_hash: Vec<u8>,
    /// Opaque session identity.
    pub session_id: Vec<u8>,
    /// Format sentinel.
    pub golden_hash: u32,
}

impl Drop for LegacyTicket {
    fn drop(&mut self) {
        self.client_ticket.zeroize();
        self.data_model_hash.zeroize();
        self.security_key.zeroize();
        self.crypto_hash.zeroize();
        self.session_id.zeroize();
    }
}

impl fmt::Debug for LegacyTicket {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LegacyTicket")
            .field("player_id", &self.player_id)
            .field("client_ticket", &"<redacted>")
            .field("protocol_version", &self.protocol_version)
            .field("security_key", &"<redacted>")
            .field("platform", &String::from_utf8_lossy(&self.platform))
            .field("product_name", &String::from_utf8_lossy(&self.product_name))
            .field("ticket_hash", &self.ticket_hash)
            .field("ticket_hash_xor", &self.ticket_hash_xor)
            .field("crypto_hash", &"<redacted>")
            .field("session_id", &"<redacted>")
            .field("golden_hash", &self.golden_hash)
            .finish()
    }
}

/// `0x8A` join request, in either public layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubmitTicket {
    /// The current layout: little-endian protocol version and a trailing magic.
    Current(CurrentTicket),
    /// The legacy layout: big-endian protocol version and extra fields.
    Legacy(LegacyTicket),
}

impl SubmitTicket {
    /// The claimed player id.
    pub const fn player_id(&self) -> i64 {
        match self {
            Self::Current(ticket) => ticket.player_id,
            Self::Legacy(ticket) => ticket.player_id,
        }
    }

    /// The opaque ticket bytes.
    pub fn client_ticket(&self) -> &[u8] {
        match self {
            Self::Current(ticket) => &ticket.client_ticket,
            Self::Legacy(ticket) => &ticket.client_ticket,
        }
    }

    /// The protocol version word.
    pub const fn protocol_version(&self) -> u32 {
        match self {
            Self::Current(ticket) => ticket.protocol_version,
            Self::Legacy(ticket) => ticket.protocol_version,
        }
    }

    /// The platform string.
    pub fn platform(&self) -> &[u8] {
        match self {
            Self::Current(ticket) => &ticket.platform,
            Self::Legacy(ticket) => &ticket.platform,
        }
    }

    /// The product string.
    pub fn product_name(&self) -> &[u8] {
        match self {
            Self::Current(ticket) => &ticket.product_name,
            Self::Legacy(ticket) => &ticket.product_name,
        }
    }

    /// The engine security key bytes.
    pub fn security_key(&self) -> &[u8] {
        match self {
            Self::Current(ticket) => &ticket.security_key,
            Self::Legacy(ticket) => &ticket.security_key,
        }
    }

    /// The ticket-derived hash bytes.
    pub fn crypto_hash(&self) -> &[u8] {
        match self {
            Self::Current(ticket) => &ticket.crypto_hash,
            Self::Legacy(ticket) => &ticket.crypto_hash,
        }
    }

    /// The session identity bytes.
    pub fn session_id(&self) -> &[u8] {
        match self {
            Self::Current(ticket) => &ticket.session_id,
            Self::Legacy(ticket) => &ticket.session_id,
        }
    }

    /// True when the second self-check word is the first minus
    /// [`TICKET_HASH_OFFSET`] in 32-bit wrapping arithmetic.
    pub const fn self_check(&self) -> bool {
        match self {
            Self::Current(ticket) => {
                (ticket.ticket_hash_xor as u32).wrapping_add(TICKET_HASH_OFFSET as u32)
                    == ticket.ticket_hash as u32
            }
            Self::Legacy(ticket) => {
                (ticket.ticket_hash_xor as u32).wrapping_add(TICKET_HASH_OFFSET as u32)
                    == ticket.ticket_hash as u32
            }
        }
    }

    /// Builds the current layout from caller-supplied fields, computing the
    /// self-check words from the ticket bytes with [`ticket_hash`].
    pub fn current(player_id: i64, client_ticket: Vec<u8>, protocol_version: u32) -> Self {
        let hash = ticket_hash(&client_ticket);
        Self::Current(CurrentTicket {
            player_id,
            client_ticket,
            protocol_version,
            security_key: SECURITY_KEY.to_vec(),
            platform: b"rustblox".to_vec(),
            product_name: b"rustblox".to_vec(),
            ticket_hash: hash,
            ticket_hash_xor: ticket_hash_xor(hash),
            crypto_hash: CRYPTO_HASH.to_vec(),
            session_id: Vec::new(),
        })
    }

    /// Encodes the full message in this value's layout.
    pub fn encode(&self, limits: &JoinLimits) -> Result<Vec<u8>, Error> {
        match self {
            Self::Current(ticket) => encode_current_ticket(ticket, limits),
            Self::Legacy(ticket) => encode_legacy_ticket(ticket, limits),
        }
    }

    /// Decodes either layout.
    ///
    /// A body whose last four bytes are `FE CA 01 C0` is decoded as the current
    /// form; anything else is decoded as the legacy form. If the selected form
    /// does not parse, the message fails closed.
    pub fn decode(message: &[u8], limits: &JoinLimits) -> Result<Self, DecodeError> {
        let body = strip_id(message, ID_SUBMIT_TICKET)?;
        if body.ends_with(&[0xFE, 0xCA, 0x01, 0xC0]) {
            decode_current_ticket(body, limits).map(Self::Current)
        } else {
            decode_legacy_ticket(body, limits).map(Self::Legacy)
        }
    }
}

fn encode_current_ticket(ticket: &CurrentTicket, limits: &JoinLimits) -> Result<Vec<u8>, Error> {
    check_limit(
        "client ticket",
        ticket.client_ticket.len(),
        limits.max_ticket_bytes,
    )?;
    check_limit(
        "security key",
        ticket.security_key.len(),
        limits.max_security_key_bytes,
    )?;
    check_limit("platform", ticket.platform.len(), limits.max_product_bytes)?;
    check_limit(
        "product name",
        ticket.product_name.len(),
        limits.max_product_bytes,
    )?;
    check_limit(
        "session id",
        ticket.session_id.len(),
        limits.max_session_id_bytes,
    )?;
    let mut writer =
        Writer::with_capacity(64 + ticket.client_ticket.len() + ticket.session_id.len());
    writer
        .u8(ID_SUBMIT_TICKET)
        .var_int(ticket.player_id)
        .var_string(&ticket.client_ticket)
        .u32_le(ticket.protocol_version)
        .var_string(&ticket.security_key)
        .var_string(&ticket.platform)
        .var_string(&ticket.product_name)
        .var_uint(ticket.ticket_hash)
        .var_uint(ticket.ticket_hash_xor)
        .var_string(&ticket.crypto_hash)
        .var_string(&ticket.session_id)
        .u32_le(0xC001_CAFE);
    Ok(writer.into_inner())
}

fn encode_legacy_ticket(ticket: &LegacyTicket, limits: &JoinLimits) -> Result<Vec<u8>, Error> {
    check_limit(
        "client ticket",
        ticket.client_ticket.len(),
        limits.max_ticket_bytes,
    )?;
    check_limit(
        "security key",
        ticket.security_key.len(),
        limits.max_security_key_bytes,
    )?;
    check_limit("platform", ticket.platform.len(), limits.max_product_bytes)?;
    check_limit(
        "product name",
        ticket.product_name.len(),
        limits.max_product_bytes,
    )?;
    check_limit(
        "session id",
        ticket.session_id.len(),
        limits.max_session_id_bytes,
    )?;
    let mut writer =
        Writer::with_capacity(64 + ticket.client_ticket.len() + ticket.session_id.len());
    writer
        .u8(ID_SUBMIT_TICKET)
        .var_int(ticket.player_id)
        .var_string(&ticket.client_ticket)
        .var_string(&ticket.data_model_hash)
        .u32_be(ticket.protocol_version)
        .var_string(&ticket.security_key)
        .var_string(&ticket.platform)
        .var_string(&ticket.product_name)
        .var_uint(ticket.ticket_hash)
        .var_uint(ticket.ticket_hash_xor)
        .var_int(i64::from(ticket.luau_response))
        .var_string(&ticket.crypto_hash)
        .var_string(&ticket.session_id)
        .u32_be(ticket.golden_hash);
    Ok(writer.into_inner())
}

fn decode_current_ticket(body: &[u8], limits: &JoinLimits) -> Result<CurrentTicket, DecodeError> {
    let mut reader = Reader::new(body);
    let player_id = reader.var_int()?;
    let client_ticket = reader.var_string(limits.max_ticket_bytes)?.to_vec();
    let protocol_version = reader.u32_le()?;
    let security_key = reader.var_string(limits.max_security_key_bytes)?.to_vec();
    let platform = reader.var_string(limits.max_product_bytes)?.to_vec();
    let product_name = reader.var_string(limits.max_product_bytes)?.to_vec();
    let ticket_hash = reader.var_uint()?;
    let ticket_hash_xor = reader.var_uint()?;
    let crypto_hash = reader.var_string(limits.max_security_key_bytes)?.to_vec();
    let session_id = reader.var_string(limits.max_session_id_bytes)?.to_vec();
    let magic = reader.u32_le()?;
    finish(&reader)?;
    if magic != 0xC001_CAFE {
        return Err(DecodeError::InvalidField("ticket magic"));
    }
    Ok(CurrentTicket {
        player_id,
        client_ticket,
        protocol_version,
        security_key,
        platform,
        product_name,
        ticket_hash,
        ticket_hash_xor,
        crypto_hash,
        session_id,
    })
}

fn decode_legacy_ticket(body: &[u8], limits: &JoinLimits) -> Result<LegacyTicket, DecodeError> {
    let mut reader = Reader::new(body);
    let player_id = reader.var_int()?;
    let client_ticket = reader.var_string(limits.max_ticket_bytes)?.to_vec();
    let data_model_hash = reader.var_string(limits.max_security_key_bytes)?.to_vec();
    let protocol_version = reader.u32_be()?;
    let security_key = reader.var_string(limits.max_security_key_bytes)?.to_vec();
    let platform = reader.var_string(limits.max_product_bytes)?.to_vec();
    let product_name = reader.var_string(limits.max_product_bytes)?.to_vec();
    let ticket_hash = reader.var_uint()?;
    let ticket_hash_xor = reader.var_uint()?;
    let luau_response =
        i32::try_from(reader.var_int()?).map_err(|_| DecodeError::InvalidField("luau response"))?;
    let crypto_hash = reader.var_string(limits.max_security_key_bytes)?.to_vec();
    let session_id = reader.var_string(limits.max_session_id_bytes)?.to_vec();
    let golden_hash = reader.u32_be()?;
    finish(&reader)?;
    Ok(LegacyTicket {
        player_id,
        client_ticket,
        data_model_hash,
        protocol_version,
        security_key,
        platform,
        product_name,
        ticket_hash,
        ticket_hash_xor,
        luau_response,
        crypto_hash,
        session_id,
        golden_hash,
    })
}

/// `0x93` feature/network-settings reply.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FeatureReply {
    /// Flag byte; only bits 0 (`ProtocolSchemaSync`) and 1
    /// (`APIDictionaryCompression`) are defined.
    pub flags: u8,
    /// Name/value text pairs.
    pub entries: Vec<FeatureEntry>,
}

/// One `0x93` name/value text pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatureEntry {
    /// UTF-8 feature name.
    pub name: Vec<u8>,
    /// UTF-8 value text.
    pub value: Vec<u8>,
}

impl FeatureReply {
    /// Encodes the full message.
    pub fn encode(&self, limits: &JoinLimits) -> Result<Vec<u8>, Error> {
        if self.flags & !0x03 != 0 {
            return Err(Error::State("feature reply reserved flags set"));
        }
        check_limit(
            "feature entries",
            self.entries.len(),
            limits.max_feature_entries,
        )?;
        let count = u16::try_from(self.entries.len()).map_err(|_| Error::LimitExceeded {
            field: "feature entries",
            limit: usize::from(u16::MAX),
        })?;
        let mut body_length: usize = 3;
        for entry in &self.entries {
            check_limit(
                "feature name",
                entry.name.len(),
                limits.max_feature_text_bytes,
            )?;
            check_limit(
                "feature value",
                entry.value.len(),
                limits.max_feature_text_bytes,
            )?;
            body_length = body_length
                .checked_add(4 + entry.name.len() + entry.value.len())
                .ok_or(Error::LimitExceeded {
                    field: "feature reply",
                    limit: usize::MAX,
                })?;
        }
        let mut writer = Writer::with_capacity(1 + body_length);
        writer.u8(ID_FEATURE_REPLY).u8(self.flags).u16_le(count);
        for entry in &self.entries {
            writer.u16_le(entry.name.len() as u16).bytes(&entry.name);
            writer.u16_le(entry.value.len() as u16).bytes(&entry.value);
        }
        Ok(writer.into_inner())
    }

    /// Decodes the full message.
    pub fn decode(message: &[u8], limits: &JoinLimits) -> Result<Self, DecodeError> {
        let body = strip_id(message, ID_FEATURE_REPLY)?;
        let mut reader = Reader::new(body);
        let flags = reader.u8()?;
        if flags & !0x03 != 0 {
            return Err(DecodeError::InvalidField("feature reply reserved flags"));
        }
        let count = usize::from(reader.u16_le()?);
        if count > limits.max_feature_entries {
            return Err(DecodeError::LimitExceeded {
                field: "feature entries",
                limit: limits.max_feature_entries,
            });
        }
        let mut entries = Vec::with_capacity(count.min(64));
        for _ in 0..count {
            let name_length = usize::from(reader.u16_le()?);
            if name_length > limits.max_feature_text_bytes {
                return Err(DecodeError::LimitExceeded {
                    field: "feature name",
                    limit: limits.max_feature_text_bytes,
                });
            }
            let name = reader.bytes(name_length)?.to_vec();
            let value_length = usize::from(reader.u16_le()?);
            if value_length > limits.max_feature_text_bytes {
                return Err(DecodeError::LimitExceeded {
                    field: "feature value",
                    limit: limits.max_feature_text_bytes,
                });
            }
            let value = reader.bytes(value_length)?.to_vec();
            entries.push(FeatureEntry { name, value });
        }
        finish(&reader)?;
        Ok(Self { flags, entries })
    }
}

/// A `0x9B` server challenge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Challenge {
    /// Unlabelled first word.
    pub int1: u32,
    /// The challenge value the answer must echo.
    pub challenge: u32,
    /// The challenge script or payload.
    pub script: Vec<u8>,
    /// An optional 32-byte signature. The transport spec's shorter form has
    /// no signature, so it is optional on decode.
    pub signature: Option<[u8; 32]>,
}

impl Challenge {
    /// Encodes the full message.
    ///
    /// Little-endian, as the edge writes it: a live `0x9B` began
    /// `9b 1f7eb040 c4372cd0 ea070000` — first word `0x40B07E1F`, id
    /// `0xD02C37C4`, 2026-byte program (`rtcio-app.md` §8.14).
    pub fn encode(&self, limits: &JoinLimits) -> Result<Vec<u8>, Error> {
        check_limit(
            "challenge script",
            self.script.len(),
            limits.max_challenge_bytes,
        )?;
        let script_length = u32::try_from(self.script.len()).map_err(|_| Error::LimitExceeded {
            field: "challenge script",
            limit: limits.max_challenge_bytes,
        })?;
        let mut writer =
            Writer::with_capacity(1 + 12 + self.script.len() + self.signature.map_or(0, |_| 32));
        writer
            .u8(ID_CHALLENGE)
            .u32_le(self.int1)
            .u32_le(self.challenge)
            .u32_le(script_length)
            .bytes(&self.script);
        if let Some(signature) = &self.signature {
            writer.bytes(signature);
        }
        Ok(writer.into_inner())
    }

    /// Decodes the full message.
    pub fn decode(message: &[u8], limits: &JoinLimits) -> Result<Self, DecodeError> {
        let body = strip_id(message, ID_CHALLENGE)?;
        let mut reader = Reader::new(body);
        let int1 = reader.u32_le()?;
        let challenge = reader.u32_le()?;
        let length = reader.u32_le()? as usize;
        if length > limits.max_challenge_bytes {
            return Err(DecodeError::LimitExceeded {
                field: "challenge script",
                limit: limits.max_challenge_bytes,
            });
        }
        let script = reader.bytes(length)?.to_vec();
        let signature = if reader.remaining() == 32 {
            let mut signature = [0u8; 32];
            signature.copy_from_slice(reader.bytes(32)?);
            Some(signature)
        } else if reader.is_empty() {
            None
        } else {
            return Err(DecodeError::TrailingBytes {
                remaining: reader.remaining(),
            });
        };
        Ok(Self {
            int1,
            challenge,
            script,
            signature,
        })
    }
}

/// A `0x9B` client challenge answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChallengeAnswer {
    /// Echoed challenge value.
    pub challenge: u32,
    /// The configured answer.
    pub answer: u32,
}

impl ChallengeAnswer {
    /// Encodes the full nine-byte message.
    pub fn encode(self) -> Vec<u8> {
        let mut writer = Writer::with_capacity(9);
        writer
            .u8(ID_CHALLENGE)
            .u32_le(self.challenge)
            .u32_le(self.answer);
        writer.into_inner()
    }

    /// Decodes the full message.
    pub fn decode(message: &[u8]) -> Result<Self, DecodeError> {
        let body = strip_id(message, ID_CHALLENGE)?;
        if body.len() != 8 {
            return Err(DecodeError::InvalidField("challenge answer length"));
        }
        let mut reader = Reader::new(body);
        let challenge = reader.u32_le()?;
        let answer = reader.u32_le()?;
        Ok(Self { challenge, answer })
    }
}

/// One `0x81` service root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceEntry {
    /// The service's referent.
    pub referent: Referent,
    /// Class id in the server's schema.
    pub class_id: u16,
    /// Whether the server streams property changes below the root.
    pub watch_changes: bool,
    /// Whether the server streams child changes below the root.
    pub watch_children: bool,
}

/// `0x81` globals: policy flags, the peer id and the service roots.
///
/// The six-flag Player layout of the MED legacy table is written and read
/// here. The two script keys are always present (never the Studio omission) so
/// a decoder needs no out-of-band product flag; that choice is isolated on this
/// type and recorded in the implementation notes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Globals {
    /// Streaming enabled.
    pub stream_job: bool,
    /// Filtering enabled; modern peers always set it.
    pub filtering_enabled: bool,
    /// First unlabelled policy flag.
    pub flag1: bool,
    /// Second unlabelled policy flag.
    pub flag2: bool,
    /// Third unlabelled policy flag.
    pub flag3: bool,
    /// Character auto-spawn policy.
    pub character_auto_spawn: bool,
    /// The server's peer id, used as the referent namespace.
    pub peer_id: u32,
    /// LocalScript signing key.
    pub script_key: u32,
    /// CoreScript signing key.
    pub core_script_key: u32,
    /// The service roots introduced before the snapshot.
    pub services: Vec<ServiceEntry>,
}

impl Default for Globals {
    fn default() -> Self {
        Self {
            stream_job: false,
            filtering_enabled: true,
            flag1: true,
            flag2: true,
            flag3: true,
            character_auto_spawn: true,
            peer_id: 1,
            script_key: 0,
            core_script_key: 0,
            services: Vec::new(),
        }
    }
}

impl Globals {
    /// Encodes the full message.
    pub fn encode(&self, limits: &JoinLimits) -> Result<Vec<u8>, Error> {
        check_limit("services", self.services.len(), limits.max_services)?;
        let mut writer = Writer::with_capacity(32 + self.services.len() * 12);
        writer
            .u8(ID_GLOBALS)
            .u8(u8::from(self.stream_job))
            .u8(u8::from(self.filtering_enabled))
            .u8(u8::from(self.flag1))
            .u8(u8::from(self.flag2))
            .u8(u8::from(self.flag3))
            .u8(u8::from(self.character_auto_spawn))
            .var_uint(u64::from(self.peer_id))
            .u32_be(self.script_key)
            .u32_be(self.core_script_key)
            .var_uint(self.services.len() as u64);
        for service in &self.services {
            service.referent.encode(&mut writer);
            writer
                .u16_be(service.class_id)
                .u8(u8::from(service.watch_changes))
                .u8(u8::from(service.watch_children));
        }
        Ok(writer.into_inner())
    }

    /// Decodes the full message.
    pub fn decode(message: &[u8], limits: &JoinLimits) -> Result<Self, DecodeError> {
        let body = strip_id(message, ID_GLOBALS)?;
        let mut reader = Reader::new(body);
        let stream_job = decode_bool(reader.u8()?, "globals stream_job")?;
        let filtering_enabled = decode_bool(reader.u8()?, "globals filtering_enabled")?;
        let flag1 = decode_bool(reader.u8()?, "globals flag1")?;
        let flag2 = decode_bool(reader.u8()?, "globals flag2")?;
        let flag3 = decode_bool(reader.u8()?, "globals flag3")?;
        let character_auto_spawn = decode_bool(reader.u8()?, "globals character_auto_spawn")?;
        let peer_id = u32::try_from(reader.var_uint()?)
            .map_err(|_| DecodeError::InvalidField("globals peer id"))?;
        let script_key = reader.u32_be()?;
        let core_script_key = reader.u32_be()?;
        let count = usize::try_from(reader.var_uint()?)
            .map_err(|_| DecodeError::InvalidField("globals service count"))?;
        if count > limits.max_services {
            return Err(DecodeError::LimitExceeded {
                field: "services",
                limit: limits.max_services,
            });
        }
        let mut services = Vec::with_capacity(count.min(64));
        for _ in 0..count {
            let referent = Referent::decode(&mut reader)?;
            let class_id = reader.u16_be()?;
            let watch_changes = decode_bool(reader.u8()?, "globals watch_changes")?;
            let watch_children = decode_bool(reader.u8()?, "globals watch_children")?;
            services.push(ServiceEntry {
                referent,
                class_id,
                watch_changes,
                watch_children,
            });
        }
        finish(&reader)?;
        Ok(Self {
            stream_job,
            filtering_enabled,
            flag1,
            flag2,
            flag3,
            character_auto_spawn,
            peer_id,
            script_key,
            core_script_key,
            services,
        })
    }
}

fn marker_bytes(marker: u32) -> [u8; 4] {
    if MARKER_LITTLE_ENDIAN {
        marker.to_le_bytes()
    } else {
        marker.to_be_bytes()
    }
}

fn read_marker(reader: &mut Reader<'_>) -> Result<u32, DecodeError> {
    Ok(if MARKER_LITTLE_ENDIAN {
        reader.u32_le()?
    } else {
        reader.u32_be()?
    })
}

/// Encodes a `0x84` marker.
pub fn encode_marker(marker: u32) -> Vec<u8> {
    let mut writer = Writer::with_capacity(5);
    writer.u8(ID_MARKER).bytes(&marker_bytes(marker));
    writer.into_inner()
}

/// Decodes a `0x84` marker.
pub fn decode_marker(message: &[u8]) -> Result<u32, DecodeError> {
    let body = strip_id(message, ID_MARKER)?;
    let mut reader = Reader::new(body);
    let marker = read_marker(&mut reader)?;
    finish(&reader)?;
    Ok(marker)
}

/// Encodes a `0x04` marker acknowledgement.
pub fn encode_marker_ack(marker: u32) -> Vec<u8> {
    let mut writer = Writer::with_capacity(5);
    writer.u8(ID_MARKER_ACK).bytes(&marker_bytes(marker));
    writer.into_inner()
}

/// Decodes a `0x04` marker acknowledgement.
pub fn decode_marker_ack(message: &[u8]) -> Result<u32, DecodeError> {
    let body = strip_id(message, ID_MARKER_ACK)?;
    let mut reader = Reader::new(body);
    let marker = read_marker(&mut reader)?;
    finish(&reader)?;
    Ok(marker)
}

/// Encodes a `0x98` kick message.
pub fn encode_kick_message(text: &[u8], limits: &JoinLimits) -> Result<Vec<u8>, Error> {
    check_limit("kick message", text.len(), limits.max_kick_bytes)?;
    let length = u32::try_from(text.len()).map_err(|_| Error::LimitExceeded {
        field: "kick message",
        limit: limits.max_kick_bytes,
    })?;
    let mut writer = Writer::with_capacity(5 + text.len());
    writer.u8(ID_KICK).u32_be(length).bytes(text);
    Ok(writer.into_inner())
}

/// Decodes a `0x98` kick message.
pub fn decode_kick_message(message: &[u8], limits: &JoinLimits) -> Result<String, DecodeError> {
    let body = strip_id(message, ID_KICK)?;
    let mut reader = Reader::new(body);
    let length = reader.u32_be()? as usize;
    if length > limits.max_kick_bytes {
        return Err(DecodeError::LimitExceeded {
            field: "kick message",
            limit: limits.max_kick_bytes,
        });
    }
    let text = reader.bytes(length)?;
    finish(&reader)?;
    std::str::from_utf8(text)
        .map(str::to_owned)
        .map_err(|_| DecodeError::InvalidUtf8)
}

/// A decompressed `0x97` schema frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaInfo {
    /// The wire form the decoder detected.
    pub format: SchemaFormat,
    /// The decompressed schema and snapshot bytes.
    pub bytes: Vec<u8>,
}

/// Encodes the current `0x97` form around `schema`.
///
/// The two-byte selector is [`SCHEMA_MAGIC`] and the payload is a Zstd frame,
/// as the current profile requires. An empty schema is rejected because the
/// decoder cannot distinguish it from a malformed frame.
pub fn encode_schema_frame(schema: &[u8], limits: &JoinLimits) -> Result<Vec<u8>, Error> {
    if schema.is_empty() {
        return Err(Error::State("cannot encode an empty schema frame"));
    }
    check_limit("schema", schema.len(), limits.max_schema_bytes)?;
    let length = u32::try_from(schema.len()).map_err(|_| Error::LimitExceeded {
        field: "schema",
        limit: limits.max_schema_bytes,
    })?;
    let compressed =
        ruzstd::encoding::compress_to_vec(schema, ruzstd::encoding::CompressionLevel::Fastest);
    let mut writer = Writer::with_capacity(9 + compressed.len());
    writer
        .u8(ID_SCHEMA)
        .bytes(&SCHEMA_MAGIC)
        .u8(0)
        .u8(0)
        .u32_le(length)
        .bytes(&compressed);
    Ok(writer.into_inner())
}

/// Decodes a `0x97` schema frame in either public form.
pub fn decode_schema_frame(message: &[u8], limits: &JoinLimits) -> Result<SchemaInfo, DecodeError> {
    if message.len() > limits.max_schema_bytes.saturating_mul(4) {
        return Err(DecodeError::LimitExceeded {
            field: "schema frame",
            limit: limits.max_schema_bytes.saturating_mul(4),
        });
    }
    let raknet_limits = rbx_raknet::Limits {
        max_uncompressed_bytes: limits.max_schema_bytes,
        ..rbx_raknet::Limits::DEFAULT
    };
    let frame = rbx_raknet::roblox::decode_schema_frame(message, &raknet_limits)?;
    if frame.decompressed_length > limits.max_schema_bytes {
        return Err(DecodeError::LimitExceeded {
            field: "schema",
            limit: limits.max_schema_bytes,
        });
    }
    let bytes = match frame.data {
        BatchData::Plain(std::borrow::Cow::Borrowed(bytes)) => bytes.to_vec(),
        BatchData::Plain(std::borrow::Cow::Owned(bytes)) => bytes,
        BatchData::Compressed(_) => {
            return Err(DecodeError::Unsupported("Zstd schema codec is disabled"));
        }
    };
    Ok(SchemaInfo {
        format: frame.format,
        bytes,
    })
}

/// The client's join messages, in the order the spec requires.
#[derive(Debug, Clone, Copy)]
pub struct JoinRequest<'a> {
    /// Optional `0xA7` early data.
    pub early_data: Option<&'a EarlyData>,
    /// The `0x90` client information.
    pub client_info: &'a ClientInfo,
    /// The optional `0x92` place/nonce.
    pub place_nonce: Option<PlaceNonce>,
    /// The `0x8A` join request.
    pub ticket: &'a SubmitTicket,
    /// The `0x8F` spawn name; `None` omits the message, as the Android
    /// client does.
    pub spawn_name: Option<&'a [u8]>,
    /// Send the spawn name before the `0x8A` ticket.
    pub spawn_before_ticket: bool,
}

impl JoinRequest<'_> {
    /// Returns the complete messages, in send order: `0xA7`, `0x90`, `0x92`,
    /// `0x8A`, `0x8F` (optional messages omitted).
    pub fn messages(&self, limits: &JoinLimits) -> Result<Vec<Vec<u8>>, Error> {
        let mut messages = Vec::with_capacity(5);
        if let Some(early) = self.early_data {
            messages.push(early.encode(limits)?);
        }
        messages.push(self.client_info.encode(limits)?);
        if let Some(place_nonce) = self.place_nonce {
            messages.push(place_nonce.encode());
        }
        let spawn = self
            .spawn_name
            .map(|name| SpawnName {
                name: name.to_vec(),
            })
            .map(|spawn| spawn.encode(limits))
            .transpose()?;
        if self.spawn_before_ticket {
            messages.extend(spawn);
            messages.push(self.ticket.encode(limits)?);
        } else {
            messages.push(self.ticket.encode(limits)?);
            messages.extend(spawn);
        }
        Ok(messages)
    }
}

/// The server's post-join reply.
#[derive(Debug, Clone, Copy)]
pub struct JoinReply<'a> {
    /// The `0x93` feature reply.
    pub feature_reply: &'a FeatureReply,
    /// The optional `0x9B` challenge.
    pub challenge: Option<&'a Challenge>,
    /// The `0x81` globals and peer assignment.
    pub globals: &'a Globals,
    /// The decompressed `0x97` schema.
    pub schema: &'a [u8],
    /// The `0x84` marker.
    pub marker: u32,
}

impl JoinReply<'_> {
    /// The `0x93` message.
    pub fn feature_message(&self, limits: &JoinLimits) -> Result<Vec<u8>, Error> {
        self.feature_reply.encode(limits)
    }

    /// The `0x9B` message, when a challenge is configured.
    pub fn challenge_message(&self, limits: &JoinLimits) -> Result<Option<Vec<u8>>, Error> {
        self.challenge
            .map(|challenge| challenge.encode(limits))
            .transpose()
    }

    /// The messages sent after the challenge is answered (or immediately when
    /// there is none): `0x81`, `0x97`, `0x84`.
    pub fn post_challenge_messages(&self, limits: &JoinLimits) -> Result<Vec<Vec<u8>>, Error> {
        Ok(vec![
            self.globals.encode(limits)?,
            encode_schema_frame(self.schema, limits)?,
            encode_marker(self.marker),
        ])
    }

    /// Every reply message in order: `0x93`, optional `0x9B`, `0x81`, `0x97`,
    /// `0x84`.
    pub fn messages(&self, limits: &JoinLimits) -> Result<Vec<Vec<u8>>, Error> {
        let mut messages = vec![self.feature_message(limits)?];
        if let Some(challenge) = self.challenge_message(limits)? {
            messages.push(challenge);
        }
        messages.extend(self.post_challenge_messages(limits)?);
        Ok(messages)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: JoinLimits = JoinLimits::DEFAULT;

    fn hex(text: &str) -> Vec<u8> {
        text.split_whitespace()
            .map(|byte| u8::from_str_radix(byte, 16).unwrap())
            .collect()
    }

    #[test]
    fn client_join_vector() {
        let ticket = SubmitTicket::Current(CurrentTicket {
            player_id: 12_345,
            client_ticket: b"TICKET".to_vec(),
            protocol_version: 36,
            security_key: b"K".to_vec(),
            platform: b"Win32".to_vec(),
            product_name: b"roblox".to_vec(),
            ticket_hash: 0x1234,
            ticket_hash_xor: 0x1234u64.wrapping_sub(TICKET_HASH_OFFSET),
            crypto_hash: b"C".to_vec(),
            session_id: b"S".to_vec(),
        });
        assert_eq!(ticket.player_id(), 12_345);
        assert!(ticket.self_check());
        let info = ClientInfo {
            flags: vec![0],
            json: b"{}".to_vec(),
            v1: None,
        };
        let request = JoinRequest {
            early_data: None,
            client_info: &info,
            place_nonce: Some(PlaceNonce { value: 42 }),
            ticket: &ticket,
            spawn_name: Some(b"Spawn"),
            spawn_before_ticket: false,
        };
        let messages = request.messages(&LIMITS).unwrap();
        assert_eq!(messages.len(), 4);
        assert_eq!(messages[0], hex("90 00 02 7B 7D"));
        assert_eq!(messages[1], hex("92 54"));
        assert_eq!(
            messages[2],
            hex("8A F2 C0 01 06 54 49 43 4B 45 54 24 00 00 00 01 4B \
                 05 57 69 6E 33 32 06 72 6F 62 6C 6F 78 \
                 B4 24 A7 C4 C8 A2 FF FF FF FF FF 01 01 43 01 53 FE CA 01 C0")
        );
        assert_eq!(messages[3], hex("8F 05 53 70 61 77 6E"));
    }

    #[test]
    fn client_info_v1_vector_and_round_trip() {
        let info = ClientInfo::v1(
            b"{}".to_vec(),
            ClientInfoV1 {
                protocol_version: 36,
                capabilities: vec![0x03, 0x0E],
                sync_flags: vec![b"AB".to_vec(), b"C".to_vec()],
                trailer: vec![0x10, 0x31, 0xC0, 0x6F],
            },
        );
        let encoded = info.encode(&LIMITS).unwrap();
        assert_eq!(
            encoded,
            hex("90 01 24 00 00 00 03 0E 02 00 02 41 42 01 43 02 7B 7D 10 31 C0 6F")
        );
        assert_eq!(ClientInfo::decode(&encoded, &LIMITS).unwrap(), info);
    }

    #[test]
    fn ticket_proof_decodes_the_third_and_fourth_fields() {
        // "AQID" = 01 02 03, "BAU=" = 04 05.
        let proof = encode_ticket_proof(b"2026-12-13T00:00:00Z;AAAA;AQID;BAU=;18").unwrap();
        assert_eq!(proof, hex("A8 12 03 01 02 03 02 04 05"));
        assert_eq!(encode_ticket_proof(b"1700000000;RkFLRQ==;VkVDVE9S"), None);
        assert_eq!(encode_ticket_proof(b"t;a;A!==;BAU=;18"), None);
    }

    #[test]
    fn early_data_vector_and_round_trip() {
        let early = EarlyData {
            hashes: vec![[0xAB; 16]],
        };
        let encoded = early.encode(&LIMITS).unwrap();
        assert_eq!(&encoded[..4], &hex("A7 01 00 AB"));
        assert_eq!(encoded.len(), 19);
        assert_eq!(EarlyData::decode(&encoded, &LIMITS).unwrap(), early);
    }

    #[test]
    fn feature_reply_vector_and_round_trip() {
        let reply = FeatureReply {
            flags: 0,
            entries: vec![
                FeatureEntry {
                    name: b"a".to_vec(),
                    value: b"true".to_vec(),
                },
                FeatureEntry {
                    name: b"b".to_vec(),
                    value: b"false".to_vec(),
                },
            ],
        };
        let encoded = reply.encode(&LIMITS).unwrap();
        assert_eq!(
            encoded,
            hex("93 00 02 00 01 00 61 04 00 74 72 75 65 01 00 62 05 00 66 61 6C 73 65")
        );
        assert_eq!(FeatureReply::decode(&encoded, &LIMITS).unwrap(), reply);
    }

    #[test]
    fn the_captured_challenge_header_decodes() {
        // The official Android client's `0x9B` on 2026-12-13: `9b`, first
        // word `0x40B07E1F`, id `0xD02C37C4`, a 2026-byte program. Its answer
        // was `9b c4372cd0 982a816e`.
        let mut message = hex("9B 1F 7E B0 40 C4 37 2C D0 EA 07 00 00");
        message.extend(std::iter::repeat_n(0x5a, 2026));
        let challenge = Challenge::decode(&message, &LIMITS).unwrap();
        assert_eq!(challenge.int1, 0x40B0_7E1F);
        assert_eq!(challenge.challenge, 0xD02C_37C4);
        assert_eq!(challenge.script.len(), 2026);
        assert_eq!(challenge.signature, None);
        assert_eq!(challenge.encode(&LIMITS).unwrap(), message);
        let answer = ChallengeAnswer::decode(&hex("9B C4 37 2C D0 98 2A 81 6E")).unwrap();
        assert_eq!(answer.challenge, 0xD02C_37C4);
        assert_eq!(answer.answer, 0x6E81_2A98);
    }

    #[test]
    fn challenge_vectors() {
        let challenge = Challenge {
            int1: 1,
            challenge: 0x1122_3344,
            script: b"hi".to_vec(),
            signature: Some([0xAA; 32]),
        };
        let encoded = challenge.encode(&LIMITS).unwrap();
        let prefix = hex("9B 01 00 00 00 44 33 22 11 02 00 00 00 68 69");
        assert_eq!(&encoded[..prefix.len()], &prefix[..]);
        assert_eq!(&encoded[prefix.len()..], &[0xAA; 32]);
        assert_eq!(Challenge::decode(&encoded, &LIMITS).unwrap(), challenge);
        let short = Challenge {
            signature: None,
            ..challenge.clone()
        };
        let encoded = short.encode(&LIMITS).unwrap();
        assert_eq!(Challenge::decode(&encoded, &LIMITS).unwrap(), short);
        let answer = ChallengeAnswer {
            challenge: 0x1122_3344,
            answer: 7,
        };
        assert_eq!(answer.encode(), hex("9B 44 33 22 11 07 00 00 00"));
        assert_eq!(ChallengeAnswer::decode(&answer.encode()).unwrap(), answer);
    }

    #[test]
    fn globals_vector_and_round_trip() {
        let globals = Globals {
            stream_job: false,
            filtering_enabled: true,
            flag1: true,
            flag2: true,
            flag3: true,
            character_auto_spawn: true,
            peer_id: 1,
            script_key: 0x1122_3344,
            core_script_key: 0x5566_7788,
            services: vec![ServiceEntry {
                referent: Referent {
                    peer: 1,
                    instance: 7,
                },
                class_id: 0x21,
                watch_changes: true,
                watch_children: true,
            }],
        };
        let encoded = globals.encode(&LIMITS).unwrap();
        assert_eq!(
            encoded,
            hex("81 00 01 01 01 01 01 01 11 22 33 44 55 66 77 88 \
                 01 01 07 00 00 00 00 21 01 01")
        );
        assert_eq!(Globals::decode(&encoded, &LIMITS).unwrap(), globals);
    }

    #[test]
    fn marker_vectors() {
        assert_eq!(encode_marker(1), hex("84 01 00 00 00"));
        assert_eq!(decode_marker(&hex("84 01 00 00 00")).unwrap(), 1);
        assert_eq!(encode_marker_ack(1), hex("04 01 00 00 00"));
        assert_eq!(decode_marker_ack(&hex("04 01 00 00 00")).unwrap(), 1);
    }

    #[test]
    fn kick_vector() {
        let encoded = encode_kick_message(b"denied", &LIMITS).unwrap();
        assert_eq!(encoded, hex("98 00 00 00 06 64 65 6E 69 65 64"));
        assert_eq!(decode_kick_message(&encoded, &LIMITS).unwrap(), "denied");
    }

    #[test]
    fn schema_frame_round_trip() {
        let schema = b"schema and snapshot bytes";
        let encoded = encode_schema_frame(schema, &LIMITS).unwrap();
        assert_eq!(&encoded[..9], &hex("97 A3 CF 00 00 19 00 00 00"));
        let decoded = decode_schema_frame(&encoded, &LIMITS).unwrap();
        assert_eq!(decoded.bytes, schema);
    }

    #[test]
    fn legacy_ticket_round_trip() {
        let ticket = SubmitTicket::Legacy(LegacyTicket {
            player_id: -7,
            client_ticket: b"T".to_vec(),
            data_model_hash: b"dm".to_vec(),
            protocol_version: 36,
            security_key: b"k".to_vec(),
            platform: b"p".to_vec(),
            product_name: b"n".to_vec(),
            ticket_hash: 5,
            ticket_hash_xor: 5u64.wrapping_sub(TICKET_HASH_OFFSET),
            luau_response: -1,
            crypto_hash: Vec::new(),
            session_id: b"s".to_vec(),
            golden_hash: 0xC001_CAFE,
        });
        let encoded = ticket.encode(&LIMITS).unwrap();
        assert_eq!(SubmitTicket::decode(&encoded, &LIMITS).unwrap(), ticket);
    }

    #[test]
    fn join_request_orders_early_data_first() {
        let early = EarlyData { hashes: Vec::new() };
        let info = ClientInfo::new(b"{}");
        let ticket = SubmitTicket::current(1, b"T".to_vec(), 36);
        let request = JoinRequest {
            early_data: Some(&early),
            client_info: &info,
            place_nonce: None,
            ticket: &ticket,
            spawn_name: Some(b""),
            spawn_before_ticket: false,
        };
        let messages = request.messages(&LIMITS).unwrap();
        assert_eq!(messages.len(), 4);
        assert_eq!(messages[0][0], ID_EARLY_DATA);
        assert_eq!(messages[1][0], ID_CLIENT_INFO);
        assert_eq!(messages[2][0], ID_SUBMIT_TICKET);
        assert_eq!(messages[3][0], ID_SPAWN_NAME);
    }

    #[test]
    fn server_join_reply_order_and_vectors() {
        let feature = FeatureReply::default();
        let globals = Globals::default();
        let reply = JoinReply {
            feature_reply: &feature,
            challenge: None,
            globals: &globals,
            schema: b"hello",
            marker: 1,
        };
        let messages = reply.messages(&LIMITS).unwrap();
        assert_eq!(messages.len(), 4);
        assert_eq!(messages[0], hex("93 00 00 00"));
        assert_eq!(
            messages[1],
            hex("81 00 01 01 01 01 01 01 00 00 00 00 00 00 00 00 00")
        );
        assert_eq!(&messages[2][..9], &hex("97 A3 CF 00 00 05 00 00 00"));
        assert_eq!(messages[3], hex("84 01 00 00 00"));

        let challenge = Challenge {
            int1: 1,
            challenge: 7,
            script: b"x".to_vec(),
            signature: None,
        };
        let reply = JoinReply {
            challenge: Some(&challenge),
            ..reply
        };
        let messages = reply.messages(&LIMITS).unwrap();
        assert_eq!(messages.len(), 5);
        assert_eq!(messages[0][0], ID_FEATURE_REPLY);
        assert_eq!(messages[1], challenge.encode(&LIMITS).unwrap());
        assert_eq!(messages[2][0], ID_GLOBALS);
        assert_eq!(messages[3][0], ID_SCHEMA);
        assert_eq!(messages[4][0], ID_MARKER);
    }

    #[test]
    fn malformed_messages_are_typed() {
        let messages: &[&[u8]] = &[
            &[],
            &[ID_EARLY_DATA],
            &[ID_CLIENT_INFO],
            &[ID_PLACE_NONCE],
            &[ID_SUBMIT_TICKET],
            &[ID_SPAWN_NAME],
            &[ID_FEATURE_REPLY],
            &[ID_CHALLENGE],
            &[ID_GLOBALS],
            &[ID_MARKER],
            &[ID_MARKER_ACK],
            &[ID_KICK],
            &[ID_SCHEMA],
            &[ID_CLIENT_INFO, 0x00],
            &[ID_FEATURE_REPLY, 0x00, 0xFF, 0xFF],
            &[ID_GLOBALS, 0x00],
            &[ID_MARKER, 0x01, 0x00],
            &[ID_KICK, 0xFF, 0xFF, 0xFF, 0xFF],
        ];
        for message in messages {
            assert!(EarlyData::decode(message, &LIMITS).is_err());
            assert!(ClientInfo::decode(message, &LIMITS).is_err());
            assert!(PlaceNonce::decode(message).is_err());
            assert!(SubmitTicket::decode(message, &LIMITS).is_err());
            assert!(SpawnName::decode(message, &LIMITS).is_err());
            assert!(FeatureReply::decode(message, &LIMITS).is_err());
            assert!(Challenge::decode(message, &LIMITS).is_err());
            assert!(ChallengeAnswer::decode(message).is_err());
            assert!(Globals::decode(message, &LIMITS).is_err());
            assert!(decode_marker(message).is_err());
            assert!(decode_marker_ack(message).is_err());
            assert!(decode_kick_message(message, &LIMITS).is_err());
            assert!(decode_schema_frame(message, &LIMITS).is_err());
        }
    }
}
