//! Frame layout and the checked binary reader and writer.
//!
//! Frames are the unit the transport moves. Every frame names a lane and
//! carries exactly one encoded message. All integers are little-endian.

use std::fmt;

use crate::error::{CodecError, ProtocolError};
use crate::transport::Reliability;

/// The four bytes every frame starts with.
pub const FRAME_MAGIC: [u8; 4] = *b"RBXN";
/// The frame header version this crate writes and accepts.
pub const FRAME_HEADER_VERSION: u8 = 1;
/// The size of the fixed frame header in bytes.
pub const FRAME_HEADER_SIZE: usize = 10;
/// The largest frame payload any lane accepts, in bytes.
pub const MAX_FRAME_PAYLOAD: usize = 4 * 1024 * 1024;

/// A logical stream inside a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lane {
    /// Handshake and snapshot boundary messages.
    Control,
    /// Instance and property replication, including ownership.
    Replication,
    /// Reliable remote events.
    Event,
    /// Remote-function invocations and responses.
    Function,
    /// Unreliable remote events.
    Unreliable,
}

impl Lane {
    /// The byte that names this lane on the wire.
    pub const fn tag(self) -> u8 {
        match self {
            Self::Control => 0,
            Self::Replication => 1,
            Self::Event => 2,
            Self::Function => 3,
            Self::Unreliable => 4,
        }
    }

    /// The lane with the given tag, or `None`.
    pub const fn from_tag(tag: u8) -> Option<Self> {
        match tag {
            0 => Some(Self::Control),
            1 => Some(Self::Replication),
            2 => Some(Self::Event),
            3 => Some(Self::Function),
            4 => Some(Self::Unreliable),
            _ => None,
        }
    }

    /// The delivery guarantee frames on this lane use.
    pub const fn reliability(self) -> Reliability {
        match self {
            Self::Control | Self::Replication | Self::Event | Self::Function => {
                Reliability::ReliableOrdered
            }
            Self::Unreliable => Reliability::Unreliable,
        }
    }
}

impl fmt::Display for Lane {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Control => "control",
            Self::Replication => "replication",
            Self::Event => "event",
            Self::Function => "function",
            Self::Unreliable => "unreliable",
        })
    }
}

/// A decoded frame header borrowing its payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame<'a> {
    /// The lane the frame belongs to.
    pub lane: Lane,
    /// Exactly one encoded message.
    pub payload: &'a [u8],
}

/// Writes a frame header in front of `payload`.
pub fn encode_frame(lane: Lane, payload: &[u8]) -> Result<Vec<u8>, ProtocolError> {
    if payload.is_empty() {
        return Err(ProtocolError::EmptyPayload);
    }
    if payload.len() > MAX_FRAME_PAYLOAD {
        return Err(ProtocolError::FrameTooLarge {
            size: payload.len(),
            limit: MAX_FRAME_PAYLOAD,
        });
    }
    let mut bytes = Vec::with_capacity(FRAME_HEADER_SIZE + payload.len());
    bytes.extend_from_slice(&FRAME_MAGIC);
    bytes.push(FRAME_HEADER_VERSION);
    bytes.push(lane.tag());
    bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    bytes.extend_from_slice(payload);
    Ok(bytes)
}

/// Parses a frame header and checks its payload length.
pub fn decode_frame(bytes: &[u8]) -> Result<Frame<'_>, ProtocolError> {
    if bytes.len() < FRAME_HEADER_SIZE {
        return Err(ProtocolError::BadFrameLength {
            length: bytes.len(),
            limit: FRAME_HEADER_SIZE,
        });
    }
    if bytes[0..4] != FRAME_MAGIC {
        return Err(ProtocolError::BadMagic);
    }
    if bytes[4] != FRAME_HEADER_VERSION {
        return Err(ProtocolError::UnsupportedFrameVersion(bytes[4]));
    }
    let lane = Lane::from_tag(bytes[5]).ok_or(ProtocolError::UnknownLane(bytes[5]))?;
    let length = u32::from_le_bytes([bytes[6], bytes[7], bytes[8], bytes[9]]) as usize;
    if length == 0 {
        return Err(ProtocolError::EmptyPayload);
    }
    if length > MAX_FRAME_PAYLOAD {
        return Err(ProtocolError::FrameTooLarge {
            size: length,
            limit: MAX_FRAME_PAYLOAD,
        });
    }
    if bytes.len() != FRAME_HEADER_SIZE + length {
        return Err(ProtocolError::BadFrameLength {
            length: bytes.len() - FRAME_HEADER_SIZE,
            limit: length,
        });
    }
    Ok(Frame {
        lane,
        payload: &bytes[FRAME_HEADER_SIZE..],
    })
}

/// An append-only writer for one message payload.
#[derive(Debug, Default)]
pub(crate) struct Writer {
    bytes: Vec<u8>,
}

impl Writer {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn into_inner(self) -> Vec<u8> {
        self.bytes
    }

    pub(crate) fn u8(&mut self, value: u8) {
        self.bytes.push(value);
    }

    pub(crate) fn bool(&mut self, value: bool) {
        self.u8(u8::from(value));
    }

    pub(crate) fn u16(&mut self, value: u16) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub(crate) fn i16(&mut self, value: i16) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub(crate) fn u32(&mut self, value: u32) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub(crate) fn u64(&mut self, value: u64) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub(crate) fn i32(&mut self, value: i32) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub(crate) fn i64(&mut self, value: i64) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub(crate) fn f32(&mut self, value: f32) {
        self.bytes.extend_from_slice(&value.to_bits().to_le_bytes());
    }

    pub(crate) fn f64(&mut self, value: f64) {
        self.bytes.extend_from_slice(&value.to_bits().to_le_bytes());
    }

    pub(crate) fn bytes(&mut self, value: &[u8]) -> Result<(), CodecError> {
        let length = u32::try_from(value.len()).map_err(|_| CodecError::CollectionTooLong {
            collection: "byte string",
        })?;
        self.u32(length);
        self.bytes.extend_from_slice(value);
        Ok(())
    }

    pub(crate) fn string(&mut self, value: &str) -> Result<(), CodecError> {
        self.bytes(value.as_bytes())
    }

    pub(crate) fn count(&mut self, value: usize) -> Result<(), CodecError> {
        let count = u32::try_from(value).map_err(|_| CodecError::CollectionTooLong {
            collection: "collection",
        })?;
        self.u32(count);
        Ok(())
    }
}

/// A bounds-checked reader over one message payload.
#[derive(Debug)]
pub(crate) struct Reader<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    pub(crate) fn remaining(&self) -> usize {
        self.bytes.len() - self.offset
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], CodecError> {
        if count > self.remaining() {
            return Err(CodecError::UnexpectedEnd {
                needed: count,
                available: self.remaining(),
            });
        }
        let start = self.offset;
        self.offset += count;
        Ok(&self.bytes[start..self.offset])
    }

    pub(crate) fn u8(&mut self) -> Result<u8, CodecError> {
        Ok(self.take(1)?[0])
    }

    pub(crate) fn bool(&mut self) -> Result<bool, CodecError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(CodecError::InvalidBool(other)),
        }
    }

    pub(crate) fn u16(&mut self) -> Result<u16, CodecError> {
        let bytes = self.take(2)?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    pub(crate) fn i16(&mut self) -> Result<i16, CodecError> {
        let bytes = self.take(2)?;
        Ok(i16::from_le_bytes([bytes[0], bytes[1]]))
    }

    pub(crate) fn u32(&mut self) -> Result<u32, CodecError> {
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    pub(crate) fn u64(&mut self) -> Result<u64, CodecError> {
        let bytes = self.take(8)?;
        Ok(u64::from_le_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]))
    }

    pub(crate) fn i32(&mut self) -> Result<i32, CodecError> {
        Ok(i32::from_le_bytes(
            self.take(4)?.try_into().expect("four bytes"),
        ))
    }

    pub(crate) fn i64(&mut self) -> Result<i64, CodecError> {
        Ok(i64::from_le_bytes(
            self.take(8)?.try_into().expect("eight bytes"),
        ))
    }

    pub(crate) fn f32(&mut self) -> Result<f32, CodecError> {
        Ok(f32::from_bits(self.u32()?))
    }

    pub(crate) fn f64(&mut self) -> Result<f64, CodecError> {
        Ok(f64::from_bits(self.u64()?))
    }

    pub(crate) fn bytes(&mut self) -> Result<Vec<u8>, CodecError> {
        let length = self.u32()? as usize;
        if length > self.remaining() {
            return Err(CodecError::UnexpectedEnd {
                needed: length,
                available: self.remaining(),
            });
        }
        Ok(self.take(length)?.to_vec())
    }

    pub(crate) fn string(&mut self) -> Result<String, CodecError> {
        let bytes = self.bytes()?;
        String::from_utf8(bytes).map_err(|_| CodecError::InvalidUtf8)
    }

    pub(crate) fn count(&mut self, limit: usize) -> Result<usize, CodecError> {
        let count = self.u32()? as usize;
        if count > limit {
            return Err(CodecError::LengthTooLong {
                length: count,
                limit,
            });
        }
        Ok(count)
    }

    pub(crate) fn finish(self) -> Result<(), CodecError> {
        if self.remaining() == 0 {
            Ok(())
        } else {
            Err(CodecError::TrailingBytes {
                remaining: self.remaining(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_round_trip() {
        let frame = encode_frame(Lane::Replication, b"payload").expect("encode");
        let decoded = decode_frame(&frame).expect("decode");
        assert_eq!(decoded.lane, Lane::Replication);
        assert_eq!(decoded.payload, b"payload");
    }

    #[test]
    fn bad_magic_is_rejected() {
        let mut frame = encode_frame(Lane::Control, b"x").expect("encode");
        frame[0] = b'X';
        assert_eq!(decode_frame(&frame), Err(ProtocolError::BadMagic));
    }

    #[test]
    fn length_must_match() {
        let mut frame = encode_frame(Lane::Control, b"x").expect("encode");
        frame.pop();
        assert!(matches!(
            decode_frame(&frame),
            Err(ProtocolError::BadFrameLength { .. })
        ));
    }

    #[test]
    fn empty_payload_is_rejected() {
        assert_eq!(
            encode_frame(Lane::Event, &[]),
            Err(ProtocolError::EmptyPayload)
        );
    }

    #[test]
    fn reader_rejects_overrun() {
        let mut reader = Reader::new(&[1, 2]);
        assert!(matches!(
            reader.u32(),
            Err(CodecError::UnexpectedEnd { .. })
        ));
    }
}
