//! Roblox's application envelopes: the `0x1B` timestamp wrapper, the `0x83`
//! chain, the compressed batch (`0x16`), the schema frame (`0x97`), the legacy
//! compressed region and the LZ4 wrapper (`0xA9`).
//!
//! The transport validates and decompresses these envelopes but never
//! interprets the application's self-delimiting sub-message bodies. A chain
//! item is dispatched as an opaque `(id, body)` pair; an unknown id ends the
//! chain, as the wire format forbids skipping an unknown body.

use std::borrow::Cow;
#[cfg(feature = "zstd")]
use std::io::Read;

use crate::Limits;
use crate::error::{Error, Result};
use crate::wire::{Reader, Writer};

/// The timestamp envelope.
pub const ID_TIMESTAMP: u8 = 0x1B;
/// The replication data-chain container.
pub const ID_DATA: u8 = 0x83;
/// The join schema/snapshot message.
pub const ID_NEW_SCHEMA: u8 = 0x97;
/// The server kick-message message.
pub const ID_KICK_MESSAGE: u8 = 0x98;
/// The LZ4 compressed application packet.
pub const ID_COMPRESSED_PACKET: u8 = 0xA9;

/// Connected keepalive ping message ID (inside a reliable frame).
pub const MSG_CONNECTED_PING: u8 = 0x00;
/// Connected keepalive pong message ID (inside a reliable frame).
pub const MSG_CONNECTED_PONG: u8 = 0x03;

/// The little-endian Zstd frame magic.
pub const ZSTD_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];

/// Extra room allowed for a compressed representation before the ciphertext
/// itself is rejected, so LZ4's small worst-case expansion still fits.
const COMPRESSED_OVERHEAD: usize = 64 * 1024;

/// True for the top-level application IDs this crate recognizes.
///
/// The gaps (`0x9A`, `0x9C`-`0x9F`, `0xA0`, `0xA5`) are deliberately not
/// included: `0xA0` is the transport NAK and the rest are unassigned.
pub const fn is_known_application_id(id: u8) -> bool {
    matches!(
        id,
        0x04 | 0x81..=0x98 | 0x9B | 0xA1..=0xA4 | 0xA6..=0xA9
    )
}

/// A decoded `0x1B` timestamp envelope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimestampEnvelope<'a> {
    /// The first timestamp.
    pub first: u64,
    /// The second timestamp when the legacy two-timestamp form was detected.
    pub second: Option<u64>,
    /// The wrapped message, starting with its own message ID.
    pub inner: &'a [u8],
}

impl<'a> TimestampEnvelope<'a> {
    /// Decodes a message that begins with `0x1B`.
    ///
    /// The number of timestamps is OPEN. A known application ID directly after
    /// the first timestamp selects the one-timestamp form; otherwise eight
    /// more bytes followed by a known ID select the legacy two-timestamp form.
    pub fn decode(message: &'a [u8]) -> Result<Self> {
        let mut reader = Reader::new(message);
        if reader.u8()? != ID_TIMESTAMP {
            return Err(Error::Malformed("not a timestamp envelope"));
        }
        let first = reader.u64_be()?;
        let rest = reader.rest();
        if let Some(&id) = rest.first()
            && is_known_application_id(id)
        {
            return Ok(Self {
                first,
                second: None,
                inner: rest,
            });
        }
        if rest.len() >= 9 && is_known_application_id(rest[8]) {
            let mut second_reader = Reader::new(&rest[..8]);
            let second = second_reader.u64_be()?;
            return Ok(Self {
                first,
                second: Some(second),
                inner: &rest[8..],
            });
        }
        Err(Error::Malformed(
            "timestamp envelope has no recognizable inner message",
        ))
    }

    /// Encodes a one- or two-timestamp envelope around `inner`.
    pub fn encode(&self) -> Vec<u8> {
        let mut writer = Writer::with_capacity(9 + self.second.map_or(0, |_| 8) + self.inner.len());
        writer.u8(ID_TIMESTAMP).u64_be(self.first);
        if let Some(second) = self.second {
            writer.u64_be(second);
        }
        writer.bytes(self.inner);
        writer.into_inner()
    }
}

/// One opaque `0x83` sub-message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChainItem<'a> {
    /// Sub-message type byte.
    pub id: u8,
    /// Self-delimited body bytes.
    pub body: &'a [u8],
}

/// How a `0x83` chain stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChainTrailer<'a> {
    /// The `0x00` terminator was present.
    Ended,
    /// An id whose body length the transport cannot determine without the
    /// application schema; the rest of the chain is opaque and belongs to the
    /// application decoder.
    Unknown {
        /// The unknown sub-message id.
        id: u8,
        /// Bytes after the id.
        rest: &'a [u8],
    },
}

/// A decoded `0x83` chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataChain<'a> {
    /// Every fully delimited item before the terminator or unknown id.
    pub items: Vec<ChainItem<'a>>,
    /// How the chain ended.
    pub trailer: ChainTrailer<'a>,
}

impl DataChain<'_> {
    /// True when the chain ended with the `0x00` terminator.
    pub fn is_terminated(&self) -> bool {
        self.trailer == ChainTrailer::Ended
    }
}

/// Decodes a full application message that begins with the `0x83` ID.
pub fn decode_data_message<'a>(message: &'a [u8], limits: &Limits) -> Result<DataChain<'a>> {
    let body = message
        .strip_prefix(&[ID_DATA])
        .ok_or(Error::Malformed("not an ID_DATA message"))?;
    decode_chain_body(body, limits)
}

/// Decodes a `0x83` body (the bytes after the `0x83` ID).
pub fn decode_chain_body<'a>(body: &'a [u8], limits: &Limits) -> Result<DataChain<'a>> {
    if body.len() > limits.max_chain_bytes {
        return Err(Error::LimitExceeded {
            what: "data chain",
            limit: limits.max_chain_bytes,
        });
    }
    let mut reader = Reader::new(body);
    let mut items = Vec::new();
    loop {
        let id = reader.u8()?;
        if id == 0 {
            if !reader.is_empty() {
                return Err(Error::Malformed("bytes after the chain terminator"));
            }
            return Ok(DataChain {
                items,
                trailer: ChainTrailer::Ended,
            });
        }
        let rest = reader.rest();
        match measure_chain_item(id, rest, limits)? {
            Some(len) => {
                let item_body = reader.bytes(len)?;
                items.push(ChainItem {
                    id,
                    body: item_body,
                });
            }
            None => {
                return Ok(DataChain {
                    items,
                    trailer: ChainTrailer::Unknown { id, rest },
                });
            }
        }
    }
}

/// Encodes a terminated `0x83` chain from opaque items.
pub fn encode_data_message(items: &[(u8, &[u8])], limits: &Limits) -> Result<Vec<u8>> {
    let mut total: usize = 1;
    for (_, body) in items {
        total = total
            .checked_add(1 + body.len())
            .ok_or(Error::Malformed("chain length overflows"))?;
    }
    if total + 1 > limits.max_chain_bytes {
        return Err(Error::LimitExceeded {
            what: "data chain",
            limit: limits.max_chain_bytes,
        });
    }
    let mut writer = Writer::with_capacity(total + 1);
    writer.u8(ID_DATA);
    for (id, body) in items {
        writer.u8(*id).bytes(body);
    }
    writer.u8(0);
    Ok(writer.into_inner())
}

fn measure_chain_item(id: u8, input: &[u8], limits: &Limits) -> Result<Option<usize>> {
    let mut reader = Reader::new(input);
    let measured = match id {
        0x01 => {
            skip_referent(&mut reader)?;
            true
        }
        0x04 => {
            reader.skip(4)?;
            true
        }
        0x05 => {
            let version = reader.u8()?;
            match version {
                0 | 1 => reader.skip(8)?,
                2 => reader.skip(20)?,
                _ => return Ok(None),
            }
            reader.skip(8)?;
            true
        }
        0x06 => {
            reader.skip(17)?;
            true
        }
        0x0A => {
            skip_referent(&mut reader)?;
            reader.skip(2)?;
            let count = reader.u8()? as usize;
            for _ in 0..count {
                reader.var_uint()?;
            }
            true
        }
        0x0B => {
            let count = reader.u32_be()?;
            if count > 0 {
                let compressed = reader.u32_be()? as usize;
                let uncompressed = reader.u32_be()? as usize;
                bound_compressed_lengths(compressed, uncompressed, limits)?;
                let payload = if compressed == 0 {
                    uncompressed
                } else {
                    compressed
                };
                reader.skip(payload)?;
            }
            true
        }
        0x0C => {
            reader.skip(6)?;
            true
        }
        0x0F => {
            skip_referent(&mut reader)?;
            true
        }
        0x10 | 0x23 => {
            reader.skip(4)?;
            true
        }
        0x13 => {
            skip_referent(&mut reader)?;
            skip_referent(&mut reader)?;
            true
        }
        0x16 => {
            let flags = reader.u8()?;
            let compressed = reader.u32_le()? as usize;
            let uncompressed = reader.u32_le()? as usize;
            bound_compressed_lengths(compressed, uncompressed, limits)?;
            if !matches!(flags, 0x00..=0x02) {
                return Err(Error::InvalidCompressionFlag(flags));
            }
            // The stored variant's T-vector carries a zero compressed length
            // while the payload is the uncompressed body.
            let payload = if flags == 0x02 && compressed == 0 {
                uncompressed
            } else {
                compressed
            };
            reader.skip(payload)?;
            reader.skip(1)?;
            true
        }
        _ => false,
    };
    Ok(measured.then(|| reader.position()))
}

fn skip_referent(reader: &mut Reader<'_>) -> Result<()> {
    let peer = reader.var_uint()?;
    if peer != 0 {
        reader.skip(4)?;
    }
    Ok(())
}

fn bound_compressed_lengths(compressed: usize, uncompressed: usize, limits: &Limits) -> Result<()> {
    if uncompressed > limits.max_uncompressed_bytes {
        return Err(Error::LimitExceeded {
            what: "uncompressed payload",
            limit: limits.max_uncompressed_bytes,
        });
    }
    if compressed
        > limits
            .max_uncompressed_bytes
            .saturating_add(COMPRESSED_OVERHEAD)
    {
        return Err(Error::LimitExceeded {
            what: "compressed payload",
            limit: limits
                .max_uncompressed_bytes
                .saturating_add(COMPRESSED_OVERHEAD),
        });
    }
    Ok(())
}

/// The result of a compression step: plain bytes, or compressed bytes when the
/// relevant codec feature is compiled out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BatchData<'a> {
    /// Uncompressed bytes, borrowed when stored and owned when decoded.
    Plain(Cow<'a, [u8]>),
    /// Compressed bytes passed through because the codec feature is disabled.
    Compressed(Cow<'a, [u8]>),
}

impl BatchData<'_> {
    /// The bytes, compressed or not.
    pub fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Plain(bytes) | Self::Compressed(bytes) => bytes,
        }
    }

    /// True when the bytes are known to be uncompressed.
    pub fn is_plain(&self) -> bool {
        matches!(self, Self::Plain(_))
    }
}

/// A decoded `0x83/0x16` compressed batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompressedBatch<'a> {
    /// Algorithm selector byte.
    pub flags: u8,
    /// Declared compressed length.
    pub compressed_length: u32,
    /// Declared exact uncompressed length.
    pub uncompressed_length: u32,
    /// Compressed payload bytes (or the stored plain bytes for the stored form).
    pub payload: &'a [u8],
    /// Trailing byte, excluded from the compressed payload.
    pub trailer: u8,
}

impl<'a> CompressedBatch<'a> {
    /// Decodes one `0x16` item body.
    pub fn decode(body: &'a [u8], limits: &Limits) -> Result<Self> {
        let mut reader = Reader::new(body);
        let flags = reader.u8()?;
        if !matches!(flags, 0x00..=0x02) {
            return Err(Error::InvalidCompressionFlag(flags));
        }
        let compressed_length = reader.u32_le()?;
        let uncompressed_length = reader.u32_le()?;
        bound_compressed_lengths(
            compressed_length as usize,
            uncompressed_length as usize,
            limits,
        )?;
        let payload_len = if flags == 0x02 && compressed_length == 0 {
            uncompressed_length as usize
        } else {
            compressed_length as usize
        };
        let payload = reader.bytes(payload_len)?;
        let trailer = reader.u8()?;
        if !reader.is_empty() {
            return Err(Error::Malformed("bytes after the compressed batch trailer"));
        }
        if flags == 0x02 && compressed_length != 0 && compressed_length != uncompressed_length {
            return Err(Error::Compression("stored batch lengths disagree"));
        }
        Ok(Self {
            flags,
            compressed_length,
            uncompressed_length,
            payload,
            trailer,
        })
    }

    /// Decompresses (or passes through) the payload.
    pub fn decompress(&self, limits: &Limits) -> Result<BatchData<'a>> {
        let expected = self.uncompressed_length as usize;
        if expected > limits.max_uncompressed_bytes {
            return Err(Error::LimitExceeded {
                what: "uncompressed payload",
                limit: limits.max_uncompressed_bytes,
            });
        }
        match self.flags {
            0x02 => {
                if self.payload.len() != expected {
                    return Err(Error::Compression("stored batch length mismatch"));
                }
                Ok(BatchData::Plain(Cow::Borrowed(self.payload)))
            }
            0x00 => {
                if !self.payload.starts_with(&ZSTD_MAGIC) {
                    return Err(Error::Compression("missing Zstd magic"));
                }
                #[cfg(feature = "zstd")]
                {
                    Ok(BatchData::Plain(Cow::Owned(decompress_zstd(
                        self.payload,
                        expected,
                        limits.max_uncompressed_bytes,
                    )?)))
                }
                #[cfg(not(feature = "zstd"))]
                {
                    Ok(BatchData::Compressed(Cow::Borrowed(self.payload)))
                }
            }
            0x01 => {
                #[cfg(feature = "lz4")]
                {
                    Ok(BatchData::Plain(Cow::Owned(decompress_lz4(
                        self.payload,
                        expected,
                        limits.max_uncompressed_bytes,
                    )?)))
                }
                #[cfg(not(feature = "lz4"))]
                {
                    Ok(BatchData::Compressed(Cow::Borrowed(self.payload)))
                }
            }
            flag => Err(Error::InvalidCompressionFlag(flag)),
        }
    }
}

/// A legacy compressed region (`u32` compressed length, `u32` uncompressed
/// length, payload).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompressedRegion<'a> {
    /// Declared compressed length; zero means stored.
    pub compressed_length: u32,
    /// Exact uncompressed length.
    pub uncompressed_length: u32,
    /// Payload bytes, `compressed_length` or (when stored) `uncompressed_length` long.
    pub payload: &'a [u8],
}

impl<'a> CompressedRegion<'a> {
    /// Decodes a region from `reader`.
    pub fn decode(reader: &mut Reader<'a>, limits: &Limits) -> Result<Self> {
        let compressed_length = reader.u32_be()?;
        let uncompressed_length = reader.u32_be()?;
        bound_compressed_lengths(
            compressed_length as usize,
            uncompressed_length as usize,
            limits,
        )?;
        let payload_len = if compressed_length == 0 {
            uncompressed_length as usize
        } else {
            compressed_length as usize
        };
        let payload = reader.bytes(payload_len)?;
        Ok(Self {
            compressed_length,
            uncompressed_length,
            payload,
        })
    }

    /// Decompresses the region following the spec's length rules.
    pub fn decompress(&self, limits: &Limits) -> Result<BatchData<'a>> {
        let expected = self.uncompressed_length as usize;
        if expected > limits.max_uncompressed_bytes {
            return Err(Error::LimitExceeded {
                what: "uncompressed payload",
                limit: limits.max_uncompressed_bytes,
            });
        }
        if self.compressed_length == 0 {
            if self.payload.len() != expected {
                return Err(Error::Compression("stored region length mismatch"));
            }
            return Ok(BatchData::Plain(Cow::Borrowed(self.payload)));
        }
        if self.payload.starts_with(&ZSTD_MAGIC) {
            #[cfg(feature = "zstd")]
            {
                return Ok(BatchData::Plain(Cow::Owned(decompress_zstd(
                    self.payload,
                    expected,
                    limits.max_uncompressed_bytes,
                )?)));
            }
            #[cfg(not(feature = "zstd"))]
            {
                return Ok(BatchData::Compressed(Cow::Borrowed(self.payload)));
            }
        }
        #[cfg(feature = "lz4")]
        {
            Ok(BatchData::Plain(Cow::Owned(decompress_lz4(
                self.payload,
                expected,
                limits.max_uncompressed_bytes,
            )?)))
        }
        #[cfg(not(feature = "lz4"))]
        {
            Ok(BatchData::Compressed(Cow::Borrowed(self.payload)))
        }
    }
}

/// The legacy `0x83/0x0B` join-data body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JoinData<'a> {
    /// Number of instances in the decompressed stream.
    pub instance_count: u32,
    /// The compressed region, absent for a zero count.
    pub region: Option<CompressedRegion<'a>>,
}

impl<'a> JoinData<'a> {
    /// Decodes a `0x0B` item body.
    pub fn decode(body: &'a [u8], limits: &Limits) -> Result<Self> {
        let mut reader = Reader::new(body);
        let instance_count = reader.u32_be()?;
        if instance_count == 0 {
            if !reader.is_empty() {
                return Err(Error::Malformed("join data with zero count has a body"));
            }
            return Ok(Self {
                instance_count,
                region: None,
            });
        }
        let region = CompressedRegion::decode(&mut reader, limits)?;
        if !reader.is_empty() {
            return Err(Error::Malformed("bytes after the join-data region"));
        }
        Ok(Self {
            instance_count,
            region: Some(region),
        })
    }
}

/// Which wire form a schema frame used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemaFormat {
    /// Current form: two magic bytes, `00 00`, a little-endian size and a Zstd frame.
    Current {
        /// The two-byte codec/version selector.
        magic: [u8; 2],
    },
    /// Legacy form: a big-endian compressed region.
    Legacy,
}

/// A decoded `0x97` schema/join frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaFrame<'a> {
    /// The detected wire form.
    pub format: SchemaFormat,
    /// Declared exact uncompressed length.
    pub decompressed_length: usize,
    /// Decompressed (or passed-through) content.
    pub data: BatchData<'a>,
}

/// Decodes a full `0x97` message.
pub fn decode_schema_frame<'a>(message: &'a [u8], limits: &Limits) -> Result<SchemaFrame<'a>> {
    let body = message
        .strip_prefix(&[ID_NEW_SCHEMA])
        .ok_or(Error::Malformed("not a schema message"))?;
    if body.len() >= 12 && body[2] == 0 && body[3] == 0 && body[8..12] == ZSTD_MAGIC {
        let magic = [body[0], body[1]];
        let decompressed_length = u32::from_le_bytes([body[4], body[5], body[6], body[7]]) as usize;
        if decompressed_length == 0 {
            return Err(Error::Compression("schema frame declares an empty payload"));
        }
        if decompressed_length > limits.max_uncompressed_bytes {
            return Err(Error::LimitExceeded {
                what: "schema snapshot",
                limit: limits.max_uncompressed_bytes,
            });
        }
        let payload = &body[8..];
        #[cfg(feature = "zstd")]
        let data = BatchData::Plain(Cow::Owned(decompress_zstd(
            payload,
            decompressed_length,
            limits.max_uncompressed_bytes,
        )?));
        #[cfg(not(feature = "zstd"))]
        let data = BatchData::Compressed(Cow::Borrowed(payload));
        return Ok(SchemaFrame {
            format: SchemaFormat::Current { magic },
            decompressed_length,
            data,
        });
    }
    let mut reader = Reader::new(body);
    let region = CompressedRegion::decode(&mut reader, limits)?;
    if !reader.is_empty() {
        return Err(Error::Malformed("bytes after the legacy schema region"));
    }
    let data = region.decompress(limits)?;
    Ok(SchemaFrame {
        format: SchemaFormat::Legacy,
        decompressed_length: region.uncompressed_length as usize,
        data,
    })
}

/// A decoded `0xA9` LZ4 compressed application packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompressedPacket<'a> {
    /// Declared exact decompressed length.
    pub decompressed_length: usize,
    /// The decompressed inner message, or the LZ4 block when the feature is off.
    pub data: BatchData<'a>,
    /// Optional two-byte hash trailer when one had to be stripped.
    pub hash: Option<[u8; 2]>,
}

/// Decodes a full `0xA9` message.
pub fn decode_compressed_packet<'a>(
    message: &'a [u8],
    limits: &Limits,
) -> Result<CompressedPacket<'a>> {
    let body = message
        .strip_prefix(&[ID_COMPRESSED_PACKET])
        .ok_or(Error::Malformed("not a compressed packet"))?;
    let mut reader = Reader::new(body);
    let decompressed_length = reader.var_uint_usize(limits.max_uncompressed_bytes)?;
    let block = reader.rest();
    if block.len()
        > limits
            .max_uncompressed_bytes
            .saturating_add(COMPRESSED_OVERHEAD)
    {
        return Err(Error::LimitExceeded {
            what: "compressed packet",
            limit: limits
                .max_uncompressed_bytes
                .saturating_add(COMPRESSED_OVERHEAD),
        });
    }
    #[cfg(feature = "lz4")]
    {
        match decompress_lz4(block, decompressed_length, limits.max_uncompressed_bytes) {
            Ok(data) => Ok(CompressedPacket {
                decompressed_length,
                data: BatchData::Plain(Cow::Owned(data)),
                hash: None,
            }),
            Err(first) => {
                if block.len() >= 2
                    && let Ok(data) = decompress_lz4(
                        &block[..block.len() - 2],
                        decompressed_length,
                        limits.max_uncompressed_bytes,
                    )
                {
                    let mut hash = [0u8; 2];
                    hash.copy_from_slice(&block[block.len() - 2..]);
                    return Ok(CompressedPacket {
                        decompressed_length,
                        data: BatchData::Plain(Cow::Owned(data)),
                        hash: Some(hash),
                    });
                }
                Err(first)
            }
        }
    }
    #[cfg(not(feature = "lz4"))]
    {
        Ok(CompressedPacket {
            decompressed_length,
            data: BatchData::Compressed(Cow::Borrowed(block)),
            hash: None,
        })
    }
}

/// Decompresses one Zstd frame to exactly `expected` bytes.
///
/// The frame must start with [`ZSTD_MAGIC`], pledge no more than the output
/// cap, and end exactly at `expected` bytes.
#[cfg(feature = "zstd")]
pub fn decompress_zstd(payload: &[u8], expected: usize, limit: usize) -> Result<Vec<u8>> {
    if expected > limit {
        return Err(Error::LimitExceeded {
            what: "uncompressed payload",
            limit,
        });
    }
    let mut decoder = ruzstd::decoding::StreamingDecoder::new_with_max_window_size(
        std::io::Cursor::new(payload),
        limit as u64,
    )
    .map_err(|_| Error::Compression("malformed Zstd header"))?;
    let mut output = Vec::new();
    decoder
        .by_ref()
        .take(expected as u64 + 1)
        .read_to_end(&mut output)
        .map_err(|_| Error::Compression("malformed Zstd frame"))?;
    if output.len() != expected {
        return Err(Error::Compression("Zstd output size mismatch"));
    }
    if decoder.get_ref().position() != payload.len() as u64 {
        return Err(Error::Compression("trailing bytes after the Zstd frame"));
    }
    Ok(output)
}

/// Decompresses one raw LZ4 block to exactly `expected` bytes.
#[cfg(feature = "lz4")]
pub fn decompress_lz4(payload: &[u8], expected: usize, limit: usize) -> Result<Vec<u8>> {
    if expected > limit {
        return Err(Error::LimitExceeded {
            what: "uncompressed payload",
            limit,
        });
    }
    let mut output = vec![0u8; expected];
    match lz4_flex::block::decompress_into(payload, &mut output) {
        Ok(written) if written == expected => Ok(output),
        Ok(written) => Err(Error::Compression(if written < expected {
            "LZ4 output is short"
        } else {
            "LZ4 output is long"
        })),
        Err(_) => Err(Error::Compression("malformed LZ4 block")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datagram::{Datagram, Reliability, decode_datagram};

    const LIMITS: Limits = Limits::DEFAULT;

    fn hex(text: &str) -> Vec<u8> {
        text.split_whitespace()
            .map(|byte| u8::from_str_radix(byte, 16).unwrap())
            .collect()
    }

    #[test]
    fn v13_compressed_batch_zstd() {
        let message = hex("83 16 00 0E 00 00 00 05 00 00 00 \
             28 B5 2F FD 20 05 29 00 00 68 65 6C 6C 6F \
             00 00");
        let chain = decode_data_message(&message, &LIMITS).unwrap();
        assert!(chain.is_terminated());
        assert_eq!(chain.items.len(), 1);
        let item = chain.items[0];
        assert_eq!(item.id, 0x16);
        let batch = CompressedBatch::decode(item.body, &LIMITS).unwrap();
        assert_eq!(batch.flags, 0x00);
        assert_eq!(batch.compressed_length, 14);
        assert_eq!(batch.uncompressed_length, 5);
        assert_eq!(batch.trailer, 0);
        assert_eq!(batch.decompress(&LIMITS).unwrap().as_bytes(), b"hello");

        // The same message inside a full reliable-ordered frame set (V13).
        let datagram = hex("80 0A 00 00 60 00 D8 07 00 00 07 00 00 00 \
             83 16 00 0E 00 00 00 05 00 00 00 \
             28 B5 2F FD 20 05 29 00 00 68 65 6C 6C 6F 00 00");
        match decode_datagram(&datagram, &LIMITS).unwrap() {
            Datagram::Frames(frame_set) => {
                let frame = frame_set.frames[0];
                assert_eq!(frame.reliability, Reliability::ReliableOrdered);
                assert_eq!(frame.payload, message);
            }
            other => panic!("unexpected datagram: {other:?}"),
        }
    }

    #[test]
    fn v13_compressed_batch_lz4_and_stored() {
        let lz4 = hex("83 16 01 06 00 00 00 05 00 00 00 50 68 65 6C 6C 6F 00 00");
        let chain = decode_data_message(&lz4, &LIMITS).unwrap();
        let batch = CompressedBatch::decode(chain.items[0].body, &LIMITS).unwrap();
        assert_eq!(batch.flags, 1);
        assert_eq!(batch.decompress(&LIMITS).unwrap().as_bytes(), b"hello");

        let stored = hex("83 16 02 00 00 00 00 05 00 00 00 68 65 6C 6C 6F 00 00");
        let chain = decode_data_message(&stored, &LIMITS).unwrap();
        let batch = CompressedBatch::decode(chain.items[0].body, &LIMITS).unwrap();
        assert_eq!(batch.flags, 2);
        assert_eq!(batch.decompress(&LIMITS).unwrap().as_bytes(), b"hello");
    }

    #[test]
    fn v14_lz4_compressed_packet() {
        let message = hex("A9 05 50 68 65 6C 6C 6F");
        let packet = decode_compressed_packet(&message, &LIMITS).unwrap();
        assert_eq!(packet.decompressed_length, 5);
        assert_eq!(packet.data.as_bytes(), b"hello");
        assert_eq!(packet.hash, None);

        let with_hash = hex("A9 05 50 68 65 6C 6C 6F AA BB");
        let packet = decode_compressed_packet(&with_hash, &LIMITS).unwrap();
        assert_eq!(packet.data.as_bytes(), b"hello");
        assert_eq!(packet.hash, Some([0xAA, 0xBB]));
    }

    #[test]
    fn v15_schema_frame_current_and_legacy() {
        let current = hex("97 A3 CF 00 00 05 00 00 00 \
             28 B5 2F FD 20 05 29 00 00 68 65 6C 6C 6F");
        let frame = decode_schema_frame(&current, &LIMITS).unwrap();
        assert_eq!(
            frame.format,
            SchemaFormat::Current {
                magic: [0xA3, 0xCF]
            }
        );
        assert_eq!(frame.decompressed_length, 5);
        assert_eq!(frame.data.as_bytes(), b"hello");

        let legacy = hex("97 00 00 00 0E 00 00 00 05 \
             28 B5 2F FD 20 05 29 00 00 68 65 6C 6C 6F");
        let frame = decode_schema_frame(&legacy, &LIMITS).unwrap();
        assert_eq!(frame.format, SchemaFormat::Legacy);
        assert_eq!(frame.decompressed_length, 5);
        assert_eq!(frame.data.as_bytes(), b"hello");
    }

    #[test]
    fn v16_legacy_join_chunk() {
        let message = hex("83 0B 00 00 00 01 00 00 00 0E 00 00 00 05 \
             28 B5 2F FD 20 05 29 00 00 68 65 6C 6C 6F 00");
        let chain = decode_data_message(&message, &LIMITS).unwrap();
        assert_eq!(chain.items.len(), 1);
        assert_eq!(chain.items[0].id, 0x0B);
        let join = JoinData::decode(chain.items[0].body, &LIMITS).unwrap();
        assert_eq!(join.instance_count, 1);
        let region = join.region.unwrap();
        assert_eq!(region.compressed_length, 14);
        assert_eq!(region.uncompressed_length, 5);
        assert_eq!(region.decompress(&LIMITS).unwrap().as_bytes(), b"hello");
    }

    #[test]
    fn timestamp_envelope_one_and_two() {
        let one = hex("1B 00 00 00 00 00 00 04 D2 A9 05 50 68 65 6C 6C 6F");
        let envelope = TimestampEnvelope::decode(&one).unwrap();
        assert_eq!(envelope.first, 1234);
        assert_eq!(envelope.second, None);
        assert_eq!(envelope.inner[0], 0xA9);
        assert_eq!(envelope.encode(), one);

        let two = vec![
            ID_TIMESTAMP,
            0,
            0,
            0,
            0,
            0,
            0,
            4,
            0xD2,
            0,
            0,
            0,
            0,
            0,
            0,
            4,
            0xD3,
            0xA9,
            5,
        ];
        let envelope = TimestampEnvelope::decode(&two).unwrap();
        assert_eq!(envelope.first, 1234);
        assert_eq!(envelope.second, Some(1235));
        assert_eq!(envelope.inner, &[0xA9, 5]);
        assert_eq!(envelope.encode(), two);

        assert!(TimestampEnvelope::decode(&[ID_TIMESTAMP, 0, 0]).is_err());
    }

    #[test]
    fn chain_measures_cframe_acknowledgement_items() {
        // 0x0A: null referent, property id 1, two version varuints 5 and 7.
        let message = hex("83 0A 00 00 01 02 05 07 00");
        let chain = decode_data_message(&message, &LIMITS).unwrap();
        assert_eq!(chain.items.len(), 1);
        assert_eq!(chain.items[0].id, 0x0A);
        assert_eq!(chain.items[0].body, &[0x00, 0x00, 0x01, 0x02, 0x05, 0x07]);
        assert!(chain.is_terminated());
    }

    #[test]
    fn chain_stops_at_unknown_without_guessing() {
        let message = hex("83 04 00 00 00 01 99 01 02 03");
        let chain = decode_data_message(&message, &LIMITS).unwrap();
        assert_eq!(chain.items.len(), 1);
        assert_eq!(chain.items[0].id, 0x04);
        assert_eq!(
            chain.trailer,
            ChainTrailer::Unknown {
                id: 0x99,
                rest: &[0x01, 0x02, 0x03]
            }
        );
        assert!(!chain.is_terminated());
    }

    #[test]
    fn malformed_chain_and_compression_rules() {
        // Missing terminator.
        assert!(decode_data_message(&[0x83, 0x04, 0, 0, 0, 1], &LIMITS).is_err());
        // Body after terminator.
        assert!(decode_data_message(&[0x83, 0x00, 0xAA], &LIMITS).is_err());
        // Unknown compression flag.
        let body = hex("7F 00 00 00 00 05 00 00 00 00");
        assert_eq!(
            CompressedBatch::decode(&body, &LIMITS).unwrap_err(),
            Error::InvalidCompressionFlag(0x7F)
        );
        // Wrong uncompressed size.
        let message = hex("83 16 00 0E 00 00 00 06 00 00 00 \
             28 B5 2F FD 20 05 29 00 00 68 65 6C 6C 6F 00 00");
        let chain = decode_data_message(&message, &LIMITS).unwrap();
        let batch = CompressedBatch::decode(chain.items[0].body, &LIMITS).unwrap();
        assert!(batch.decompress(&LIMITS).is_err());
        // Declared payload beyond the body.
        let short = hex("83 16 00 20 00 00 00 05 00 00 00 28 B5 2F FD 00");
        assert!(decode_data_message(&short, &LIMITS).is_err());
    }

    #[test]
    fn truncation_every_offset_is_an_error() {
        let zstd = hex("83 16 00 0E 00 00 00 05 00 00 00 \
             28 B5 2F FD 20 05 29 00 00 68 65 6C 6C 6F 00 00");
        for cut in 0..zstd.len() {
            assert!(
                decode_data_message(&zstd[..cut], &LIMITS).is_err(),
                "prefix {cut} unexpectedly decoded"
            );
        }
        let schema = hex("97 A3 CF 00 00 05 00 00 00 \
             28 B5 2F FD 20 05 29 00 00 68 65 6C 6C 6F");
        for cut in 0..schema.len() {
            assert!(decode_schema_frame(&schema[..cut], &LIMITS).is_err());
        }
        let packet = hex("A9 05 50 68 65 6C 6C 6F");
        for cut in 0..packet.len() {
            assert!(decode_compressed_packet(&packet[..cut], &LIMITS).is_err());
        }
    }

    #[test]
    fn decompression_caps_are_checked_before_allocating() {
        let limits = Limits {
            max_uncompressed_bytes: 4,
            ..Limits::DEFAULT
        };
        let message = hex("83 16 02 00 00 00 00 05 00 00 00 68 65 6C 6C 6F 00 00");
        // The chain walker rejects the declared length before the batch decoder
        // ever sees it.
        assert!(decode_data_message(&message, &limits).is_err());

        let packet = hex("A9 05 50 68 65 6C 6C 6F");
        assert!(matches!(
            decode_compressed_packet(&packet, &limits),
            Err(Error::LimitExceeded { .. })
        ));
    }

    #[test]
    fn known_ids() {
        assert!(is_known_application_id(0x04));
        assert!(is_known_application_id(0x83));
        assert!(is_known_application_id(0xA9));
        assert!(!is_known_application_id(0xA0));
        assert!(!is_known_application_id(0xA5));
        assert!(!is_known_application_id(0x9A));
        assert!(!is_known_application_id(0x00));
    }
}
