//! The live session's cryptographic state: X25519 keypair, handshake box
//! sealing and the steady datagram cipher.
//!
//! Implements `docs/spec/join-security.md` §1 and §2:
//!
//! - a fresh X25519 keypair per connection, public half sent in the OCR2
//!   header;
//! - handshake boxes sealed with `K_b` / opened with `K_a` from
//!   `SHA-512(DH ‖ client_pub ‖ server_pub)`;
//! - OCR2 and Reply 2 headers carrying `aad_len` and the ciphertext-only
//!   `box_len`, with OCR2 zero-padded after the tag to `mtu - 40`;
//! - after Reply 2, every datagram becomes `ct ‖ u16 counter_hint ‖ tag16`
//!   under the steady pair derived from the reply's 32-byte session key.
//!
//! No key material is printed, and every key copy in this module is a
//! [`Key32`], which wipes itself when the session drops.

use rbx_raknet::MAGIC;
use rbx_raknet::offline::ID_OCR2;

use crate::roblox::join_security::aead;
use crate::roblox::join_security::keys::{Key32, KeyPair};
use crate::roblox::join_security::{SecurityError, ocr2::Ocr2Fields};

/// The base of the handshake nonce counter, `"UniqueNu"` read little-endian.
pub const NONCE_BASE: u64 = 0x754E_6575_7169_6E55;
/// The four ASCII bytes that follow the counter in the 12-byte handshake
/// nonce. The 0.750 handshake spells `mber`; the steady buffer uses `mbeR`.
pub const HANDSHAKE_NONCE_SUFFIX: [u8; 4] = *b"mber";
/// The steady epoch's suffix. Only the first eight nonce bytes reach ChaCha,
/// so this is parity, not a cryptographic input.
pub const STEADY_NONCE_SUFFIX: [u8; 4] = *b"mbeR";
/// The handshake/box version byte in an OCR2 or Reply 2 header.
pub const BOX_VERSION: u8 = 3;
/// The OCR2 box version byte.
pub const OCR2_BOX_VERSION: u8 = 4;
/// The key-exchange version the current join script advertises.
pub const KEX_VERSION: u16 = 5;
/// The cipher format byte for ChaCha20-Poly1305.
pub const FORMAT_CHACHA: u8 = 1;
/// The MTU budget the sender reserves when padding OCR2, in bytes.
pub const OCR2_MTU_BUDGET: u16 = 40;
/// The handshake header length without optional blocks.
pub const OCR2_HEADER_LEN: usize = 57;
/// The Reply 2 header length: id, magic, version, aad_len, box_len.
pub const REPLY2_HEADER_LEN: usize = 21;

/// The capability bitmap the handshake starts with (`[cfg]` word A).
pub const HANDSHAKE_CAPABILITIES: u64 = 0x4000_B80880;

/// The preauthentication token chain carried by the handshake.
///
/// The header carries `tag ‖ len(header) ‖ header`; the box carries
/// `len(header) ‖ header ‖ len(paired) ‖ paired`. The capture's records are a
/// 33-byte header chain (16-byte token, algorithm byte, 16-byte token) and a
/// 32-byte paired value; the tokens are generated from the join's Rupp token
/// material.
#[derive(Clone, PartialEq, Eq)]
pub struct Preauthentication {
    /// The header's algorithm/tag byte.
    pub tag: u8,
    /// The header payload (33 bytes in the capture).
    pub header: Vec<u8>,
    /// The box's paired payload (32 bytes in the capture).
    pub paired: Vec<u8>,
}

impl std::fmt::Debug for Preauthentication {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Preauthentication")
            .field("tag", &self.tag)
            .field("header_len", &self.header.len())
            .field("paired_len", &self.paired.len())
            .finish()
    }
}

/// The ciphertext-only length of the OCR2 box plaintext without a preauth
/// record: capability bitmap, client GUID, MTU, format, box version, two
/// endpoint words and the absent-preauth zero byte.
const OCR2_BOX_PLAINTEXT_LEN: usize = 8 + 8 + 2 + 1 + 1 + 4 + 2 + 1;

/// The steady packet trailer: 16-bit counter hint and 16-byte tag.
const STEADY_TRAILER_LEN: usize = 2 + aead::TAG_LEN;

/// An opened Reply 2.
#[derive(Debug)]
pub struct Reply2Open {
    /// The server's 32-byte session public key. Public by definition.
    pub server_session_key: [u8; 32],
    /// The complete decrypted box plaintext, for diagnostics.
    pub plaintext: Vec<u8>,
}

impl Drop for Reply2Open {
    fn drop(&mut self) {
        use zeroize::Zeroize as _;
        self.plaintext.zeroize();
    }
}

/// Per-connection crypto for a live join.
pub struct LiveSessionCrypto {
    keypair: KeyPair,
    handshake_send: Key32,
    handshake_recv: Key32,
    steady_send: Option<Key32>,
    steady_recv: Option<Key32>,
    handshake_counter: u64,
    steady_send_counter: u64,
    steady_recv_last: Option<u64>,
    addr_complement: u32,
    addr_word: u16,
    peer_public: [u8; 32],
    format: u8,
    kex_version: u16,
    preauth: Option<Preauthentication>,
    pad_overhead: u16,
}

impl std::fmt::Debug for LiveSessionCrypto {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LiveSessionCrypto")
            .field("client_public", &self.keypair.public())
            .field("handshake_counter", &self.handshake_counter)
            .field("steady_send_counter", &self.steady_send_counter)
            .field("steady", &self.steady_send.is_some())
            .field("format", &self.format)
            .finish_non_exhaustive()
    }
}

impl LiveSessionCrypto {
    /// Generates a keypair and derives the handshake pair against
    /// `server_public`, the join script's `EphemeralEarlyPubKey`.
    ///
    /// `server_port` is the game server's port; it is byte-swapped into the
    /// box's `addr_word`. `connection_id` is a random per-connection value.
    pub fn generate(
        server_public: [u8; 32],
        relay: [u8; 4],
        relay_port: u16,
    ) -> Result<Self, SecurityError> {
        let keypair = KeyPair::generate()?;
        Self::with_keypair(keypair, server_public, relay, relay_port)
    }

    /// Builds a session from a caller-supplied private scalar.
    ///
    /// Deterministic entry point for the reference vectors.
    pub fn with_secret(
        secret: [u8; 32],
        server_public: [u8; 32],
        relay: [u8; 4],
        relay_port: u16,
    ) -> Result<Self, SecurityError> {
        let keypair = KeyPair::from_secret(secret);
        Self::with_keypair(keypair, server_public, relay, relay_port)
    }

    fn with_keypair(
        keypair: KeyPair,
        peer_public: [u8; 32],
        relay: [u8; 4],
        relay_port: u16,
    ) -> Result<Self, SecurityError> {
        let (ka, kb) = keypair.derive(&peer_public)?;
        Ok(Self {
            keypair,
            handshake_send: kb,
            handshake_recv: ka,
            steady_send: None,
            steady_recv: None,
            handshake_counter: 0,
            steady_send_counter: 0,
            steady_recv_last: None,
            addr_complement: !u32::from_le_bytes(relay),
            addr_word: relay_port.swap_bytes(),
            peer_public,
            format: FORMAT_CHACHA,
            kex_version: KEX_VERSION,
            preauth: None,
            pad_overhead: OCR2_MTU_BUDGET,
        })
    }

    /// Sets the bytes reserved when padding OCR2 (MTU minus this is the
    /// sealed datagram's target length).
    pub fn set_ocr2_overhead(&mut self, overhead: u16) {
        self.pad_overhead = overhead;
    }

    /// Overrides the key-exchange version carried in the OCR2 header.
    pub fn set_kex_version(&mut self, version: u16) {
        self.kex_version = version;
    }

    /// Sets the preauthorization verdict record carried in the header and
    /// echoed in the box.
    ///
    /// The value is the record string (`Preauth-Pass`, `Preauth-Fail`,
    /// `Preauth-Failover`, `Preauth-Dupe`); `tag` is the record's 8-bit tag.
    pub fn set_preauthentication(&mut self, tag: u8, header: Vec<u8>, paired: Vec<u8>) {
        self.preauth = Some(Preauthentication {
            tag,
            header,
            paired,
        });
    }

    /// The client's ephemeral public key.
    pub fn client_public(&self) -> &[u8; 32] {
        self.keypair.public()
    }

    /// The server public key the handshake was derived against.
    pub fn peer_public(&self) -> &[u8; 32] {
        &self.peer_public
    }

    /// True once the steady keys are installed.
    pub fn is_steady(&self) -> bool {
        self.steady_send.is_some()
    }

    /// Builds a complete sealed OCR2 datagram for `fields.mtu`.
    ///
    /// The returned datagram starts with `0x78`, carries the 55-byte header,
    /// the sealed 19-byte box and its nonce/tag, and is zero-padded after the
    /// tag to `mtu - 40` when that is larger. The RUPP header is added by the
    /// caller.
    pub fn seal_ocr2(&mut self, fields: &Ocr2Fields) -> Result<Vec<u8>, SecurityError> {
        let mut header = Vec::with_capacity(OCR2_HEADER_CAPACITY);
        header.push(ID_OCR2);
        header.extend_from_slice(&MAGIC);
        header.push(BOX_VERSION);
        header.push(0); // aad_len, patched below
        header.extend_from_slice(&0u16.to_be_bytes()); // box_len, patched below
        header.extend_from_slice(&self.kex_version.to_be_bytes());
        header.extend_from_slice(self.keypair.public());
        match &self.preauth {
            Some(record) => {
                let length = u8::try_from(record.header.len()).map_err(|_| {
                    SecurityError::PayloadTooLarge {
                        what: "OCR2 preauth header",
                        length: record.header.len(),
                        limit: usize::from(u8::MAX),
                    }
                })?;
                header.push(record.tag);
                header.push(length);
                header.extend_from_slice(&record.header);
            }
            None => header.extend_from_slice(&[0, 0]),
        }
        debug_assert!(header.len() >= OCR2_HEADER_LEN);
        header[18] = u8::try_from(header.len()).map_err(|_| SecurityError::PayloadTooLarge {
            what: "OCR2 header",
            length: header.len(),
            limit: usize::from(u8::MAX),
        })?;

        let mut plaintext = Vec::with_capacity(OCR2_BOX_PLAINTEXT_LEN);
        plaintext.extend_from_slice(&HANDSHAKE_CAPABILITIES.to_be_bytes());
        plaintext.extend_from_slice(&fields.client_guid.to_be_bytes());
        plaintext.extend_from_slice(&fields.mtu.to_be_bytes());
        plaintext.push(self.format);
        plaintext.push(OCR2_BOX_VERSION);
        plaintext.extend_from_slice(&self.addr_complement.to_be_bytes());
        plaintext.extend_from_slice(&self.addr_word.to_be_bytes());
        // The 0.750 box echoes only the paired record, length-prefixed and
        // without the header tag. (The 0.745 capture echoed both records; the
        // builder at 0x102bc6429 writes this one in 0.750.)
        match &self.preauth {
            Some(record) => {
                let length = u8::try_from(record.paired.len()).map_err(|_| {
                    SecurityError::PayloadTooLarge {
                        what: "OCR2 preauth echo",
                        length: record.paired.len(),
                        limit: usize::from(u8::MAX),
                    }
                })?;
                plaintext.push(length);
                plaintext.extend_from_slice(&record.paired);
            }
            None => plaintext.push(0),
        }
        let box_len =
            u16::try_from(plaintext.len()).map_err(|_| SecurityError::PayloadTooLarge {
                what: "OCR2 box",
                length: plaintext.len(),
                limit: usize::from(u16::MAX),
            })?;
        header[19..21].copy_from_slice(&box_len.to_be_bytes());

        let nonce = self.next_handshake_nonce();
        let (ciphertext, tag) =
            aead::seal(self.handshake_send.expose(), &nonce, &header, &plaintext);
        let mut datagram = Vec::with_capacity(OCR2_HEADER_CAPACITY + ciphertext.len() + 28);
        datagram.extend_from_slice(&header);
        datagram.extend_from_slice(&ciphertext);
        datagram.extend_from_slice(&nonce);
        datagram.extend_from_slice(&tag);
        let target = usize::from(fields.mtu.saturating_sub(self.pad_overhead));
        if datagram.len() < target {
            datagram.resize(target, 0);
        }
        Ok(datagram)
    }

    /// Opens a Reply 2, installs the steady pair and returns the box contents.
    ///
    /// `aad_len` and `box_len` are read from the wire, so trailing padding is
    /// ignored. The handshake receive key opens the box; the wire nonce is used
    /// as carried.
    pub fn open_reply2(&mut self, datagram: &[u8]) -> Result<Reply2Open, SecurityError> {
        if datagram.len() < REPLY2_HEADER_LEN + 28 {
            return Err(SecurityError::Truncated {
                what: "Open Connection Reply 2",
                needed: REPLY2_HEADER_LEN + 28,
                available: datagram.len(),
            });
        }
        if datagram[0] != 0x7D || datagram[1..17] != MAGIC {
            return Err(SecurityError::MalformedField {
                field: "Reply 2",
                rule: "id or magic",
            });
        }
        let aad_len = datagram[18] as usize;
        let box_len = usize::from(u16::from_be_bytes([datagram[19], datagram[20]]));
        if aad_len != REPLY2_HEADER_LEN {
            return Err(SecurityError::MalformedField {
                field: "Reply 2",
                rule: "aad_len is not the 21-byte short header",
            });
        }
        let true_len = aad_len
            .checked_add(box_len)
            .and_then(|value| value.checked_add(28))
            .ok_or(SecurityError::MalformedField {
                field: "Reply 2",
                rule: "length overflow",
            })?;
        if true_len > datagram.len() {
            return Err(SecurityError::Truncated {
                what: "sealed Reply 2",
                needed: true_len,
                available: datagram.len(),
            });
        }
        let ciphertext = &datagram[aad_len..aad_len + box_len];
        let nonce: [u8; aead::NONCE_LEN] = datagram[aad_len + box_len..aad_len + box_len + 12]
            .try_into()
            .expect("slice length");
        let tag = &datagram[aad_len + box_len + 12..true_len];
        let plaintext = aead::open(
            self.handshake_recv.expose(),
            &nonce,
            &datagram[..aad_len],
            ciphertext,
            tag,
        )?;
        if plaintext.len() < 32 {
            return Err(SecurityError::Truncated {
                what: "Reply 2 server session key",
                needed: 32,
                available: plaintext.len(),
            });
        }
        let mut server_session_key = [0u8; 32];
        server_session_key.copy_from_slice(&plaintext[..32]);
        let (ka, kb) = self.keypair.derive_session(&server_session_key)?;
        self.steady_send = Some(kb);
        self.steady_recv = Some(ka);
        self.steady_send_counter = 0;
        self.steady_recv_last = None;
        Ok(Reply2Open {
            server_session_key,
            plaintext,
        })
    }

    /// Seals one complete RakNet datagram for the steady epoch.
    pub fn seal_datagram(&mut self, datagram: &[u8]) -> Result<Vec<u8>, SecurityError> {
        let key = self
            .steady_send
            .as_ref()
            .ok_or(SecurityError::Unsupported("steady sealing before Reply 2"))?;
        let counter = self.steady_send_counter;
        let nonce = steady_nonce(counter);
        let (ciphertext, tag) = aead::seal(key.expose(), &nonce, &[], datagram);
        let hint = (counter as u16).to_le_bytes();
        let mut out = Vec::with_capacity(ciphertext.len() + STEADY_TRAILER_LEN);
        out.extend_from_slice(&ciphertext);
        out.extend_from_slice(&hint);
        out.extend_from_slice(&tag);
        self.steady_send_counter = counter.wrapping_add(1);
        Ok(out)
    }

    /// Opens one steady datagram.
    ///
    /// The full counter is reconstructed around the last accepted value from
    /// the 16-bit hint, trying the neighbouring 65,536-blocks too so a
    /// reordered packet inside the window still opens.
    pub fn open_datagram(&mut self, datagram: &[u8]) -> Result<Vec<u8>, SecurityError> {
        let key = self
            .steady_recv
            .as_ref()
            .ok_or(SecurityError::Unsupported("steady opening before Reply 2"))?;
        if datagram.len() < STEADY_TRAILER_LEN {
            return Err(SecurityError::Truncated {
                what: "steady datagram",
                needed: STEADY_TRAILER_LEN,
                available: datagram.len(),
            });
        }
        let split = datagram.len() - STEADY_TRAILER_LEN;
        let ciphertext = &datagram[..split];
        let hint = u16::from_le_bytes([datagram[split], datagram[split + 1]]);
        let tag = &datagram[split + 2..];
        let expected = self.steady_recv_last.map_or(0, |last| last.wrapping_add(1));
        let candidate = nearest_counter(expected, hint);
        for attempt in [
            candidate,
            candidate.wrapping_sub(0x1_0000),
            candidate.wrapping_add(0x1_0000),
        ] {
            let nonce = steady_nonce(attempt);
            if let Ok(plaintext) = aead::open(key.expose(), &nonce, &[], ciphertext, tag) {
                self.steady_recv_last = Some(match self.steady_recv_last {
                    Some(last) if last >= attempt => last,
                    _ => attempt,
                });
                return Ok(plaintext);
            }
        }
        Err(SecurityError::Authentication)
    }

    /// Installs a steady pair directly. Test-only framing helper.
    #[cfg(test)]
    pub(crate) fn install_steady_for_test(&mut self, send: Key32, recv: Key32) {
        self.steady_send = Some(send);
        self.steady_recv = Some(recv);
        self.steady_send_counter = 0;
        self.steady_recv_last = None;
    }

    fn next_handshake_nonce(&mut self) -> [u8; aead::NONCE_LEN] {
        let mut nonce = [0u8; aead::NONCE_LEN];
        nonce[..8].copy_from_slice(
            &NONCE_BASE
                .wrapping_add(self.handshake_counter)
                .to_le_bytes(),
        );
        nonce[8..].copy_from_slice(&HANDSHAKE_NONCE_SUFFIX);
        self.handshake_counter = self.handshake_counter.wrapping_add(1);
        nonce
    }
}

/// The 12-byte nonce for a steady packet at `counter`.
fn steady_nonce(counter: u64) -> [u8; aead::NONCE_LEN] {
    let mut nonce = [0u8; aead::NONCE_LEN];
    nonce[..8].copy_from_slice(&NONCE_BASE.wrapping_add(counter).to_le_bytes());
    nonce[8..].copy_from_slice(&STEADY_NONCE_SUFFIX);
    nonce
}

/// Picks the full counter closest to `expected` that carries `hint`.
fn nearest_counter(expected: u64, hint: u16) -> u64 {
    let base = expected & !0xFFFF;
    let candidate = base | u64::from(hint);
    let difference = i128::from(candidate) - i128::from(expected);
    if difference > 0x8000 {
        candidate.wrapping_sub(0x1_0000)
    } else if difference < -0x8000 {
        candidate.wrapping_add(0x1_0000)
    } else {
        candidate
    }
}

/// The capacity reserved for the fixed OCR2 header.
const OCR2_HEADER_CAPACITY: usize = OCR2_HEADER_LEN;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::roblox::join_security::aead;

    fn hex(text: &str) -> Vec<u8> {
        text.split_whitespace()
            .flat_map(|word| word.as_bytes().chunks(2))
            .map(|pair| {
                u8::from_str_radix(std::str::from_utf8(pair).expect("ascii"), 16).expect("hex")
            })
            .collect()
    }

    fn array(text: &str) -> [u8; 32] {
        hex(text).try_into().expect("32 bytes")
    }

    fn session() -> LiveSessionCrypto {
        LiveSessionCrypto::with_secret(
            hex("202122232425262728292a2b2c2d2e2f
                 303132333435363738393a3b3c3d3e3f")
            .try_into()
            .expect("secret"),
            array("493e82fc74464a59268817623d2053c5eb8e2cc4a988b4fee179ec6b010d531d"),
            [192, 0, 2, 1],
            53640,
        )
        .expect("session")
    }

    #[test]
    fn the_ocr2_vector_reproduces_byte_for_byte() {
        let mut session = session();
        assert_eq!(
            session.client_public(),
            &array("358072d6365880d1aeea329adf9121383851ed21a28e3b75e965d0d2cd166254")
        );
        let datagram = session
            .seal_ocr2(&Ocr2Fields::new(
                rbx_raknet::Address::V4 {
                    address: [0, 0, 0, 0],
                    port: 0,
                },
                1243,
                0x1122_3344_5566_7788,
                36,
                0,
            ))
            .expect("seal");
        // The vector is 102 bytes and the MTU budget is 1203, so the live
        // output pads to 1203 with zeros after the tag.
        let expected_wire = hex("78 00ffff00fefefefefdfdfdfd12345678 03 39 001b 0005
             358072d6365880d1aeea329adf9121383851ed21a28e3b75e965d0d2cd166254 0000
             f825f57af68a6ac94cbf4a240dd505a059dd45c46f3eeac2144586
             556e697175654e756d626572
             0ec5c38f4a446085a12037a360f2afe9");
        assert_eq!(&datagram[..expected_wire.len()], expected_wire.as_slice());
        assert_eq!(datagram[18], 57);
        assert_eq!(u16::from_be_bytes([datagram[19], datagram[20]]), 27);
        assert_eq!(datagram.len(), usize::from(1243 - OCR2_MTU_BUDGET));
        assert!(
            datagram[expected_wire.len()..]
                .iter()
                .all(|byte| *byte == 0)
        );
    }

    #[test]
    fn the_steady_vector_round_trips_through_the_session() {
        let mut session = session();
        // Install arbitrary steady keys so the test exercises the framing, not
        // the Reply 2 KDF.
        session.steady_send = Some(Key32::new(&array(
            "482f2266db06cddfa3044b878b1383faddf3b9c81c1e9577b1b5a582a514b698",
        )));
        session.steady_recv = Some(Key32::new(&array(
            "482f2266db06cddfa3044b878b1383faddf3b9c81c1e9577b1b5a582a514b698",
        )));
        let wire = session.seal_datagram(&[0x83, 0x00]).expect("seal");
        assert_eq!(wire, hex("7b250000 19961abf4ae2767f56d282b370687957"));
        assert_eq!(
            session.open_datagram(&wire).expect("open"),
            [0x83, 0x00],
            "the same key and counter opens"
        );
        let next = session.seal_datagram(&[0x83, 0x00]).expect("seal");
        assert_eq!(&next[2..4], &[0x01, 0x00]);
        assert_eq!(session.open_datagram(&next).expect("open"), [0x83, 0x00]);
    }

    #[test]
    fn a_reordered_steady_packet_opens_inside_the_window() {
        let mut sender = session();
        let mut receiver = session();
        let key = Key32::new(&[0x5A; 32]);
        sender.steady_send = Some(key.clone());
        receiver.steady_recv = Some(key);
        let first = sender.seal_datagram(&[1]).expect("first");
        let second = sender.seal_datagram(&[2]).expect("second");
        assert_eq!(receiver.open_datagram(&second).expect("second"), [2]);
        assert_eq!(receiver.open_datagram(&first).expect("first"), [1]);
    }

    #[test]
    fn a_tampered_steady_packet_is_rejected() {
        let mut session = session();
        let key = Key32::new(&[0x5A; 32]);
        session.steady_send = Some(key.clone());
        session.steady_recv = Some(key);
        let mut wire = session.seal_datagram(&[0xAA]).expect("seal");
        wire[0] ^= 1;
        assert_eq!(
            session.open_datagram(&wire),
            Err(SecurityError::Authentication)
        );
    }

    #[test]
    fn a_spec_following_server_opens_the_ocr2_box() {
        let client_secret: [u8; 32] = hex("202122232425262728292a2b2c2d2e2f
             303132333435363738393a3b3c3d3e3f")
        .try_into()
        .expect("secret");
        let server_secret: [u8; 32] = hex("808182838485868788898a8b8c8d8e8f
             909192939495969798999a9b9c9d9e9f")
        .try_into()
        .expect("secret");
        let server = KeyPair::from_secret(server_secret);
        let mut client =
            LiveSessionCrypto::with_secret(client_secret, *server.public(), [192, 0, 2, 1], 53640)
                .expect("client");
        client.set_preauthentication(0x12, vec![0xAA; 33], vec![0xBB; 32]);
        let fields = Ocr2Fields::new(
            rbx_raknet::Address::V4 {
                address: [0; 4],
                port: 0,
            },
            1200,
            0x1122_3344_5566_7788,
            36,
            0,
        );
        let datagram = client.seal_ocr2(&fields).expect("seal");
        let aad_len = datagram[18] as usize;
        let box_len = usize::from(u16::from_be_bytes([datagram[19], datagram[20]]));
        assert_eq!(aad_len, 90, "header includes the 35-byte preauth block");
        assert_eq!(box_len, 59, "box echoes the paired preauth record");
        let true_len = aad_len + box_len + 28;
        assert!(true_len <= datagram.len());
        let nonce: [u8; 12] = datagram[aad_len + box_len..aad_len + box_len + 12]
            .try_into()
            .expect("nonce");
        let (_, server_kb) = server
            .derive_session(client.client_public())
            .expect("server derive");
        let plaintext = aead::open(
            server_kb.expose(),
            &nonce,
            &datagram[..aad_len],
            &datagram[aad_len..aad_len + box_len],
            &datagram[aad_len + box_len + 12..true_len],
        )
        .expect("server opens");
        assert_eq!(plaintext.len(), 59);
        assert_eq!(&plaintext[..8], &HANDSHAKE_CAPABILITIES.to_be_bytes());
        assert_eq!(&plaintext[8..16], &0x1122_3344_5566_7788u64.to_be_bytes());
        assert_eq!(&plaintext[16..18], &1200u16.to_be_bytes());
        assert_eq!(plaintext[18], FORMAT_CHACHA);
        assert_eq!(plaintext[19], OCR2_BOX_VERSION);
        assert_eq!(&plaintext[20..24], &0xFEFDFF3Fu32.to_be_bytes());
        assert_eq!(&plaintext[24..26], &0x88D1u16.to_be_bytes());
        assert_eq!(plaintext[26], 32);
        assert_eq!(&plaintext[27..59], &[0xBB; 32]);
    }

    #[test]
    fn a_reply2_box_is_trimmed_with_aad_and_box_lengths() {
        let mut client = session();
        let session_key = [0x42u8; 32];
        let mut plaintext = Vec::new();
        plaintext.extend_from_slice(&session_key);
        plaintext.extend_from_slice(&[0u8; 12]);
        let nonce = [0x11u8; 12];
        let mut header = vec![0x7D];
        header.extend_from_slice(&MAGIC);
        header.push(BOX_VERSION);
        header.push(REPLY2_HEADER_LEN as u8);
        header.extend_from_slice(&(plaintext.len() as u16).to_be_bytes());
        let key = *client.handshake_recv.expose();
        let (ciphertext, tag) = aead::seal(&key, &nonce, &header, &plaintext);
        let mut wire = header;
        wire.extend_from_slice(&ciphertext);
        wire.extend_from_slice(&nonce);
        wire.extend_from_slice(&tag);
        wire.extend_from_slice(&[0u8; 16]); // the peer padded the datagram
        let opened = client.open_reply2(&wire).expect("open reply");
        assert_eq!(opened.server_session_key, session_key);
        assert!(client.is_steady());
        // The two directions derive different keys, so sealing here must not
        // open with the receive key.
        let sealed = client.seal_datagram(&[0x09]).expect("steady seal");
        assert_eq!(
            client.open_datagram(&sealed),
            Err(SecurityError::Authentication)
        );
    }
}
