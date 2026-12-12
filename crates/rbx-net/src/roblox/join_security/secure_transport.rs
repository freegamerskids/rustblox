//! The live transport decorator: sealed OCR2, Reply 2 opening and steady
//! datagram sealing.
//!
//! Layering, from the socket outward:
//!
//! ```text
//! UDP  →  RUPP frame  →  this decorator  →  rbx-raknet
//! ```
//!
//! RUPP is outermost: its header is not part of any AEAD's AAD. `rbx-raknet`
//! emits and expects plaintext RakNet datagrams; this decorator replaces the
//! OCR2 it emits with the sealed handshake box, opens the sealed Reply 2 and
//! synthesizes the plaintext Reply 2 the session parses, and from then on seals
//! and opens every datagram with the steady keys.
//!
//! Nothing here logs a key, a nonce or a box plaintext.

use rbx_raknet::offline::{ID_REPLY2, OpenConnectionReply2};
use rbx_raknet::{Address, OfflineProfile};

use crate::roblox::error::TransportError;
use crate::roblox::join_security::session_crypto::LiveSessionCrypto;
use crate::roblox::join_security::{Ocr2Fields, SecurityError};
use crate::roblox::transport::{ReceivedDatagram, Transport};

/// Which epoch the connection is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Epoch {
    /// Before Reply 2: pass non-handshake datagrams through in the clear.
    Handshake,
    /// After Reply 2: every datagram is sealed.
    Steady,
}

/// A transport that applies the live join's session crypto.
pub struct SecureTransport {
    inner: Box<dyn Transport>,
    crypto: LiveSessionCrypto,
    epoch: Epoch,
    mtu: u16,
}

impl std::fmt::Debug for SecureTransport {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SecureTransport")
            .field("epoch", &self.epoch)
            .field("mtu", &self.mtu)
            .field("crypto", &self.crypto)
            .finish_non_exhaustive()
    }
}

impl SecureTransport {
    /// Wraps `inner` with an already-derived session.
    pub fn new(inner: Box<dyn Transport>, crypto: LiveSessionCrypto) -> Self {
        Self {
            inner,
            crypto,
            epoch: Epoch::Handshake,
            mtu: 1200,
        }
    }

    /// Generates a keypair and connection id, then wraps `inner`.
    ///
    /// `server_public` is the join script's `EphemeralEarlyPubKey`; `relay` and
    /// `relay_port` are the RUPP edge endpoint the datagrams are sent to.
    pub fn generate(
        inner: Box<dyn Transport>,
        server_public: [u8; 32],
        relay: [u8; 4],
        relay_port: u16,
    ) -> Result<Self, SecurityError> {
        let crypto = LiveSessionCrypto::generate(server_public, relay, relay_port)?;
        Ok(Self::new(inner, crypto))
    }

    /// True once the steady keys are installed.
    pub fn is_steady(&self) -> bool {
        self.epoch == Epoch::Steady
    }

    /// The session crypto, for diagnostics and tests.
    pub fn crypto(&self) -> &LiveSessionCrypto {
        &self.crypto
    }

    /// The negotiated MTU carried in the sealed OCR2.
    pub fn mtu(&self) -> u16 {
        self.mtu
    }

    /// Sets the MTU budget reserved outside the sealed OCR2 (for example the
    /// 31-byte RUPP header plus the 40-byte native budget).
    pub fn set_ocr2_overhead(&mut self, overhead: u16) {
        self.crypto.set_ocr2_overhead(overhead);
    }

    /// Overrides the key-exchange version in the sealed header.
    pub fn set_kex_version(&mut self, version: u16) {
        self.crypto.set_kex_version(version);
    }

    /// Sets the preauthorization verdict carried in the header and echoed in
    /// the box.
    pub fn set_preauthentication(&mut self, tag: u8, header: Vec<u8>, paired: Vec<u8>) {
        self.crypto.set_preauthentication(tag, header, paired);
    }

    fn relay_words(to: Address) -> Result<([u8; 4], u16), SecurityError> {
        match to {
            Address::V4 { address, port } => Ok((address, port)),
            Address::V6 { .. } => Err(SecurityError::Unsupported(
                "sealed handshake against an IPv6 relay",
            )),
        }
    }
}

impl Transport for SecureTransport {
    fn send(&mut self, now_ms: u64, to: Address, datagram: &[u8]) -> Result<(), TransportError> {
        if self.epoch == Epoch::Steady {
            let sealed = self
                .crypto
                .seal_datagram(datagram)
                .map_err(TransportError::Security)?;
            return self.inner.send(now_ms, to, &sealed);
        }
        if Ocr2Fields::message_id(datagram).is_none() {
            return self.inner.send(now_ms, to, datagram);
        }
        let fields = Ocr2Fields::parse(datagram).map_err(TransportError::Security)?;
        Self::relay_words(to).map_err(TransportError::Security)?;
        self.mtu = fields.mtu;
        let sealed = self
            .crypto
            .seal_ocr2(&fields)
            .map_err(TransportError::Security)?;
        self.inner.send(now_ms, to, &sealed)
    }

    fn receive(&mut self, now_ms: u64) -> Result<Option<ReceivedDatagram>, TransportError> {
        let Some(mut received) = self.inner.receive(now_ms)? else {
            return Ok(None);
        };
        if self.epoch == Epoch::Steady {
            received.bytes = self
                .crypto
                .open_datagram(&received.bytes)
                .map_err(TransportError::Security)?;
            return Ok(Some(received));
        }
        if received.bytes.first() != Some(&ID_REPLY2) {
            return Ok(Some(received));
        }
        let opened = self
            .crypto
            .open_reply2(&received.bytes)
            .map_err(TransportError::Security)?;
        drop(opened);
        self.epoch = Epoch::Steady;
        received.bytes = OpenConnectionReply2 {
            server_guid: 0,
            client: Address::V4 {
                address: [0; 4],
                port: 0,
            },
            mtu: self.mtu,
            use_security: false,
            supported_version: 36,
            capabilities: 0x2CFE,
        }
        .encode(OfflineProfile::Current);
        Ok(Some(received))
    }

    fn close(&mut self) {
        self.inner.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::roblox::join_security::keys::Key32;
    use crate::roblox::transport::{Impairment, MemoryTransport};

    fn session() -> LiveSessionCrypto {
        LiveSessionCrypto::with_secret([0x20u8; 32], [0x49u8; 32], [192, 0, 2, 1], 53640)
            .expect("session")
    }

    fn plaintext_ocr2() -> Vec<u8> {
        rbx_raknet::offline::OpenConnectionRequest2 {
            server: MemoryTransport::SERVER,
            mtu: 1200,
            client_guid: 1,
            supported_version: 36,
            capabilities: 0x2CFE,
        }
        .encode(OfflineProfile::Current)
    }

    #[test]
    fn an_outbound_ocr2_becomes_the_sealed_handshake() {
        let (client, server) = MemoryTransport::pair_with(
            3,
            Impairment {
                latency_ms: 0,
                ..Impairment::perfect()
            },
        );
        let mut client = SecureTransport::new(Box::new(client), session());
        let mut server = server;
        let plaintext = plaintext_ocr2();
        client
            .send(0, MemoryTransport::SERVER, &plaintext)
            .expect("send");
        let received = server.receive(1).expect("receive").expect("datagram");
        let bytes = received.bytes;
        // The id and magic stay in the clear; everything after is the box
        // header, not the plaintext address/MTU/GUID fields.
        assert_eq!(bytes.len(), usize::from(1200u16 - 40));
        assert_eq!(bytes[0], 0x78);
        assert_eq!(&bytes[1..17], &rbx_raknet::MAGIC);
        assert_eq!(bytes[17], 3);
        assert_eq!(bytes[18], 57);
        let box_len = usize::from(u16::from_be_bytes([bytes[19], bytes[20]]));
        assert_eq!(box_len, 27);
        assert_eq!(bytes.len(), usize::from(1200u16 - 40));
        // The tail is zero padding after nonce and tag.
        let true_len = 57 + box_len + 28;
        assert!(bytes[true_len..].iter().all(|byte| *byte == 0));
    }

    #[test]
    fn non_handshake_datagrams_pass_through_before_reply2() {
        let (client, server) = MemoryTransport::pair_with(
            5,
            Impairment {
                latency_ms: 0,
                ..Impairment::perfect()
            },
        );
        let mut client = SecureTransport::new(Box::new(client), session());
        let mut server = server;
        client
            .send(0, MemoryTransport::SERVER, &[0x7B, 0, 0])
            .expect("send");
        let received = server.receive(1).expect("receive").expect("datagram");
        assert_eq!(received.bytes, [0x7B, 0, 0]);
    }

    #[test]
    fn steady_datagrams_are_sealed_and_opened() {
        let (client, server) = MemoryTransport::pair_with(
            7,
            Impairment {
                latency_ms: 0,
                ..Impairment::perfect()
            },
        );
        let mut client = SecureTransport::new(Box::new(client), session());
        // Install the same key both ways for this framing test.
        let key = Key32::new(&[0x5A; 32]);
        client.crypto.install_steady_for_test(key.clone(), key);
        client.epoch = Epoch::Steady;
        let mut server = server;
        client
            .send(0, MemoryTransport::SERVER, &[0x09, 1, 2, 3])
            .expect("send");
        let wire = server.receive(1).expect("receive").expect("datagram");
        assert_eq!(wire.bytes.len(), 4 + 18);
        assert_ne!(&wire.bytes[..4], &[0x09, 1, 2, 3]);
        server
            .send(1, MemoryTransport::CLIENT, &wire.bytes)
            .expect("reply");
        let opened = client.receive(2).expect("receive").expect("datagram");
        assert_eq!(opened.bytes, [0x09, 1, 2, 3]);
    }
}
