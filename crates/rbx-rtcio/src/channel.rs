//! RtcIo application layer framing: the reliable-channel header, the
//! stream message size prefix and the control-channel messages.
//!
//! Behaviour follows `docs/spec/rtcio-app.md`:
//!
//! - §3: every reliable channel stream starts with seven header bytes
//!   (`06 01 <app> <channelId u32be>`); the control channel's wire id is
//!   `0x6374726c` ("ctrl") and both directions normalise it to slot `0x20`;
//! - §4: every message on a reliable channel is a big-endian size prefix
//!   (1, 2, 4 or 8 bytes, selected by the top two bits of the first byte)
//!   followed by the payload;
//! - §5: the control channel carries channel-open messages and an
//!   `01 08 <u32> <u32>` message whose semantics are still open.

use crate::channel::ControlMessage::{AppControl, OpenReliable, OpenUnreliable};

/// Channel-header magic byte (rtcio-app.md §3).
pub const CHANNEL_HEADER_MAGIC: u8 = 0x06;

/// Channel-header version byte (rtcio-app.md §3).
pub const CHANNEL_HEADER_VERSION: u8 = 0x01;

/// Length of the reliable-channel header in bytes (rtcio-app.md §3).
pub const CHANNEL_HEADER_LEN: usize = 7;

/// Control-channel id on the wire: ASCII `ctrl`, big-endian (rtcio-app.md §3).
pub const CONTROL_CHANNEL_ID: u32 = 0x6374_726c;

/// Internal control-channel slot both directions normalise to
/// (rtcio-app.md §3).
pub const CONTROL_CHANNEL_SLOT: u32 = 0x20;

/// Application id of `RbxTransport_Control` (rtcio-app.md §6).
pub const APP_CONTROL: u8 = 0;

/// Application id of `RbxTransport_Reserved1`; rejected by channel open.
pub const APP_RESERVED1: u8 = 1;

/// Application id of `RbxTransport_Reserved2`; rejected by channel open.
pub const APP_RESERVED2: u8 = 2;

/// Application id of `RbxTransport_Reserved3`; rejected by channel open.
pub const APP_RESERVED3: u8 = 3;

/// Application id of `Replication`, which carries the game packets
/// (rtcio-app.md §6, §8).
pub const APP_REPLICATION: u8 = 4;

/// Application id of `Security`.
pub const APP_SECURITY: u8 = 5;

/// Application id of `DummyService`.
pub const APP_DUMMY_SERVICE: u8 = 6;

/// Application id of `StudioRemoteDebug`.
pub const APP_STUDIO_REMOTE_DEBUG: u8 = 7;

/// Application id of `TeamTestCoordinator`.
pub const APP_TEAM_TEST_COORDINATOR: u8 = 8;

/// Largest application id the edge parser accepts (rtcio-app.md §6).
pub const APP_MAX: u8 = APP_TEAM_TEST_COORDINATOR;

/// Largest length the eight-byte size prefix can represent, `2^62 - 1`
/// (rtcio-app.md §4).
pub const MAX_MESSAGE_LEN: u64 = (1 << 62) - 1;

/// Map a control-channel wire id to the internal control slot.
///
/// Both `0x6374726c` ("ctrl") and `0x20` name the control channel; every other
/// value is returned unchanged (rtcio-app.md §3).
pub const fn normalize_channel(channel: u32) -> u32 {
    if channel == CONTROL_CHANNEL_ID || channel == CONTROL_CHANNEL_SLOT {
        CONTROL_CHANNEL_SLOT
    } else {
        channel
    }
}

/// Identifies an RtcIo application channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChannelHeader {
    /// Application id (rtcio-app.md §6); see the `APP_*` constants.
    pub app: u8,
    /// Channel id, normalised to [`CONTROL_CHANNEL_SLOT`] for the control
    /// channel.
    pub channel: u32,
}

impl ChannelHeader {
    /// Build a header for `app`/`channel`, normalising either control-channel
    /// id to [`CONTROL_CHANNEL_SLOT`].
    pub const fn new(app: u8, channel: u32) -> Self {
        Self {
            app,
            channel: normalize_channel(channel),
        }
    }

    /// Channel id to put on the wire: the control slot is sent as
    /// [`CONTROL_CHANNEL_ID`] ("ctrl"), everything else unchanged.
    pub const fn wire_channel(self) -> u32 {
        if self.channel == CONTROL_CHANNEL_SLOT {
            CONTROL_CHANNEL_ID
        } else {
            self.channel
        }
    }

    /// Encode the seven header bytes.
    pub const fn encode(self) -> [u8; CHANNEL_HEADER_LEN] {
        let [c0, c1, c2, c3] = self.wire_channel().to_be_bytes();
        [
            CHANNEL_HEADER_MAGIC,
            CHANNEL_HEADER_VERSION,
            self.app,
            c0,
            c1,
            c2,
            c3,
        ]
    }

    /// Decode a complete header from the first seven bytes of `bytes`.
    ///
    /// Returns [`None`] when fewer than seven bytes are available, when the
    /// magic or version does not match, or when the application id exceeds
    /// [`APP_MAX`]. The control wire id is normalised to
    /// [`CONTROL_CHANNEL_SLOT`].
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        Self::decode_prefix(bytes).map(|(header, _)| header)
    }

    /// Decode a header and return the payload that follows it.
    ///
    /// Returns [`None`] under the same conditions as [`ChannelHeader::decode`].
    pub fn decode_prefix(bytes: &[u8]) -> Option<(Self, &[u8])> {
        let header = bytes.get(..CHANNEL_HEADER_LEN)?;
        if header[0] != CHANNEL_HEADER_MAGIC
            || header[1] != CHANNEL_HEADER_VERSION
            || header[2] > APP_MAX
        {
            return None;
        }
        let wire = u32::from_be_bytes([header[3], header[4], header[5], header[6]]);
        Some((Self::new(header[2], wire), &bytes[CHANNEL_HEADER_LEN..]))
    }
}

/// Encode a message payload length as the shortest size prefix
/// (rtcio-app.md §4).
///
/// `payload_len` must be at most [`MAX_MESSAGE_LEN`]; larger values cannot be
/// represented by the eight-byte form.
pub fn write_length(payload_len: usize, out: &mut Vec<u8>) {
    debug_assert!(payload_len as u64 <= MAX_MESSAGE_LEN);
    if payload_len < 64 {
        out.push(payload_len as u8);
    } else if payload_len < 16_384 {
        out.push(0x40 | (payload_len >> 8) as u8);
        out.push(payload_len as u8);
    } else if payload_len < (1 << 30) {
        out.extend_from_slice(&[
            0x80 | (payload_len >> 24) as u8,
            (payload_len >> 16) as u8,
            (payload_len >> 8) as u8,
            payload_len as u8,
        ]);
    } else {
        let len = payload_len as u64;
        out.push(0xc0 | ((len >> 56) as u8 & 0x3f));
        for shift in [48, 40, 32, 24, 16, 8, 0] {
            out.push((len >> shift) as u8);
        }
    }
}

/// Decode a size prefix from the front of `bytes`.
///
/// Returns `(prefix length, payload length)` once enough bytes are present.
/// All four widths of rtcio-app.md §4 are accepted. Returns [`None`] when the
/// prefix is incomplete or when the declared length does not fit in
/// [`usize`].
pub fn decode_length(bytes: &[u8]) -> Option<(usize, usize)> {
    let first = *bytes.first()?;
    let payload_len = match first >> 6 {
        0 => u64::from(first & 0x3f),
        1 => (u64::from(first & 0x3f) << 8) | u64::from(*bytes.get(1)?),
        2 => {
            let tail = bytes.get(1..4)?;
            (u64::from(first & 0x3f) << 24)
                | (u64::from(tail[0]) << 16)
                | (u64::from(tail[1]) << 8)
                | u64::from(tail[2])
        }
        _ => {
            let tail = bytes.get(1..8)?;
            let mut value = u64::from(first & 0x3f);
            for byte in tail {
                value = (value << 8) | u64::from(*byte);
            }
            value
        }
    };
    Some((prefix_len(first), usize::try_from(payload_len).ok()?))
}

/// Write one length-prefixed message (rtcio-app.md §4).
pub fn write_message(payload: &[u8], out: &mut Vec<u8>) {
    write_length(payload.len(), out);
    out.extend_from_slice(payload);
}

/// Read one complete length-prefixed message from the front of `bytes`.
///
/// Returns the payload (without the prefix) and the number of bytes consumed,
/// or [`None`] when the buffer does not yet hold the whole message.
pub fn read_message(bytes: &[u8]) -> Option<(&[u8], usize)> {
    let (prefix_len, payload_len) = decode_length(bytes)?;
    let end = prefix_len.checked_add(payload_len)?;
    if bytes.len() < end {
        return None;
    }
    Some((&bytes[prefix_len..end], end))
}

fn prefix_len(first: u8) -> usize {
    match first >> 6 {
        0 => 1,
        1 => 2,
        2 => 4,
        _ => 8,
    }
}

/// Default cap on one framed message held by [`MessageFramer`], in bytes.
///
/// The protocol can declare up to [`MAX_MESSAGE_LEN`]. A transport should not
/// buffer an unbounded declared message, and the RakNet packets the game
/// carries are far below this bound; larger messages are refused.
pub const DEFAULT_MAX_FRAMED_MESSAGE: usize = 16 * 1024 * 1024;

/// Incremental reader for the length-prefixed messages of a reliable stream
/// (rtcio-app.md §4).
///
/// Push bytes as QUIC delivers them and drain complete messages; a message
/// split across reads stays buffered until the rest arrives. A single
/// length-prefixed message larger than the configured cap is refused
/// (see [`MessageFramer::overflowed`]).
#[derive(Debug)]
pub struct MessageFramer {
    buffer: Vec<u8>,
    start: usize,
    max: usize,
}

impl MessageFramer {
    /// Create a framer with [`DEFAULT_MAX_FRAMED_MESSAGE`].
    pub fn new() -> Self {
        Self::with_max_message(DEFAULT_MAX_FRAMED_MESSAGE)
    }

    /// Create a framer that refuses any single message larger than `max`
    /// bytes (prefix included).
    pub fn with_max_message(max: usize) -> Self {
        Self {
            buffer: Vec::new(),
            start: 0,
            max,
        }
    }

    /// Append bytes read from the stream.
    pub fn push(&mut self, bytes: &[u8]) {
        if self.start == self.buffer.len() {
            self.buffer.clear();
            self.start = 0;
        } else if self.start >= 64 * 1024 {
            self.buffer.drain(..self.start);
            self.start = 0;
        }
        self.buffer.extend_from_slice(bytes);
    }

    /// Return the next complete message payload, advancing past it.
    ///
    /// Returns [`None`] when the current message is incomplete or larger than
    /// the configured cap; see [`MessageFramer::overflowed`] to tell those
    /// cases apart.
    pub fn next_message(&mut self) -> Option<&[u8]> {
        let pending = &self.buffer[self.start..];
        let (prefix_len, payload_len) = decode_length(pending)?;
        let total = prefix_len.checked_add(payload_len)?;
        if total > self.max || pending.len() < total {
            return None;
        }
        let payload_start = self.start + prefix_len;
        let end = self.start + total;
        self.start = end;
        Some(&self.buffer[payload_start..end])
    }

    /// Whether the buffered data declares a message above the configured cap,
    /// or starts with a length prefix that cannot be decoded.
    pub fn overflowed(&self) -> bool {
        let pending = &self.buffer[self.start..];
        match decode_length(pending) {
            Some((prefix_len, payload_len)) => prefix_len.saturating_add(payload_len) > self.max,
            None => pending.len() >= 8,
        }
    }

    /// Number of buffered bytes that [`MessageFramer::next_message`] has not
    /// returned.
    pub fn buffered_len(&self) -> usize {
        self.buffer.len() - self.start
    }
}

impl Default for MessageFramer {
    fn default() -> Self {
        Self::new()
    }
}

/// A control-channel message (rtcio-app.md §5).
///
/// The payload of [`ControlMessage::encode`] is sent on the control channel
/// through [`ReliableChannel::send`](crate::ReliableChannel::send), which adds
/// the stream size prefix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlMessage {
    /// `01 <app u8> <channelId u32be>`: open a reliable channel.
    OpenReliable {
        /// Application that will own the channel.
        app: u8,
        /// Channel id requested by the opener.
        channel: u32,
    },
    /// `02 <app u8> <channelId u32be> <wireId u32be>`: open an unreliable
    /// channel and register its datagram id.
    OpenUnreliable {
        /// Application that will own the channel.
        app: u8,
        /// Channel id requested by the opener.
        channel: u32,
        /// Datagram wire id, unique per application.
        wire_id: u32,
    },
    /// `01 08 <u32> <u32>`: an acknowledgement/control message whose exact
    /// semantics are OPEN (rtcio-app.md §5, §15).
    AppControl {
        /// First big-endian `u32`.
        first: u32,
        /// Second big-endian `u32`.
        second: u32,
    },
}

impl ControlMessage {
    /// Encode the control payload (without the stream size prefix).
    pub fn encode(self) -> Vec<u8> {
        let mut out = Vec::with_capacity(10);
        match self {
            OpenReliable { app, channel } => {
                out.push(0x01);
                out.push(app);
                out.extend_from_slice(&channel.to_be_bytes());
            }
            OpenUnreliable {
                app,
                channel,
                wire_id,
            } => {
                out.push(0x02);
                out.push(app);
                out.extend_from_slice(&channel.to_be_bytes());
                out.extend_from_slice(&wire_id.to_be_bytes());
            }
            AppControl { first, second } => {
                out.extend_from_slice(&[0x01, 0x08]);
                out.extend_from_slice(&first.to_be_bytes());
                out.extend_from_slice(&second.to_be_bytes());
            }
        }
        out
    }

    /// Decode a control payload.
    ///
    /// Returns [`None`] for an unknown tag, a wrong length or an open message
    /// naming an application above [`APP_MAX`].
    pub fn decode(payload: &[u8]) -> Option<Self> {
        if payload.len() == 6 && payload[0] == 0x01 && payload[1] <= APP_MAX {
            return Some(OpenReliable {
                app: payload[1],
                channel: u32::from_be_bytes([payload[2], payload[3], payload[4], payload[5]]),
            });
        }
        if payload.len() == 10 && payload[0] == 0x02 && payload[1] <= APP_MAX {
            return Some(OpenUnreliable {
                app: payload[1],
                channel: u32::from_be_bytes([payload[2], payload[3], payload[4], payload[5]]),
                wire_id: u32::from_be_bytes([payload[6], payload[7], payload[8], payload[9]]),
            });
        }
        if payload.len() == 10 && payload[0] == 0x01 && payload[1] == 0x08 {
            return Some(AppControl {
                first: u32::from_be_bytes([payload[2], payload[3], payload[4], payload[5]]),
                second: u32::from_be_bytes([payload[6], payload[7], payload[8], payload[9]]),
            });
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{
        APP_CONTROL, APP_MAX, APP_REPLICATION, CHANNEL_HEADER_LEN, CHANNEL_HEADER_MAGIC,
        CHANNEL_HEADER_VERSION, CONTROL_CHANNEL_ID, CONTROL_CHANNEL_SLOT, ChannelHeader,
        ControlMessage, MAX_MESSAGE_LEN, MessageFramer, decode_length, read_message, write_length,
        write_message,
    };

    #[test]
    fn header_round_trip() {
        let header = ChannelHeader::new(APP_REPLICATION, 0xdead_beef);
        let encoded = header.encode();
        assert_eq!(encoded.len(), CHANNEL_HEADER_LEN);
        assert_eq!(encoded[0], CHANNEL_HEADER_MAGIC);
        assert_eq!(encoded[1], CHANNEL_HEADER_VERSION);
        assert_eq!(encoded[2], APP_REPLICATION);
        assert_eq!(&encoded[3..], &[0xde, 0xad, 0xbe, 0xef]);
        assert_eq!(ChannelHeader::decode(&encoded), Some(header));
        let framed = [encoded.as_slice(), b"payload"].concat();
        let (decoded, rest) = ChannelHeader::decode_prefix(&framed).expect("header plus payload");
        assert_eq!(decoded, header);
        assert_eq!(rest, b"payload");
    }

    #[test]
    fn control_channel_normalises_to_slot_0x20() {
        let control = ChannelHeader::new(APP_REPLICATION, CONTROL_CHANNEL_ID);
        assert_eq!(control.channel, CONTROL_CHANNEL_SLOT);
        // Worked example in rtcio-app.md §11: "ctrl" goes on the wire.
        assert_eq!(control.encode(), [0x06, 0x01, 0x04, 0x63, 0x74, 0x72, 0x6c]);
        assert_eq!(
            ChannelHeader::new(APP_REPLICATION, CONTROL_CHANNEL_SLOT).encode(),
            control.encode()
        );
        let wire_slot = [0x06, 0x01, 0x04, 0x00, 0x00, 0x00, 0x20];
        assert_eq!(
            ChannelHeader::decode(&wire_slot).map(|header| header.channel),
            Some(CONTROL_CHANNEL_SLOT)
        );
        let wire_ctrl = [0x06, 0x01, 0x04, 0x63, 0x74, 0x72, 0x6c];
        assert_eq!(
            ChannelHeader::decode(&wire_ctrl).map(|header| header.channel),
            Some(CONTROL_CHANNEL_SLOT)
        );
    }

    #[test]
    fn header_rejects_bad_input() {
        let good = ChannelHeader::new(APP_CONTROL, 0xffff_ffff).encode();
        assert_eq!(
            ChannelHeader::decode(&good).map(|header| header.channel),
            Some(0xffff_ffff)
        );
        assert_eq!(ChannelHeader::decode(&good[..6]), None);
        let mut wrong_magic = good;
        wrong_magic[0] = 0x07;
        assert_eq!(ChannelHeader::decode(&wrong_magic), None);
        let mut wrong_version = good;
        wrong_version[1] = 0x02;
        assert_eq!(ChannelHeader::decode(&wrong_version), None);
        let mut unknown_app = good;
        unknown_app[2] = APP_MAX + 1;
        assert_eq!(ChannelHeader::decode(&unknown_app), None);
        assert_eq!(ChannelHeader::decode_prefix(b""), None);
    }

    #[test]
    fn length_prefix_uses_the_smallest_form() {
        let cases: &[(usize, &[u8])] = &[
            (0, &[0x00]),
            (63, &[0x3f]),
            (64, &[0x40, 0x40]),
            (16_383, &[0x7f, 0xff]),
            (16_384, &[0x80, 0x00, 0x40, 0x00]),
            ((1 << 30) - 1, &[0xbf, 0xff, 0xff, 0xff]),
            (1 << 30, &[0xc0, 0x00, 0x00, 0x00, 0x40, 0x00, 0x00, 0x00]),
            (
                MAX_MESSAGE_LEN as usize,
                &[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
            ),
        ];
        for &(len, expected) in cases {
            let mut encoded = Vec::new();
            write_length(len, &mut encoded);
            assert_eq!(encoded, expected, "length {len}");
            assert_eq!(
                decode_length(&encoded),
                Some((expected.len(), len)),
                "length {len}"
            );
        }
        // Every prefix width decodes, even when a shorter form would do.
        assert_eq!(decode_length(&[0x40, 0x05]), Some((2, 5)));
        assert_eq!(decode_length(&[0x80, 0x00, 0x00, 0x05]), Some((4, 5)));
        assert_eq!(decode_length(&[0xc0, 0, 0, 0, 0, 0, 0, 5]), Some((8, 5)));
        // Incomplete prefixes.
        assert_eq!(decode_length(b""), None);
        assert_eq!(decode_length(&[0x40]), None);
        assert_eq!(decode_length(&[0x80, 0, 0]), None);
        assert_eq!(decode_length(&[0xc0, 0, 0, 0, 0, 0, 0]), None);
    }

    #[test]
    fn messages_round_trip_and_report_consumption() {
        let payloads: [&[u8]; 4] = [b"", b"hello", &[0xaa; 63], &[0xbb; 64]];
        let mut framed = Vec::new();
        for payload in payloads {
            write_message(payload, &mut framed);
        }
        let mut rest = framed.as_slice();
        for payload in payloads {
            let (decoded, consumed) = read_message(rest).expect("complete message");
            assert_eq!(decoded, payload);
            rest = &rest[consumed..];
        }
        assert!(rest.is_empty());

        let mut partial = Vec::new();
        write_message(&[0xcc; 16384], &mut partial);
        assert_eq!(read_message(&partial[..3]), None, "prefix incomplete");
        assert_eq!(read_message(&partial[..1000]), None, "payload incomplete");
        assert_eq!(
            read_message(&partial).map(|(payload, consumed)| (payload.len(), consumed)),
            Some((16_384, 16_388))
        );

        // A trailing message does not hide the first one.
        let mut two = Vec::new();
        write_message(b"one", &mut two);
        write_message(b"two", &mut two);
        let (first, consumed) = read_message(&two).expect("first message");
        assert_eq!((first, consumed), (b"one".as_slice(), 4));
    }

    #[test]
    fn control_messages_round_trip() {
        let messages = [
            ControlMessage::OpenReliable {
                app: APP_REPLICATION,
                channel: 0,
            },
            ControlMessage::OpenUnreliable {
                app: APP_REPLICATION,
                channel: 7,
                wire_id: 0xdead_beef,
            },
            ControlMessage::AppControl {
                first: 1,
                second: 2,
            },
        ];
        for message in messages {
            assert_eq!(ControlMessage::decode(&message.encode()), Some(message));
        }

        // Worked example in rtcio-app.md §11: size prefix 06 then 01 04 00000000.
        let mut framed = Vec::new();
        write_message(
            &ControlMessage::OpenReliable {
                app: APP_REPLICATION,
                channel: 0,
            }
            .encode(),
            &mut framed,
        );
        assert_eq!(framed, [0x06, 0x01, 0x04, 0x00, 0x00, 0x00, 0x00]);

        assert_eq!(
            ControlMessage::decode(&[0x01, 0x02, 0, 0, 0, 1]),
            Some(ControlMessage::OpenReliable { app: 2, channel: 1 })
        );
        assert_eq!(
            ControlMessage::decode(&[0x02, 0x09, 0, 0, 0, 1, 0, 0, 0, 2]),
            None
        );
        assert_eq!(ControlMessage::decode(&[0x01, 0x04, 0, 0, 0]), None);
        assert_eq!(ControlMessage::decode(&[0x03, 0x04, 0, 0, 0, 0]), None);
        assert_eq!(ControlMessage::decode(b""), None);
    }

    #[test]
    fn framer_drains_complete_messages_and_keeps_the_partial_tail() {
        let mut framed = Vec::new();
        write_message(b"one", &mut framed);
        write_message(&[0xbb; 64], &mut framed);

        let mut framer = MessageFramer::new();
        framer.push(&framed[..5]);
        assert_eq!(framer.next_message(), Some(b"one".as_slice()));
        assert_eq!(framer.next_message(), None);
        assert_eq!(framer.buffered_len(), 1);

        framer.push(&framed[5..]);
        assert_eq!(framer.next_message().map(<[u8]>::len), Some(64));
        assert_eq!(framer.next_message(), None);
        assert_eq!(framer.buffered_len(), 0);
        assert!(!framer.overflowed());
    }

    #[test]
    fn framer_refuses_an_oversized_declared_message() {
        let mut framed = Vec::new();
        write_message(&[0xcc; 5], &mut framed);
        let mut framer = MessageFramer::with_max_message(4);
        framer.push(&framed);
        assert_eq!(framer.next_message(), None);
        assert!(framer.overflowed());
    }
}
