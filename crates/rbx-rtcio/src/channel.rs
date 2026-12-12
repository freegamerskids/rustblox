//! The RtcIo reliable-channel header (spec `docs/spec/quic-transport.md` §6.1).
//!
//! Every reliable channel is a QUIC bidirectional stream whose first seven
//! bytes are:
//!
//! ```text
//! byte 0     : 0x06        channel-header magic
//! byte 1     : 0x01        channel-header version
//! byte 2     : app         application id (0..=8 accepted by the parser)
//! bytes 3..6 : u32 BE      channel id
//! ```
//!
//! The channel payload follows immediately. The magic is a runtime constant
//! initialised to `6` in the pinned client; the layout is behaviourally known
//! but not yet observed on a live channel, so §6.1 labels it MED confidence.

/// Channel-header magic byte.
pub const CHANNEL_HEADER_MAGIC: u8 = 0x06;

/// Channel-header version byte.
pub const CHANNEL_HEADER_VERSION: u8 = 0x01;

/// Length of the channel header in bytes.
pub const CHANNEL_HEADER_LEN: usize = 7;

/// Identifies an RtcIo application channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChannelHeader {
    /// Application id (spec §6.2); the edge parser accepts `0..=8`.
    pub app: u8,
    /// Channel id within the application.
    pub channel: u32,
}

impl ChannelHeader {
    /// Build a header for `app`/`channel`.
    pub const fn new(app: u8, channel: u32) -> Self {
        Self { app, channel }
    }

    /// Encode the seven header bytes.
    pub const fn encode(self) -> [u8; CHANNEL_HEADER_LEN] {
        let [c0, c1, c2, c3] = self.channel.to_be_bytes();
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
    /// magic does not match or when the version is not
    /// [`CHANNEL_HEADER_VERSION`]. The application id is not validated here;
    /// the edge's parser is the authority on which ids it accepts.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        Self::decode_prefix(bytes).map(|(header, _)| header)
    }

    /// Decode a header and return the payload that follows it.
    ///
    /// Returns [`None`] under the same conditions as [`ChannelHeader::decode`].
    pub fn decode_prefix(bytes: &[u8]) -> Option<(Self, &[u8])> {
        let header = bytes.get(..CHANNEL_HEADER_LEN)?;
        if header[0] != CHANNEL_HEADER_MAGIC || header[1] != CHANNEL_HEADER_VERSION {
            return None;
        }
        let channel = u32::from_be_bytes([header[3], header[4], header[5], header[6]]);
        Some((Self::new(header[2], channel), &bytes[CHANNEL_HEADER_LEN..]))
    }
}

#[cfg(test)]
mod tests {
    use super::{CHANNEL_HEADER_LEN, CHANNEL_HEADER_MAGIC, CHANNEL_HEADER_VERSION, ChannelHeader};

    #[test]
    fn header_round_trip() {
        let header = ChannelHeader::new(3, 0xdead_beef);
        let encoded = header.encode();
        assert_eq!(encoded.len(), CHANNEL_HEADER_LEN);
        assert_eq!(encoded[0], CHANNEL_HEADER_MAGIC);
        assert_eq!(encoded[1], CHANNEL_HEADER_VERSION);
        assert_eq!(encoded[2], 3);
        assert_eq!(&encoded[3..], &[0xde, 0xad, 0xbe, 0xef]);
        assert_eq!(ChannelHeader::decode(&encoded), Some(header));
        let framed = [encoded.as_slice(), b"payload"].concat();
        let (decoded, rest) = ChannelHeader::decode_prefix(&framed).expect("header plus payload");
        assert_eq!(decoded, header);
        assert_eq!(rest, b"payload");
    }

    #[test]
    fn header_rejects_bad_input() {
        let good = ChannelHeader::new(0, 0xffff_ffff).encode();
        assert_eq!(
            ChannelHeader::decode(&good).map(|h| h.channel),
            Some(0xffff_ffff)
        );
        assert_eq!(ChannelHeader::decode(&good[..6]), None);
        let mut wrong_magic = good;
        wrong_magic[0] = 0x07;
        assert_eq!(ChannelHeader::decode(&wrong_magic), None);
        let mut wrong_version = good;
        wrong_version[1] = 0x02;
        assert_eq!(ChannelHeader::decode(&wrong_version), None);
        assert_eq!(ChannelHeader::decode_prefix(b""), None);
    }
}
