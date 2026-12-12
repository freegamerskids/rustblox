//! The RUPP datagram envelope the live edge puts around RakNet traffic.
//!
//! A game server behind Roblox's UDMUX edge is reached through a public relay
//! address, not the private `MachineAddress`. Every UDP datagram to and from
//! that relay is prefixed with a small type/length/value header; the relay
//! uses the header's join token and routing record to pick the game server,
//! and drops a datagram that lacks either.
//!
//! This module implements only the framing and a [`Transport`] wrapper. It
//! does not authenticate, encrypt or seal anything: the token is opaque bytes
//! supplied by the game-join response, and the payload is the RakNet datagram
//! `rbx-raknet` produced.
//!
//! # Wire shape (MED)
//!
//! ```text
//! 01 00                      header version and marker
//! u16be header_len           bytes of TLVs that follow
//! TLV*                        tag u8, length u8, value[length]
//! payload                     the inner datagram
//! ```
//!
//! The two TLVs observed in live join metadata are:
//!
//! - tag `0x01`, length `0x11`: one version byte (`1`) and the 16-byte join
//!   token (`TokenValue` for RakNet, `NetStackTokenValue` for RbxTransport).
//!   A later server-assigned value uses version `2` with the same 16-byte
//!   shape.
//! - tag `0x02`, length `6`: the inner server endpoint, four IPv4 bytes and a
//!   `u16be` port. The game-join response calls this pair
//!   `MachineAddress`/`ServerPort`.
//!
//! A received tag `0x02` is a rolling per-window tag the edge expects reflected
//! in later outbound headers. Before the first reply, the join-time endpoint
//! record fills the same slot.
//!
//! The exact TLV set beyond those two is OPEN; unknown tags are preserved in
//! [`RuppHeader::extra`] so a reply can be echoed without interpreting it.

use crate::roblox::error::TransportError;
use crate::roblox::transport::{ReceivedDatagram, Transport};
use rbx_raknet::Address;
use rbx_raknet::MAGIC;
use rbx_raknet::offline::ID_OCR1;

/// The header's first two bytes.
pub const RUPP_MARKER: [u8; 2] = [0x01, 0x00];

/// The join-token TLV tag.
pub const TAG_TOKEN: u8 = 0x01;
/// The endpoint/tag TLV.
pub const TAG_ENDPOINT: u8 = 0x02;
/// The observed token TLV value length: a version byte plus 16 token bytes.
pub const TOKEN_VALUE_LEN: u8 = 0x11;
/// The observed endpoint value length: four IPv4 bytes and a big-endian port.
pub const ENDPOINT_VALUE_LEN: u8 = 0x06;

/// The largest header accepted, in bytes including the four-byte prefix.
pub const MAX_HEADER_BYTES: usize = 512;

/// The RUPP opt-in byte the current client writes as the first `OCR1` padding
/// byte, directly after the protocol version.
///
/// The server's offline handler reads this byte and, when it is `1`, marks the
/// connection as wanting RUPP headers on its replies; without it the edge
/// answers with a bare RakNet datagram. The 0.750 client's `OCR1` builder
/// writes `0x7B ‖ magic ‖ 5 ‖ 1` and logs
/// `Client opt in to receiving Rupp headers`.
pub const OCR1_OPT_IN: u8 = 1;

/// A RUPP framing error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuppError {
    /// The datagram does not begin with [`RUPP_MARKER`].
    NotRupp,
    /// The datagram is shorter than its own header.
    Truncated {
        /// The declared header length.
        declared: usize,
        /// The datagram length.
        available: usize,
    },
    /// A TLV's length runs past the header.
    BadTlv {
        /// Offset inside the TLV list.
        offset: usize,
        /// The TLV tag.
        tag: u8,
        /// The TLV's declared length.
        length: usize,
    },
    /// The header is larger than [`MAX_HEADER_BYTES`].
    TooLarge {
        /// The declared length.
        length: usize,
    },
    /// The token TLV is missing or not a single version byte plus 16 bytes.
    BadToken,
}

impl std::fmt::Display for RuppError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotRupp => formatter.write_str("not a RUPP datagram"),
            Self::Truncated {
                declared,
                available,
            } => {
                write!(
                    formatter,
                    "RUPP header needs {declared} bytes, datagram has {available}"
                )
            }
            Self::BadTlv {
                offset,
                tag,
                length,
            } => write!(
                formatter,
                "RUPP TLV {tag:#04x} at offset {offset} declares {length} bytes past the header"
            ),
            Self::TooLarge { length } => {
                write!(
                    formatter,
                    "RUPP header length {length} exceeds the {MAX_HEADER_BYTES}-byte cap"
                )
            }
            Self::BadToken => formatter.write_str("RUPP token TLV is malformed"),
        }
    }
}

impl std::error::Error for RuppError {}

/// The parsed header that precedes one datagram.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RuppHeader {
    /// Token version (`1` join, `2` rotated).
    pub token_version: u8,
    /// The 16-byte opaque token; zero when the header has none.
    pub token: [u8; 16],
    /// The endpoint/tag record: four IPv4 bytes and a `u16be` port.
    pub endpoint: Option<[u8; 6]>,
    /// TLVs this implementation does not interpret, in arrival order.
    pub extra: Vec<(u8, Vec<u8>)>,
}

impl RuppHeader {
    /// Builds the phase-1 header for a join-time token and server endpoint.
    pub fn phase1(token: &[u8; 16], endpoint: [u8; 6]) -> Self {
        Self {
            token_version: 1,
            token: *token,
            endpoint: Some(endpoint),
            extra: Vec::new(),
        }
    }

    /// Builds a header for the token alone.
    pub fn token_only(token: &[u8; 16]) -> Self {
        Self {
            token_version: 1,
            token: *token,
            endpoint: None,
            extra: Vec::new(),
        }
    }

    /// The endpoint value for an IPv4 address and port.
    pub fn endpoint_value(address: [u8; 4], port: u16) -> [u8; 6] {
        let [a, b, c, d] = address;
        let [hi, lo] = port.to_be_bytes();
        [a, b, c, d, hi, lo]
    }

    /// Encodes the header, without the payload.
    pub fn encode(&self) -> Vec<u8> {
        let mut body = Vec::with_capacity(32);
        body.push(TAG_TOKEN);
        body.push(TOKEN_VALUE_LEN);
        body.push(self.token_version);
        body.extend_from_slice(&self.token);
        if let Some(endpoint) = self.endpoint {
            body.push(TAG_ENDPOINT);
            body.push(ENDPOINT_VALUE_LEN);
            body.extend_from_slice(&endpoint);
        }
        for (tag, value) in &self.extra {
            if matches!(*tag, TAG_TOKEN | TAG_ENDPOINT) || value.len() > u8::MAX as usize {
                continue;
            }
            body.push(*tag);
            body.push(value.len() as u8);
            body.extend_from_slice(value);
        }
        // The length field counts the whole header, including the four-byte
        // marker and the length itself. Observed live: a header with a
        // 19-byte token TLV and an 8-byte endpoint TLV declares 31.
        let mut out = Vec::with_capacity(4 + body.len());
        out.extend_from_slice(&RUPP_MARKER);
        out.extend_from_slice(&((body.len() + 4) as u16).to_be_bytes());
        out.extend_from_slice(&body);
        out
    }

    /// Splits one datagram into its header and payload.
    ///
    /// The header is optional for a rustblox-to-rustblox peer, so callers that
    /// can see either form should try this and fall back to the whole datagram.
    pub fn decode(datagram: &[u8]) -> Result<(Self, &[u8]), RuppError> {
        if datagram.len() < 4 || datagram[..2] != RUPP_MARKER {
            return Err(RuppError::NotRupp);
        }
        let declared = u16::from_be_bytes([datagram[2], datagram[3]]) as usize;
        if declared > MAX_HEADER_BYTES {
            return Err(RuppError::TooLarge { length: declared });
        }
        if declared < 4 {
            return Err(RuppError::Truncated {
                declared,
                available: datagram.len(),
            });
        }
        let end = declared;
        let tlv_len = end - 4;
        if end > datagram.len() {
            return Err(RuppError::Truncated {
                declared: end,
                available: datagram.len(),
            });
        }
        let mut header = Self::default();
        let mut found_token = false;
        let mut offset = 0usize;
        while offset < tlv_len {
            if offset + 2 > tlv_len {
                return Err(RuppError::BadTlv {
                    offset,
                    tag: 0,
                    length: tlv_len - offset,
                });
            }
            let tag = datagram[4 + offset];
            let length = datagram[4 + offset + 1] as usize;
            let value_start = offset + 2;
            let value_end = value_start + length;
            if value_end > tlv_len {
                return Err(RuppError::BadTlv {
                    offset,
                    tag,
                    length,
                });
            }
            let value = &datagram[4 + value_start..4 + value_end];
            match tag {
                TAG_TOKEN => {
                    if length != TOKEN_VALUE_LEN as usize {
                        return Err(RuppError::BadToken);
                    }
                    header.token_version = value[0];
                    header.token.copy_from_slice(&value[1..17]);
                    found_token = true;
                }
                TAG_ENDPOINT => {
                    if length == ENDPOINT_VALUE_LEN as usize {
                        let mut endpoint = [0u8; 6];
                        endpoint.copy_from_slice(value);
                        header.endpoint = Some(endpoint);
                    } else {
                        header.extra.push((tag, value.to_vec()));
                    }
                }
                _ => header.extra.push((tag, value.to_vec())),
            }
            offset = value_end;
        }
        // The edge answers some exchanges with a four-byte header and no
        // TLVs (`01 00 00 04`); that is a valid envelope, just without a
        // token. A non-empty TLV list without a token is malformed.
        if !found_token && tlv_len != 0 {
            return Err(RuppError::BadToken);
        }
        Ok((header, &datagram[end..]))
    }
}

/// A [`Transport`] that wraps every datagram in a RUPP header.
///
/// The inner transport still owns the socket and the clock; this wrapper only
/// adds the join-time header, remembers the most recent server tag from a
/// received `0x02` TLV, and strips received headers before `rbx-raknet` sees
/// the payload. A received datagram without the marker is passed through
/// unchanged, so a rustblox peer and the live edge can share one code path.
pub struct RuppTransport {
    inner: Box<dyn Transport>,
    token: [u8; 16],
    /// The endpoint record used before the edge sends a tag of its own.
    endpoint: Option<[u8; 6]>,
    /// The most recent inbound `0x02` value, echoed while it is current.
    tag: Option<[u8; 6]>,
    /// A server-assigned version-2 token from an inbound TLV1.
    ///
    /// The edge sends one after the first exchange, but the official client
    /// keeps stamping the **join-time** token in every outbound header; a live
    /// capture shows the same 16-byte version-1 token before and after the
    /// server's version-2 value. This wrapper records the value for
    /// diagnostics and never echoes it.
    server_token: Option<([u8; 16], u8)>,
    /// Number of received datagrams that carried a RUPP header.
    framed_rx: u64,
    /// Number of received datagrams passed through unframed.
    bare_rx: u64,
}

impl Drop for RuppTransport {
    fn drop(&mut self) {
        use zeroize::Zeroize as _;
        self.token.zeroize();
        if let Some((token, _)) = self.server_token.as_mut() {
            token.zeroize();
        }
    }
}

impl std::fmt::Debug for RuppTransport {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RuppTransport")
            .field("token", &format_args!("<redacted; 16 bytes>"))
            .field("endpoint", &self.endpoint)
            .field("tag", &self.tag)
            .field(
                "server_token",
                &self.server_token.map(|(_, version)| version),
            )
            .field("framed_rx", &self.framed_rx)
            .field("bare_rx", &self.bare_rx)
            .finish_non_exhaustive()
    }
}

impl RuppTransport {
    /// Wraps `inner`, using `token` and the inner server endpoint.
    pub fn new(inner: Box<dyn Transport>, token: [u8; 16], endpoint: [u8; 6]) -> Self {
        Self {
            inner,
            token,
            endpoint: Some(endpoint),
            tag: None,
            server_token: None,
            framed_rx: 0,
            bare_rx: 0,
        }
    }

    /// The header this wrapper would put on the next outbound datagram.
    pub fn next_header(&self) -> RuppHeader {
        RuppHeader {
            token_version: 1,
            token: self.token,
            endpoint: self.tag.or(self.endpoint),
            extra: Vec::new(),
        }
    }

    /// Received datagrams that carried a RUPP header.
    pub fn framed_rx(&self) -> u64 {
        self.framed_rx
    }

    /// Received datagrams passed through unframed.
    pub fn bare_rx(&self) -> u64 {
        self.bare_rx
    }

    /// The most recent server tag, if one arrived.
    pub fn tag(&self) -> Option<[u8; 6]> {
        self.tag
    }

    /// The server-assigned token and its version, if one arrived.
    ///
    /// Informational only: outbound headers keep the join-time token.
    pub fn server_token(&self) -> Option<([u8; 16], u8)> {
        self.server_token
    }
}

/// Returns `OCR1` with the RUPP opt-in byte set, or `None` for any other
/// datagram.
///
/// The byte sits after the message id, the 16-byte offline magic and the
/// protocol version, i.e. at index 18, and only when the datagram is long
/// enough to carry it. A datagram that already opts in is returned unchanged
/// so this stays a normalization rather than a rewrite.
fn ocr1_with_opt_in(datagram: &[u8]) -> Option<Vec<u8>> {
    const OPT_IN_INDEX: usize = 1 + MAGIC.len() + 1;
    if datagram.len() <= OPT_IN_INDEX
        || datagram[0] != ID_OCR1
        || datagram[1..1 + MAGIC.len()] != MAGIC
        || datagram[OPT_IN_INDEX] == OCR1_OPT_IN
    {
        return None;
    }
    let mut patched = datagram.to_vec();
    patched[OPT_IN_INDEX] = OCR1_OPT_IN;
    Some(patched)
}

impl Transport for RuppTransport {
    fn send(&mut self, now_ms: u64, to: Address, datagram: &[u8]) -> Result<(), TransportError> {
        let header = self.next_header().encode();
        let mut framed = Vec::with_capacity(header.len() + datagram.len());
        framed.extend_from_slice(&header);
        match ocr1_with_opt_in(datagram) {
            Some(opted_in) => framed.extend_from_slice(&opted_in),
            None => framed.extend_from_slice(datagram),
        }
        self.inner.send(now_ms, to, &framed)
    }

    fn receive(&mut self, now_ms: u64) -> Result<Option<ReceivedDatagram>, TransportError> {
        let Some(mut received) = self.inner.receive(now_ms)? else {
            return Ok(None);
        };
        match RuppHeader::decode(&received.bytes) {
            Ok((header, payload)) => {
                // A version-2 token TLV is server-assigned. Record it, but
                // keep stamping the join-time token: the official client does
                // exactly that (verified against a live capture), and the edge
                // silently drops a datagram whose token slot it does not
                // expect.
                if header.token_version >= 2 {
                    self.server_token = Some((header.token, header.token_version));
                }
                if let Some(endpoint) = header.endpoint {
                    self.tag = Some(endpoint);
                }
                self.framed_rx += 1;
                received.bytes = payload.to_vec();
            }
            Err(_) => self.bare_rx += 1,
        }
        Ok(Some(received))
    }

    fn close(&mut self) {
        self.inner.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::roblox::transport::{Impairment, MemoryTransport};

    const TOKEN: [u8; 16] = [
        0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee,
        0xff,
    ];

    fn endpoint() -> [u8; 6] {
        RuppHeader::endpoint_value([10, 9, 8, 7], 0xd75f)
    }

    #[test]
    fn phase1_header_vector() {
        let header = RuppHeader::phase1(&TOKEN, endpoint());
        let bytes = header.encode();
        let expected: [u8; 31] = [
            0x01, 0x00, 0x00, 0x1f, // marker and 31-byte total header
            0x01, 0x11, 0x01, // token TLV, version 1
            0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd,
            0xee, 0xff, // 16-byte token
            0x02, 0x06, 0x0a, 0x09, 0x08, 0x07, 0xd7, 0x5f, // endpoint TLV
        ];
        assert_eq!(bytes, expected);
        let (decoded, payload) = RuppHeader::decode(&bytes).expect("decode");
        assert!(payload.is_empty());
        assert_eq!(decoded.token, TOKEN);
        assert_eq!(decoded.token_version, 1);
        assert_eq!(decoded.endpoint, Some(endpoint()));
    }

    #[test]
    fn token_only_round_trip() {
        let bytes = RuppHeader::token_only(&TOKEN).encode();
        assert_eq!(bytes.len(), 23);
        assert_eq!(bytes[3], 23);
        let (decoded, payload) = RuppHeader::decode(&bytes).expect("decode");
        assert_eq!(decoded.token, TOKEN);
        assert_eq!(decoded.endpoint, None);
        assert!(payload.is_empty());
    }

    #[test]
    fn ocr1_gets_the_rupp_opt_in_byte() {
        let mut ocr1 = vec![0x7B];
        ocr1.extend_from_slice(&MAGIC);
        ocr1.push(5);
        ocr1.extend_from_slice(&[0u8; 8]);
        let patched = ocr1_with_opt_in(&ocr1).expect("ocr1");
        assert_eq!(patched[18], OCR1_OPT_IN);
        assert_eq!(&patched[19..], &[0u8; 7]);
        assert_eq!(&patched[..18], &ocr1[..18]);
        // Already opted in, too short, or not an OCR1: untouched.
        assert!(ocr1_with_opt_in(&patched).is_none());
        let mut reply = vec![0x7E];
        reply.extend_from_slice(&MAGIC);
        reply.extend_from_slice(&[0u8; 9]);
        assert!(ocr1_with_opt_in(&reply).is_none());
        assert!(ocr1_with_opt_in(&ocr1[..18]).is_none());
    }

    #[test]
    fn empty_header_is_a_valid_envelope() {
        // The live edge answers some RakNet exchanges with this four-byte
        // header and no TLVs; the payload must not be mistaken for a message.
        let datagram = [0x01, 0x00, 0x00, 0x04, 0x7e, 0x00, 0xff];
        let (header, payload) = RuppHeader::decode(&datagram).expect("decode");
        assert_eq!(header.token, [0u8; 16]);
        assert_eq!(header.endpoint, None);
        assert_eq!(payload, [0x7e, 0x00, 0xff]);
    }

    #[test]
    fn rotated_token_version_round_trips() {
        let mut header = RuppHeader::phase1(&TOKEN, endpoint());
        header.token_version = 2;
        let (decoded, _) = RuppHeader::decode(&header.encode()).expect("decode");
        assert_eq!(decoded.token_version, 2);
    }

    #[test]
    fn unknown_tlvs_are_preserved() {
        let mut header = RuppHeader::phase1(&TOKEN, endpoint());
        header.extra.push((0x03, vec![0xde, 0xad, 0xbe, 0xef]));
        let (decoded, _) = RuppHeader::decode(&header.encode()).expect("decode");
        assert_eq!(decoded.extra, vec![(0x03, vec![0xde, 0xad, 0xbe, 0xef])]);
    }

    #[test]
    fn header_length_counts_large_headers_and_payload_after_them() {
        // u16be total length, not a TLV-list length: a 250-byte extra TLV
        // puts the header past one byte and the payload must still start at
        // the declared end.
        let mut header = RuppHeader::phase1(&TOKEN, endpoint());
        header.extra.push((0x03, vec![0xa5; 250]));
        let mut datagram = header.encode();
        assert_eq!(
            u16::from_be_bytes([datagram[2], datagram[3]]) as usize,
            datagram.len()
        );
        assert_eq!(datagram.len(), 4 + 19 + 8 + 2 + 250);
        let payload = [0x7b, 0xde, 0xad];
        datagram.extend_from_slice(&payload);
        let (decoded, tail) = RuppHeader::decode(&datagram).expect("decode");
        assert_eq!(decoded.extra, vec![(0x03, vec![0xa5; 250])]);
        assert_eq!(tail, payload);
    }

    #[test]
    fn payload_is_preserved_exactly() {
        let payload = [0x7b, 0x00, 0xff, 0x00, 0xfe];
        let mut datagram = RuppHeader::phase1(&TOKEN, endpoint()).encode();
        datagram.extend_from_slice(&payload);
        let (_, tail) = RuppHeader::decode(&datagram).expect("decode");
        assert_eq!(tail, payload);
    }

    #[test]
    fn malformed_headers_are_typed_errors() {
        assert_eq!(RuppHeader::decode(&[]), Err(RuppError::NotRupp));
        assert_eq!(
            RuppHeader::decode(&[0x01, 0x00, 0x00, 0x1b]),
            Err(RuppError::Truncated {
                declared: 27,
                available: 4
            })
        );
        let mut bad_token = RuppHeader::token_only(&TOKEN).encode();
        bad_token[5] = 0x10;
        assert_eq!(RuppHeader::decode(&bad_token), Err(RuppError::BadToken));
        let mut bad_tlv = RuppHeader::token_only(&TOKEN).encode();
        bad_tlv[5] = 0x40;
        assert_eq!(
            RuppHeader::decode(&bad_tlv),
            Err(RuppError::BadTlv {
                offset: 0,
                tag: 0x01,
                length: 64
            })
        );
    }

    #[test]
    fn transport_wraps_and_unwraps() {
        let (client, server) = MemoryTransport::pair_with(
            7,
            Impairment {
                latency_ms: 0,
                ..Impairment::perfect()
            },
        );
        let mut wrapped = RuppTransport::new(Box::new(client), TOKEN, endpoint());
        let to = MemoryTransport::SERVER;
        wrapped.send(0, to, &[0x7b, 0xaa, 0xbb]).expect("send");
        let mut server = server;
        let received = server.receive(1).expect("receive").expect("datagram");
        let (header, payload) = RuppHeader::decode(&received.bytes).expect("decode");
        assert_eq!(header.token, TOKEN);
        assert_eq!(payload, [0x7b, 0xaa, 0xbb]);

        // The reply is framed: the wrapper strips it and remembers the tag.
        let mut reply_header = RuppHeader::phase1(&TOKEN, [1, 2, 3, 4, 5, 6]);
        reply_header.token_version = 2;
        let mut reply = reply_header.encode();
        reply.push(0x10);
        server
            .send(1, MemoryTransport::CLIENT, &reply)
            .expect("send");
        let datagram = wrapped.receive(2).expect("receive").expect("datagram");
        assert_eq!(datagram.bytes, [0x10]);
        assert_eq!(wrapped.framed_rx(), 1);
        assert_eq!(wrapped.tag(), Some([1, 2, 3, 4, 5, 6]));
        assert_eq!(wrapped.next_header().endpoint, Some([1, 2, 3, 4, 5, 6]));
        assert_eq!(wrapped.server_token(), Some((TOKEN, 2)));
        assert_eq!(wrapped.next_header().token, TOKEN);
        assert_eq!(wrapped.next_header().token_version, 1);
    }

    #[test]
    fn bare_datagram_passes_through() {
        let (client, server) = MemoryTransport::pair_with(
            9,
            Impairment {
                latency_ms: 0,
                ..Impairment::perfect()
            },
        );
        let mut wrapped = RuppTransport::new(Box::new(client), TOKEN, endpoint());
        wrapped
            .send(0, MemoryTransport::SERVER, &[0x01])
            .expect("send");
        let mut server = server;
        server
            .send(0, MemoryTransport::CLIENT, &[0x02, 0x03])
            .expect("send");
        let datagram = wrapped.receive(1).expect("receive").expect("datagram");
        assert_eq!(datagram.bytes, [0x02, 0x03]);
        assert_eq!(wrapped.bare_rx(), 1);
        assert_eq!(wrapped.framed_rx(), 0);
    }
}
