//! The outbound OCR2 rewrite point for the live edge.
//!
//! Two independent layers sit between `rbx-raknet`'s plaintext Open Connection
//! Request 2 and the live edge:
//!
//! 1. the RUPP envelope ([`crate::roblox::rupp`]), which frames the datagram;
//! 2. this module, which replaces the bytes after OCR2's id and magic with a
//!    protected tail.
//!
//! The live edge drops a plaintext OCR2 and answers a sealed one. Keeping the
//! rewrite in a [`Transport`] decorator means `rbx-raknet` stays a pure
//! plaintext RakNet implementation: it emits the fields it negotiated, and the
//! decorator turns those fields into whatever the target profile requires.
//!
//! The decorator does not know the cipher. [`Ocr2Protector`] is the seam the
//! concrete sealing scheme plugs into; the decorator parses the plaintext
//! fields, hands them to the protector, and emits `id | magic | tail`.
//!
//! # Wire shape
//!
//! The plaintext tail parsed here is the transport spec's 5.5 form (after the
//! 17-byte `id | magic` prefix):
//!
//! ```text
//! address        7 bytes (IPv4) or 29 bytes (IPv6)
//! u16be mtu
//! u64be client_guid
//! u32be supported_version
//! u64be capabilities
//! ```
//!
//! The protected tail's length and contents are the protector's decision. The
//! decorator never appends padding of its own and never guesses a plaintext
//! length back from a protected datagram.

use rbx_raknet::Address;
use rbx_raknet::MAGIC;
use rbx_raknet::offline::{ID_OCR2, ID_OCR2_LEGACY, ID_REPLY2};
use rbx_raknet::wire::{Reader, Writer};

use crate::roblox::error::TransportError;
use crate::roblox::join_security::error::SecurityError;
use crate::roblox::transport::{ReceivedDatagram, Transport};

/// The OCR2 plaintext tail, after the id and magic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ocr2Fields {
    /// The server address the client is dialling.
    pub server: Address,
    /// The MTU negotiated in Reply 1.
    pub mtu: u16,
    /// The client GUID.
    pub client_guid: u64,
    /// Roblox's supported-version word.
    pub supported_version: u32,
    /// Roblox's capability bitmap.
    pub capabilities: u64,
}

impl Ocr2Fields {
    /// Builds the fields of one request.
    pub const fn new(
        server: Address,
        mtu: u16,
        client_guid: u64,
        supported_version: u32,
        capabilities: u64,
    ) -> Self {
        Self {
            server,
            mtu,
            client_guid,
            supported_version,
            capabilities,
        }
    }

    /// Returns the OCR2 message id of `datagram`, if it is an OCR2 at all.
    ///
    /// Both ID generations are recognized. Connected datagrams cannot be
    /// mistaken for one: their first byte is a datagram flag bitmap with bit 7
    /// set.
    pub fn message_id(datagram: &[u8]) -> Option<u8> {
        match datagram.first() {
            Some(&id) if id == ID_OCR2 || id == ID_OCR2_LEGACY => Some(id),
            _ => None,
        }
    }

    /// Parses a complete plaintext OCR2 datagram.
    pub fn parse(datagram: &[u8]) -> Result<Self, SecurityError> {
        let mut reader = Reader::new(datagram);
        let id = reader.u8().map_err(|_| SecurityError::Truncated {
            what: "OCR2 id",
            needed: 1,
            available: datagram.len(),
        })?;
        if id != ID_OCR2 && id != ID_OCR2_LEGACY {
            return Err(SecurityError::MalformedField {
                field: "OCR2",
                rule: "not an Open Connection Request 2",
            });
        }
        let magic = reader.bytes(16).map_err(|_| SecurityError::Truncated {
            what: "OCR2 magic",
            needed: 16,
            available: datagram.len().saturating_sub(1),
        })?;
        if magic != MAGIC {
            return Err(SecurityError::MalformedField {
                field: "OCR2",
                rule: "wrong offline magic",
            });
        }
        let server = Address::decode(&mut reader).map_err(|_| SecurityError::MalformedField {
            field: "OCR2",
            rule: "server address",
        })?;
        let mtu = reader.u16_be().map_err(|_| SecurityError::Truncated {
            what: "OCR2 MTU",
            needed: 2,
            available: reader.remaining(),
        })?;
        let client_guid = reader.u64_be().map_err(|_| SecurityError::Truncated {
            what: "OCR2 client GUID",
            needed: 8,
            available: reader.remaining(),
        })?;
        let supported_version = reader.u32_be().map_err(|_| SecurityError::Truncated {
            what: "OCR2 supported version",
            needed: 4,
            available: reader.remaining(),
        })?;
        let capabilities = reader.u64_be().map_err(|_| SecurityError::Truncated {
            what: "OCR2 capabilities",
            needed: 8,
            available: reader.remaining(),
        })?;
        if !reader.is_empty() {
            return Err(SecurityError::MalformedField {
                field: "OCR2",
                rule: "trailing bytes after the plaintext fields",
            });
        }
        Ok(Self {
            server,
            mtu,
            client_guid,
            supported_version,
            capabilities,
        })
    }

    /// Encodes the plaintext tail (everything after `id | magic`).
    pub fn encode_tail(&self) -> Vec<u8> {
        let mut writer = Writer::with_capacity(self.server.encoded_len() + 22);
        self.server.encode(&mut writer);
        writer
            .u16_be(self.mtu)
            .u64_be(self.client_guid)
            .u32_be(self.supported_version)
            .u64_be(self.capabilities);
        writer.into_inner()
    }
}

/// Builds the protected tail of one outbound OCR2.
///
/// The decorator calls this for every OCR2 it sees, including a retransmission
/// after a duplicated Reply 1, so an implementation that derives a nonce from
/// a counter must count calls, not sessions.
pub trait Ocr2Protector {
    /// Returns the bytes after `id | magic` for a request carrying `fields`.
    ///
    /// `to` is the datagram's destination, which is the RUPP relay for a live
    /// join and the game server directly otherwise.
    fn protect(&mut self, to: Address, fields: &Ocr2Fields) -> Result<Vec<u8>, SecurityError>;

    /// Returns the repaired complete datagram for a received Open Connection
    /// Reply 2, or `None` when the reply is plaintext.
    ///
    /// A sealed or padded reply is not valid RakNet as it arrives; the
    /// protector is the only layer that can turn it into the plaintext reply
    /// `rbx-raknet` accepts. The default passes replies through unchanged.
    fn open_reply(
        &mut self,
        _from: Address,
        _datagram: &[u8],
    ) -> Result<Option<Vec<u8>>, SecurityError> {
        Ok(None)
    }
}

/// A [`Transport`] that rewrites every outbound OCR2 through an
/// [`Ocr2Protector`].
///
/// Inbound datagrams pass through unchanged: the live edge's replies are plain
/// RakNet, and a client never receives an OCR2.
pub struct Ocr2TailTransport {
    inner: Box<dyn Transport>,
    protector: Box<dyn Ocr2Protector>,
    rewrites: u64,
}

impl std::fmt::Debug for Ocr2TailTransport {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Ocr2TailTransport")
            .field("rewrites", &self.rewrites)
            .finish_non_exhaustive()
    }
}

impl Ocr2TailTransport {
    /// Wraps `inner`, protecting every outbound OCR2 with `protector`.
    pub fn new(inner: Box<dyn Transport>, protector: Box<dyn Ocr2Protector>) -> Self {
        Self {
            inner,
            protector,
            rewrites: 0,
        }
    }

    /// Number of outbound OCR2 datagrams rewritten so far.
    pub fn rewrites(&self) -> u64 {
        self.rewrites
    }
}

impl Transport for Ocr2TailTransport {
    fn send(&mut self, now_ms: u64, to: Address, datagram: &[u8]) -> Result<(), TransportError> {
        let Some(id) = Ocr2Fields::message_id(datagram) else {
            return self.inner.send(now_ms, to, datagram);
        };
        let fields = Ocr2Fields::parse(datagram).map_err(TransportError::Security)?;
        let tail = self
            .protector
            .protect(to, &fields)
            .map_err(TransportError::Security)?;
        let mut rewritten = Vec::with_capacity(17 + tail.len());
        rewritten.push(id);
        rewritten.extend_from_slice(&MAGIC);
        rewritten.extend_from_slice(&tail);
        self.inner.send(now_ms, to, &rewritten)?;
        self.rewrites += 1;
        Ok(())
    }

    fn receive(&mut self, now_ms: u64) -> Result<Option<ReceivedDatagram>, TransportError> {
        let Some(mut received) = self.inner.receive(now_ms)? else {
            return Ok(None);
        };
        if received.bytes.first() == Some(&ID_REPLY2)
            && let Some(opened) = self
                .protector
                .open_reply(received.from, &received.bytes)
                .map_err(TransportError::Security)?
        {
            received.bytes = opened;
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
    use rbx_raknet::offline::OpenConnectionRequest2;

    fn server_address() -> Address {
        Address::V4 {
            address: [192, 0, 2, 10],
            port: 53640,
        }
    }

    fn fields() -> Ocr2Fields {
        Ocr2Fields::new(server_address(), 1200, 0x0123_4567_89AB_CDEF, 36, 0x2CFE)
    }

    fn plaintext() -> Vec<u8> {
        OpenConnectionRequest2 {
            server: server_address(),
            mtu: 1200,
            client_guid: 0x0123_4567_89AB_CDEF,
            supported_version: 36,
            capabilities: 0x2CFE,
        }
        .encode(rbx_raknet::OfflineProfile::Current)
    }

    #[test]
    fn plaintext_ocr2_round_trips() {
        let datagram = plaintext();
        assert_eq!(datagram.len(), 46);
        assert_eq!(Ocr2Fields::message_id(&datagram), Some(ID_OCR2));
        let parsed = Ocr2Fields::parse(&datagram).expect("parse");
        assert_eq!(parsed, fields());
        assert_eq!(parsed.encode_tail(), datagram[17..]);
    }

    #[test]
    fn legacy_id_is_recognized() {
        let mut datagram = plaintext();
        datagram[0] = ID_OCR2_LEGACY;
        assert_eq!(Ocr2Fields::message_id(&datagram), Some(ID_OCR2_LEGACY));
        assert_eq!(Ocr2Fields::parse(&datagram).expect("parse"), fields());
    }

    #[test]
    fn truncation_and_trailing_bytes_are_typed() {
        let datagram = plaintext();
        for length in 0..datagram.len() {
            assert!(
                Ocr2Fields::parse(&datagram[..length]).is_err(),
                "prefix of {length} bytes parsed"
            );
        }
        let mut long = datagram;
        long.push(0);
        assert!(Ocr2Fields::parse(&long).is_err());
    }

    #[test]
    fn wrong_magic_and_id_are_rejected() {
        let mut datagram = plaintext();
        datagram[1] ^= 0xFF;
        assert!(matches!(
            Ocr2Fields::parse(&datagram),
            Err(SecurityError::MalformedField { field: "OCR2", .. })
        ));
        let mut datagram = plaintext();
        datagram[0] = 0x7B;
        assert!(Ocr2Fields::parse(&datagram).is_err());
        assert_eq!(Ocr2Fields::message_id(&[0x80]), None);
    }

    /// A stand-in protector that appends zero padding to a fixed tail size,
    /// exercising the decorator's total-length contract without a cipher.
    struct PaddedPlaintext {
        tail_len: usize,
    }

    impl Ocr2Protector for PaddedPlaintext {
        fn protect(&mut self, _to: Address, fields: &Ocr2Fields) -> Result<Vec<u8>, SecurityError> {
            let mut tail = fields.encode_tail();
            assert!(tail.len() <= self.tail_len, "tail does not fit");
            tail.resize(self.tail_len, 0);
            Ok(tail)
        }
    }

    #[test]
    fn decorator_rewrites_only_ocr2_and_keeps_total_length() {
        // The live client pads its OCR2 to the negotiated MTU, measured as the
        // UDP payload: MTU minus the IPv4 header. A 1200-byte MTU therefore
        // gives a 1172-byte datagram, of which 17 are the id and magic.
        let payload_len = usize::from(rbx_raknet::offline::payload_limit(fields().mtu, false));
        assert_eq!(payload_len, 1172);
        let (client, server) = MemoryTransport::pair_with(
            3,
            Impairment {
                latency_ms: 0,
                ..Impairment::perfect()
            },
        );
        let mut client = Ocr2TailTransport::new(
            Box::new(client),
            Box::new(PaddedPlaintext {
                tail_len: payload_len - 17,
            }),
        );
        let mut server = server;
        let keepalive = [0x80u8, 0x01, 0x02];
        client
            .send(0, MemoryTransport::SERVER, &keepalive)
            .expect("pass-through send");
        assert_eq!(client.rewrites(), 0);
        let received = server.receive(1).expect("receive").expect("datagram");
        assert_eq!(received.bytes, keepalive);

        client
            .send(0, MemoryTransport::SERVER, &plaintext())
            .expect("OCR2 send");
        assert_eq!(client.rewrites(), 1);
        let received = server.receive(1).expect("receive").expect("datagram");
        assert_eq!(received.bytes.len(), payload_len);
        assert_eq!(received.bytes[0], ID_OCR2);
        assert_eq!(&received.bytes[1..17], &MAGIC);
        assert_eq!(&received.bytes[17..46], &plaintext()[17..]);
        assert!(received.bytes[46..].iter().all(|byte| *byte == 0));
    }

    /// A stand-in inbound unprotector: a sealed reply is three marker bytes
    /// followed by the plaintext reply that `rbx-raknet` will parse.
    struct UnsealingReplies;

    impl Ocr2Protector for UnsealingReplies {
        fn protect(
            &mut self,
            _to: Address,
            _fields: &Ocr2Fields,
        ) -> Result<Vec<u8>, SecurityError> {
            Err(SecurityError::Unsupported("outbound OCR2"))
        }

        fn open_reply(
            &mut self,
            _from: Address,
            datagram: &[u8],
        ) -> Result<Option<Vec<u8>>, SecurityError> {
            assert_eq!(datagram.first(), Some(&ID_REPLY2));
            Ok(Some(datagram[3..].to_vec()))
        }
    }

    #[test]
    fn a_sealed_reply_is_repaired_before_the_session_sees_it() {
        let (client, server) = MemoryTransport::pair_with(
            11,
            Impairment {
                latency_ms: 0,
                ..Impairment::perfect()
            },
        );
        let mut client = Ocr2TailTransport::new(Box::new(client), Box::new(UnsealingReplies));
        let mut server = server;
        let reply = [ID_REPLY2, 0x00, 0xFF, 0xAA, 0xBB];
        server
            .send(0, MemoryTransport::CLIENT, &reply)
            .expect("send");
        let received = client.receive(1).expect("receive").expect("datagram");
        assert_eq!(received.bytes, [0xAA, 0xBB]);
        assert_eq!(received.from, MemoryTransport::SERVER);
    }

    #[test]
    fn a_malformed_outbound_ocr2_is_not_sent() {
        let (client, server) = MemoryTransport::pair_with(
            5,
            Impairment {
                latency_ms: 0,
                ..Impairment::perfect()
            },
        );
        let mut client = Ocr2TailTransport::new(
            Box::new(client),
            Box::new(PaddedPlaintext { tail_len: 100 }),
        );
        let mut server = server;
        let mut broken = plaintext();
        broken.truncate(30);
        assert!(matches!(
            client.send(0, MemoryTransport::SERVER, &broken),
            Err(TransportError::Security(SecurityError::Truncated { .. }))
        ));
        assert_eq!(client.rewrites(), 0);
        assert!(server.receive(1).expect("receive").is_none());
    }
}
