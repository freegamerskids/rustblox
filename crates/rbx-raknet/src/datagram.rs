//! Connected-phase datagrams, frames and acknowledgement records.

use crate::Limits;
use crate::error::{Error, Result};
use crate::wire::{Reader, Writer};

/// Length of a frame-set datagram header: flags plus a little-endian `u24`.
pub const DATAGRAM_HEADER_LEN: usize = 4;
/// Bit 7: the datagram is a connected-phase datagram.
pub const FLAG_VALID: u8 = 0x80;
/// Bit 6: the datagram carries an ACK record list.
pub const FLAG_ACK: u8 = 0x40;
/// Bit 5: the datagram carries a NAK record list.
pub const FLAG_NAK: u8 = 0x20;
/// Bit 4: packet-pair congestion marker.
pub const FLAG_PACKET_PAIR: u8 = 0x10;
/// Bit 3: the sender had a backlog.
pub const FLAG_CONTINUOUS_SEND: u8 = 0x08;
/// Bit 2: stock RakNet's optional B/AS arrival statistic. Rejected as unsupported.
pub const FLAG_NEEDS_BAS: u8 = 0x04;
/// Largest frame payload the u16 bit-length field can describe under the spec's cap.
pub const MAX_FRAME_PAYLOAD_BYTES: usize = 8191;
/// Datagram sequence numbers wrap modulo `2^24`.
pub const SEQUENCE_MODULUS: u32 = 1 << 24;
/// Mask for a 24-bit sequence number.
pub const SEQUENCE_MASK: u32 = SEQUENCE_MODULUS - 1;
const SEQUENCE_HALF: u32 = SEQUENCE_MODULUS / 2;

/// True when `a` is strictly after `b` in 24-bit sequence space.
pub fn sequence_after(a: u32, b: u32) -> bool {
    let distance = a.wrapping_sub(b) & SEQUENCE_MASK;
    distance != 0 && distance < SEQUENCE_HALF
}

/// The distance from `b` forward to `a` in 24-bit sequence space.
pub fn sequence_distance(a: u32, b: u32) -> u32 {
    a.wrapping_sub(b) & SEQUENCE_MASK
}

/// A frame reliability class as carried in the top three bits of a frame's flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reliability {
    /// Sent once, no acknowledgement.
    Unreliable,
    /// Sequenced without reliability.
    UnreliableSequenced,
    /// Reliable, unordered.
    Reliable,
    /// Reliable, ordered per channel.
    ReliableOrdered,
    /// Reliable and sequenced per channel.
    ReliableSequenced,
}

impl Reliability {
    /// Decodes the three-bit wire value; 5-7 are reserved and rejected.
    pub fn from_wire(value: u8) -> Result<Self> {
        match value {
            0 => Ok(Self::Unreliable),
            1 => Ok(Self::UnreliableSequenced),
            2 => Ok(Self::Reliable),
            3 => Ok(Self::ReliableOrdered),
            4 => Ok(Self::ReliableSequenced),
            other => Err(Error::InvalidReliability(other)),
        }
    }

    /// The three-bit wire value.
    pub const fn to_wire(self) -> u8 {
        match self {
            Self::Unreliable => 0,
            Self::UnreliableSequenced => 1,
            Self::Reliable => 2,
            Self::ReliableOrdered => 3,
            Self::ReliableSequenced => 4,
        }
    }

    /// True when the frame carries a reliable index and is retransmitted.
    pub const fn is_reliable(self) -> bool {
        matches!(
            self,
            Self::Reliable | Self::ReliableOrdered | Self::ReliableSequenced
        )
    }

    /// True when the frame carries a sequencing index.
    pub const fn is_sequenced(self) -> bool {
        matches!(self, Self::UnreliableSequenced | Self::ReliableSequenced)
    }

    /// True when the frame carries an ordering index and channel.
    pub const fn is_ordered(self) -> bool {
        matches!(
            self,
            Self::UnreliableSequenced | Self::ReliableOrdered | Self::ReliableSequenced
        )
    }

    /// True when delivery waits in a per-channel reorder buffer.
    ///
    /// Sequenced classes carry ordering fields too, but they are delivered
    /// through the sequencing watermark instead of the ordering buffer.
    pub const fn uses_ordering_buffer(self) -> bool {
        matches!(self, Self::ReliableOrdered)
    }
}

/// The splitting metadata of a fragmented message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SplitHeader {
    /// Total number of fragments.
    pub count: u32,
    /// Sender-chosen id, unique among in-flight split messages.
    pub id: u16,
    /// Zero-based fragment index, less than `count`.
    pub index: u32,
}

/// A connected datagram's flags byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DatagramFlags(pub u8);

impl DatagramFlags {
    /// A minimal frame-set datagram.
    pub const FRAME_SET: Self = Self(FLAG_VALID);
    /// An ACK datagram.
    pub const ACK: Self = Self(FLAG_VALID | FLAG_ACK);
    /// A NAK datagram.
    pub const NAK: Self = Self(FLAG_VALID | FLAG_NAK);

    /// True when the valid bit is set.
    pub const fn is_valid(self) -> bool {
        self.0 & FLAG_VALID != 0
    }

    /// True when the ACK bit is set.
    pub const fn is_ack(self) -> bool {
        self.0 & FLAG_ACK != 0
    }

    /// True when the NAK bit is set.
    pub const fn is_nak(self) -> bool {
        self.0 & FLAG_NAK != 0
    }

    /// Validates the bits that matter to the connected phase.
    pub fn validate(self) -> Result<()> {
        if !self.is_valid() {
            return Err(Error::InvalidDatagramFlags(self.0));
        }
        if self.is_ack() && self.is_nak() {
            return Err(Error::InvalidDatagramFlags(self.0));
        }
        if self.0 & FLAG_NEEDS_BAS != 0 {
            return Err(Error::Unsupported("ACK/NAK B/AS statistic"));
        }
        Ok(())
    }
}

/// A decoded frame header plus a borrowed payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame<'a> {
    /// Reliability class.
    pub reliability: Reliability,
    /// True when the split-bit is set.
    pub split: bool,
    /// Payload length in bits.
    pub length_bits: u16,
    /// Reliable index; zero when absent.
    pub reliable_index: u32,
    /// Sequencing index; zero when absent.
    pub sequencing_index: u32,
    /// Ordering index; zero when absent.
    pub ordering_index: u32,
    /// Ordering channel; zero when absent.
    pub channel: u8,
    /// Split metadata when `split` is set.
    pub split_header: Option<SplitHeader>,
    /// Frame payload, `ceil(length_bits / 8)` bytes.
    pub payload: &'a [u8],
}

impl<'a> Frame<'a> {
    /// The header length in bytes for this reliability and split shape.
    pub const fn header_len(reliability: Reliability, split: bool) -> usize {
        let mut len = 3;
        if reliability.is_reliable() {
            len += 3;
        }
        if reliability.is_sequenced() {
            len += 3;
        }
        if reliability.is_ordered() {
            len += 4;
        }
        if split {
            len += 10;
        }
        len
    }

    /// The payload length in bits for a byte-aligned payload.
    pub fn bits_for(payload_len: usize) -> Result<u16> {
        if payload_len == 0 {
            return Err(Error::Malformed("zero-length frame payload"));
        }
        if payload_len > MAX_FRAME_PAYLOAD_BYTES {
            return Err(Error::LimitExceeded {
                what: "frame payload",
                limit: MAX_FRAME_PAYLOAD_BYTES,
            });
        }
        Ok((payload_len * 8) as u16)
    }

    /// Writes the frame, including its header and payload.
    pub fn encode(&self, writer: &mut Writer) -> Result<()> {
        if self.payload.is_empty() {
            return Err(Error::Malformed("zero-length frame payload"));
        }
        if self.payload.len() > MAX_FRAME_PAYLOAD_BYTES {
            return Err(Error::LimitExceeded {
                what: "frame payload",
                limit: MAX_FRAME_PAYLOAD_BYTES,
            });
        }
        let expected_bits = (self.payload.len() * 8) as u16;
        let length_bits = if self.length_bits == 0 {
            expected_bits
        } else {
            self.length_bits
        };
        let expected_bytes = usize::from(length_bits).div_ceil(8);
        if expected_bytes != self.payload.len() {
            return Err(Error::Malformed(
                "length_bits does not match the payload length",
            ));
        }
        let mut flags = self.reliability.to_wire() << 5;
        if self.split {
            flags |= 0x10;
        }
        writer.u8(flags).u16_be(length_bits);
        if self.reliability.is_reliable() {
            writer.u24_le(self.reliable_index & SEQUENCE_MASK);
        }
        if self.reliability.is_sequenced() {
            writer.u24_le(self.sequencing_index & SEQUENCE_MASK);
        }
        if self.reliability.is_ordered() {
            writer
                .u24_le(self.ordering_index & SEQUENCE_MASK)
                .u8(self.channel);
        }
        if self.split {
            let split = self
                .split_header
                .ok_or(Error::Malformed("split bit set without split header"))?;
            writer
                .u32_be(split.count)
                .u16_be(split.id)
                .u32_be(split.index);
        }
        writer.bytes(self.payload);
        Ok(())
    }
}

/// Reads one frame from `reader`, validating every length and field presence.
pub fn decode_frame<'a>(reader: &mut Reader<'a>, limits: &Limits) -> Result<Frame<'a>> {
    let flags = reader.u8()?;
    let reliability = Reliability::from_wire(flags >> 5)?;
    let split = flags & 0x10 != 0;
    let length_bits = reader.u16_be()?;
    if length_bits == 0 {
        return Err(Error::Malformed("zero-length frame payload"));
    }
    let payload_bytes = usize::from(length_bits).div_ceil(8);
    if payload_bytes > MAX_FRAME_PAYLOAD_BYTES {
        return Err(Error::LimitExceeded {
            what: "frame payload",
            limit: MAX_FRAME_PAYLOAD_BYTES,
        });
    }
    if payload_bytes > reader.remaining() {
        return Err(Error::Truncated {
            needed: payload_bytes,
            remaining: reader.remaining(),
        });
    }
    let mut frame = Frame {
        reliability,
        split,
        length_bits,
        reliable_index: 0,
        sequencing_index: 0,
        ordering_index: 0,
        channel: 0,
        split_header: None,
        payload: &[],
    };
    if reliability.is_reliable() {
        frame.reliable_index = reader.u24_le()?;
    }
    if reliability.is_sequenced() {
        frame.sequencing_index = reader.u24_le()?;
    }
    if reliability.is_ordered() {
        frame.ordering_index = reader.u24_le()?;
        frame.channel = reader.u8()?;
        if frame.channel > 31 {
            return Err(Error::InvalidChannel(frame.channel));
        }
    }
    if split {
        let count = reader.u32_be()?;
        let id = reader.u16_be()?;
        let index = reader.u32_be()?;
        if count == 0 || index >= count || count as usize > limits.max_split_fragments {
            return Err(Error::InvalidSplit { id, count, index });
        }
        frame.split_header = Some(SplitHeader { count, id, index });
    }
    frame.payload = reader.bytes(payload_bytes)?;
    Ok(frame)
}

/// One ACK/NAK record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AckRecord {
    /// A single datagram sequence.
    Single(u32),
    /// An inclusive range of datagram sequences.
    Range {
        /// First sequence.
        min: u32,
        /// Last sequence.
        max: u32,
    },
}

impl AckRecord {
    /// The first sequence covered by the record.
    pub const fn start(self) -> u32 {
        match self {
            Self::Single(sequence) => sequence,
            Self::Range { min, .. } => min,
        }
    }

    /// True when the record covers `sequence`.
    pub fn contains(self, sequence: u32) -> bool {
        match self {
            Self::Single(single) => single == sequence,
            Self::Range { min, max } => {
                let distance = sequence.wrapping_sub(min) & SEQUENCE_MASK;
                let span = max.wrapping_sub(min) & SEQUENCE_MASK;
                distance <= span
            }
        }
    }
}

/// A decoded ACK or NAK record list.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AckNak {
    records: Vec<AckRecord>,
}

impl AckNak {
    /// Wraps a record list.
    pub fn new(records: Vec<AckRecord>) -> Self {
        Self { records }
    }

    /// The records.
    pub fn records(&self) -> &[AckRecord] {
        &self.records
    }

    /// True when no record covers `sequence`.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// True when any record covers `sequence`.
    pub fn contains(&self, sequence: u32) -> bool {
        self.records.iter().any(|record| record.contains(sequence))
    }

    /// Encodes the list with `flags` (an ACK or NAK datagram flags byte).
    pub fn encode(&self, flags: DatagramFlags) -> Result<Vec<u8>> {
        flags.validate()?;
        if !flags.is_ack() && !flags.is_nak() {
            return Err(Error::Malformed("ACK/NAK flags expected"));
        }
        if self.records.len() > u16::MAX as usize {
            return Err(Error::LimitExceeded {
                what: "ACK/NAK records",
                limit: u16::MAX as usize,
            });
        }
        let mut writer = Writer::with_capacity(3 + self.records.len() * 7);
        writer.u8(flags.0).u16_be(self.records.len() as u16);
        for record in &self.records {
            match *record {
                AckRecord::Single(sequence) => {
                    if sequence > SEQUENCE_MASK {
                        return Err(Error::Malformed("sequence number exceeds 24 bits"));
                    }
                    writer.u8(0x01).u24_le(sequence);
                }
                AckRecord::Range { min, max } => {
                    if min > SEQUENCE_MASK || max > SEQUENCE_MASK {
                        return Err(Error::Malformed("sequence number exceeds 24 bits"));
                    }
                    if max < min {
                        return Err(Error::InvalidAckRange { min, max });
                    }
                    writer.u8(0x00).u24_le(min).u24_le(max);
                }
            }
        }
        Ok(writer.into_inner())
    }
}

/// Decodes an ACK/NAK list from bytes that start at the record count.
pub fn decode_ack_nak(data: &[u8], limits: &Limits) -> Result<AckNak> {
    let mut reader = Reader::new(data);
    let count = reader.u16_be()? as usize;
    if count > limits.max_ack_records {
        return Err(Error::LimitExceeded {
            what: "ACK/NAK records",
            limit: limits.max_ack_records,
        });
    }
    // Every record is at least four bytes; validate before allocating.
    if count > reader.remaining() / 4 {
        return Err(Error::Truncated {
            needed: count * 4,
            remaining: reader.remaining(),
        });
    }
    let mut records = Vec::with_capacity(count);
    for _ in 0..count {
        match reader.u8()? {
            0x01 => records.push(AckRecord::Single(reader.u24_le()?)),
            0x00 => {
                let min = reader.u24_le()?;
                let max = reader.u24_le()?;
                if max < min || sequence_distance(max, min) >= SEQUENCE_HALF {
                    return Err(Error::InvalidAckRange { min, max });
                }
                records.push(AckRecord::Range { min, max });
            }
            tag => return Err(Error::InvalidAckTag(tag)),
        }
    }
    if !reader.is_empty() {
        return Err(Error::Malformed("trailing bytes after ACK/NAK records"));
    }
    Ok(AckNak::new(records))
}

/// A frame-set datagram: sequence number, flags and decoded frames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameDatagram<'a> {
    /// Datagram flags.
    pub flags: DatagramFlags,
    /// Datagram sequence number.
    pub sequence: u32,
    /// Frames in wire order.
    pub frames: Vec<Frame<'a>>,
}

/// A decoded connected datagram.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Datagram<'a> {
    /// A frame-set datagram.
    Frames(FrameDatagram<'a>),
    /// An ACK record list.
    Ack(AckNak),
    /// A NAK record list.
    Nak(AckNak),
}

/// Decodes a connected datagram, dispatching on its flags.
pub fn decode_datagram<'a>(data: &'a [u8], limits: &Limits) -> Result<Datagram<'a>> {
    let mut reader = Reader::new(data);
    let flags = DatagramFlags(reader.u8()?);
    flags.validate()?;
    if flags.is_ack() {
        return Ok(Datagram::Ack(decode_ack_nak(reader.rest(), limits)?));
    }
    if flags.is_nak() {
        return Ok(Datagram::Nak(decode_ack_nak(reader.rest(), limits)?));
    }
    let sequence = reader.u24_le()?;
    let mut frames = Vec::new();
    while !reader.is_empty() {
        if frames.len() >= limits.max_frames_per_datagram {
            return Err(Error::LimitExceeded {
                what: "frames per datagram",
                limit: limits.max_frames_per_datagram,
            });
        }
        frames.push(decode_frame(&mut reader, limits)?);
    }
    Ok(Datagram::Frames(FrameDatagram {
        flags,
        sequence,
        frames,
    }))
}

/// Encodes a frame-set datagram.
pub fn encode_frame_datagram(
    sequence: u32,
    flags: DatagramFlags,
    frames: &[Frame<'_>],
) -> Result<Vec<u8>> {
    if !flags.is_valid() || flags.is_ack() || flags.is_nak() {
        return Err(Error::InvalidDatagramFlags(flags.0));
    }
    if sequence > SEQUENCE_MASK {
        return Err(Error::Malformed("sequence number exceeds 24 bits"));
    }
    let mut writer = Writer::with_capacity(64);
    writer.u8(flags.0).u24_le(sequence);
    for frame in frames {
        frame.encode(&mut writer)?;
    }
    Ok(writer.into_inner())
}

/// Encodes an ACK datagram for `records`.
pub fn encode_ack(records: &[AckRecord]) -> Result<Vec<u8>> {
    AckNak::new(records.to_vec()).encode(DatagramFlags::ACK)
}

/// Encodes a NAK datagram for `records`.
pub fn encode_nak(records: &[AckRecord]) -> Result<Vec<u8>> {
    AckNak::new(records.to_vec()).encode(DatagramFlags::NAK)
}

/// Coalesces ascending sequence numbers into single records and ranges.
pub fn coalesce_records(sequences: &[u32]) -> Vec<AckRecord> {
    let mut records = Vec::new();
    let mut index = 0;
    while index < sequences.len() {
        let start = sequences[index];
        let mut end = start;
        while index + 1 < sequences.len()
            && sequences[index + 1] == (end.wrapping_add(1) & SEQUENCE_MASK)
        {
            index += 1;
            end = sequences[index];
        }
        if start == end {
            records.push(AckRecord::Single(start));
        } else {
            records.push(AckRecord::Range {
                min: start,
                max: end,
            });
        }
        index += 1;
    }
    records
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Limits = Limits::DEFAULT;

    fn hex(text: &str) -> Vec<u8> {
        text.split_whitespace()
            .map(|byte| u8::from_str_radix(byte, 16).unwrap())
            .collect()
    }

    #[test]
    fn v10_ack_and_nak() {
        let ack = hex("C0 00 01 01 0A 00 00");
        match decode_datagram(&ack, &LIMITS).unwrap() {
            Datagram::Ack(records) => {
                assert_eq!(records.records(), &[AckRecord::Single(10)]);
                assert_eq!(records.encode(DatagramFlags::ACK).unwrap(), ack);
            }
            other => panic!("unexpected datagram: {other:?}"),
        }

        let ack_range = hex("C0 00 01 00 01 00 00 03 00 00");
        match decode_datagram(&ack_range, &LIMITS).unwrap() {
            Datagram::Ack(records) => {
                assert_eq!(records.records(), &[AckRecord::Range { min: 1, max: 3 }])
            }
            other => panic!("unexpected datagram: {other:?}"),
        }

        let nak = hex("A0 00 01 01 0B 00 00");
        match decode_datagram(&nak, &LIMITS).unwrap() {
            Datagram::Nak(records) => {
                assert_eq!(records.records(), &[AckRecord::Single(11)]);
                assert_eq!(records.encode(DatagramFlags::NAK).unwrap(), nak);
            }
            other => panic!("unexpected datagram: {other:?}"),
        }
    }

    #[test]
    fn ack_with_packet_pair_bit_is_accepted() {
        let mut bytes = hex("D0 00 01 01 0A 00 00");
        match decode_datagram(&bytes, &LIMITS).unwrap() {
            Datagram::Ack(records) => assert_eq!(records.records(), &[AckRecord::Single(10)]),
            other => panic!("unexpected datagram: {other:?}"),
        }
        bytes[0] = 0xE0;
        assert!(decode_datagram(&bytes, &LIMITS).is_err());
    }

    #[test]
    fn v11_frame_set_with_one_reliable_ordered_frame() {
        let bytes = hex("80 0A 00 00 \
             60 00 10 \
             07 00 00 \
             07 00 00 \
             00 \
             83 00");
        match decode_datagram(&bytes, &LIMITS).unwrap() {
            Datagram::Frames(datagram) => {
                assert_eq!(datagram.sequence, 10);
                assert_eq!(datagram.frames.len(), 1);
                let frame = &datagram.frames[0];
                assert_eq!(frame.reliability, Reliability::ReliableOrdered);
                assert!(!frame.split);
                assert_eq!(frame.length_bits, 16);
                assert_eq!(frame.reliable_index, 7);
                assert_eq!(frame.ordering_index, 7);
                assert_eq!(frame.channel, 0);
                assert_eq!(frame.payload, &[0x83, 0x00]);
                assert_eq!(
                    encode_frame_datagram(10, DatagramFlags::FRAME_SET, &datagram.frames).unwrap(),
                    bytes
                );
            }
            other => panic!("unexpected datagram: {other:?}"),
        }
    }

    #[test]
    fn v12_split_fragments() {
        let first = hex("80 02 00 00 \
             70 00 08 \
             00 00 00 \
             00 00 00 \
             00 \
             00 00 00 02 \
             00 01 \
             00 00 00 00 \
             83");
        let second = hex("80 03 00 00 \
             70 00 08 \
             00 00 00 \
             00 00 00 \
             00 \
             00 00 00 02 \
             00 01 \
             00 00 00 01 \
             00");
        let mut fragments = Vec::new();
        for bytes in [&first, &second] {
            match decode_datagram(bytes, &LIMITS).unwrap() {
                Datagram::Frames(datagram) => {
                    let frame = datagram.frames[0];
                    assert!(frame.split);
                    assert_eq!(
                        frame.split_header,
                        Some(SplitHeader {
                            count: 2,
                            id: 1,
                            index: datagram.sequence - 2
                        })
                    );
                    fragments.push(frame.payload.to_vec());
                }
                other => panic!("unexpected datagram: {other:?}"),
            }
        }
        assert_eq!(fragments, vec![vec![0x83], vec![0x00]]);
    }

    #[test]
    fn every_reliability_shape_round_trips() {
        let payload = b"abcd";
        for reliability in [
            Reliability::Unreliable,
            Reliability::UnreliableSequenced,
            Reliability::Reliable,
            Reliability::ReliableOrdered,
            Reliability::ReliableSequenced,
        ] {
            let frame = Frame {
                reliability,
                split: true,
                length_bits: 32,
                reliable_index: 0x1234,
                sequencing_index: 0x2345,
                ordering_index: 0x3456,
                channel: 7,
                split_header: Some(SplitHeader {
                    count: 2,
                    id: 9,
                    index: 1,
                }),
                payload,
            };
            let mut writer = Writer::new();
            frame.encode(&mut writer).unwrap();
            let bytes = writer.into_inner();
            let mut reader = Reader::new(&bytes);
            let decoded = decode_frame(&mut reader, &LIMITS).unwrap();
            let mut expected = frame;
            if !reliability.is_reliable() {
                expected.reliable_index = 0;
            }
            if !reliability.is_sequenced() {
                expected.sequencing_index = 0;
            }
            if !reliability.is_ordered() {
                expected.ordering_index = 0;
                expected.channel = 0;
            }
            assert_eq!(decoded, expected);
            assert!(reader.is_empty());
        }
    }

    #[test]
    fn malformed_flags_and_fields() {
        // Missing valid bit.
        assert!(matches!(
            decode_datagram(&[0x00, 0, 0, 0], &LIMITS),
            Err(Error::InvalidDatagramFlags(0))
        ));
        // ACK and NAK together.
        assert!(decode_datagram(&[0xE0, 0, 0, 0], &LIMITS).is_err());
        // Reserved reliability 5.
        let mut bytes = vec![0x80, 0, 0, 0];
        bytes.extend_from_slice(&[0xA0, 0x00, 0x08]);
        assert_eq!(
            decode_datagram(&bytes, &LIMITS).unwrap_err(),
            Error::InvalidReliability(5)
        );
        // Zero length.
        let mut bytes = vec![0x80, 0, 0, 0];
        bytes.extend_from_slice(&[0x00, 0x00, 0x00]);
        assert!(decode_datagram(&bytes, &LIMITS).is_err());
        // Channel 32.
        let mut bytes = vec![0x80, 0, 0, 0];
        bytes.extend_from_slice(&[0x60, 0x00, 0x08, 7, 0, 0, 7, 0, 0, 32, 0x83]);
        assert_eq!(
            decode_datagram(&bytes, &LIMITS).unwrap_err(),
            Error::InvalidChannel(32)
        );
        // Inverted ACK range.
        assert!(matches!(
            decode_datagram(&hex("C0 00 01 00 05 00 00 03 00 00"), &LIMITS),
            Err(Error::InvalidAckRange { .. })
        ));
        // Bad ACK tag.
        assert_eq!(
            decode_datagram(&hex("C0 00 01 02 0A 00 00"), &LIMITS).unwrap_err(),
            Error::InvalidAckTag(2)
        );
        // Split index out of range.
        let mut bytes = vec![0x80, 0, 0, 0];
        bytes.extend_from_slice(&[
            0x70, 0x00, 0x08, 7, 0, 0, 7, 0, 0, 0, 0, 0, 0, 2, 0, 1, 0, 0, 0, 2, 0x83,
        ]);
        assert!(matches!(
            decode_datagram(&bytes, &LIMITS),
            Err(Error::InvalidSplit { .. })
        ));
    }

    #[test]
    fn coalesce_records_merges_runs() {
        assert_eq!(
            coalesce_records(&[1, 2, 3, 7, 9, 10]),
            vec![
                AckRecord::Range { min: 1, max: 3 },
                AckRecord::Single(7),
                AckRecord::Range { min: 9, max: 10 }
            ]
        );
    }

    #[test]
    fn truncation_at_every_offset_is_an_error() {
        let bytes = hex("80 0A 00 00 60 00 10 07 00 00 07 00 00 00 83 00");
        for cut in 0..bytes.len() {
            match decode_datagram(&bytes[..cut], &LIMITS) {
                Ok(Datagram::Frames(datagram)) if datagram.frames.is_empty() => {
                    // Only headers with no frames are valid shorter prefixes.
                    assert!(cut <= DATAGRAM_HEADER_LEN);
                }
                Ok(_) => panic!("prefix {cut} unexpectedly decoded"),
                Err(_) => {}
            }
        }
    }
}
