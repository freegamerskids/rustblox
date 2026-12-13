//! The JoinTicket v2 server-field envelope.
//!
//! The Game Join response's `joinTicket.EncryptedServerFields` is an ECDH
//! envelope over NIST P-256. The layout, the KDF and the cipher are specified
//! in `docs/spec/join-ticket-encryption.md` §4:
//!
//! - the client private scalar is a raw 32-byte P-256 scalar (spec §4.1);
//! - the server public point is a raw 64-byte `X‖Y`, a 65-byte uncompressed
//!   SEC1 point, or a 33-byte compressed point (spec §4.2);
//! - the shared secret is the 32-byte X coordinate of `d·Q` (spec §4.2);
//! - the AES key is HKDF-SHA256 over that secret with a 32-zero-byte salt and
//!   the info string [`SERVER_FIELDS_INFO`] (spec §4.3);
//! - the plaintext is sealed with AES-256-GCM, a 12-byte nonce, a 16-byte tag
//!   and no associated data (spec §4.4).
//!
//! This module only opens the envelope. Parsing the decrypted JSON and merging
//! its fields belong to the join owner (`player`), because the merge target is
//! the join data object, not the wire envelope.
//!
//! # Confidence
//!
//! The algorithm is **HIGH** (spec §4; binary `0x105a5e70a`, `0x105a5ed0e`,
//! `0x105aee4a`). The one input this module cannot supply is the client scalar:
//! its provenance is OPEN (spec §5, §10), so the caller provides the 32 bytes.
//!
//! # Secrets
//!
//! The scalar, the derived key and the plaintext are wiped on drop. Error
//! values name a field or a length, never key bytes.

use aes_gcm::aead::{Aead as _, Payload};
use aes_gcm::{Aes256Gcm, KeyInit as _, Nonce};
use hkdf::Hkdf;
use p256::SecretKey;
use p256::ecdh::diffie_hellman;
use p256::elliptic_curve::sec1::ToEncodedPoint as _;
use sha2::Sha256;
use zeroize::Zeroizing;

/// The HKDF info string (`0x1069a7c77`, 12 bytes).
pub const SERVER_FIELDS_INFO: &[u8; 12] = b"ServerFields";
/// The HKDF salt length (`0x1069a7c90`, 32 zero bytes).
pub const SERVER_FIELDS_SALT_LEN: usize = 32;
/// The AES-GCM nonce length enforced by the client (`0x105a5e72f`).
pub const NONCE_LEN: usize = 12;
/// The AES-GCM tag length enforced by the client (`0x105a5e73b`).
pub const TAG_LEN: usize = 16;
/// The client scalar length enforced by the client (`0x105a5e74e`).
pub const SCALAR_LEN: usize = 32;

/// A failure to open an `EncryptedServerFields` envelope.
///
/// The variants carry only lengths and field names. They never carry scalar,
/// key, ciphertext or plaintext bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinTicketError {
    /// The client scalar was not exactly [`SCALAR_LEN`] bytes.
    ScalarLength {
        /// The supplied length.
        len: usize,
    },
    /// The client scalar is zero or not a valid P-256 scalar.
    InvalidScalar,
    /// The server point was not a valid encoding.
    InvalidServerPoint {
        /// The supplied length.
        len: usize,
    },
    /// The nonce was not exactly [`NONCE_LEN`] bytes.
    NonceLength {
        /// The supplied length.
        len: usize,
    },
    /// The tag was not exactly [`TAG_LEN`] bytes.
    TagLength {
        /// The supplied length.
        len: usize,
    },
    /// The GCM tag did not authenticate the ciphertext.
    Authentication,
}

impl std::fmt::Display for JoinTicketError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ScalarLength { len } => {
                write!(
                    formatter,
                    "client scalar is {len} bytes, expected {SCALAR_LEN}"
                )
            }
            Self::InvalidScalar => formatter.write_str("client scalar is not a valid P-256 scalar"),
            Self::InvalidServerPoint { len } => {
                write!(
                    formatter,
                    "server point is {len} bytes, not a valid P-256 encoding"
                )
            }
            Self::NonceLength { len } => {
                write!(formatter, "nonce is {len} bytes, expected {NONCE_LEN}")
            }
            Self::TagLength { len } => write!(formatter, "tag is {len} bytes, expected {TAG_LEN}"),
            Self::Authentication => formatter.write_str("server fields failed GCM authentication"),
        }
    }
}

impl std::error::Error for JoinTicketError {}

/// Opens one `EncryptedServerFields` envelope and returns the plaintext JSON.
///
/// `eph_pub_key` is the raw 64-byte `X‖Y` value the join response carries; a
/// 65-byte uncompressed or 33-byte compressed SEC1 point is also accepted,
/// matching the client's own length branch (spec §4.2).
///
/// The returned buffer is the JSON document of server fields. It is zeroized
/// on drop because it carries session material.
pub fn decrypt_server_fields(
    client_scalar: &[u8],
    eph_pub_key: &[u8],
    nonce: &[u8],
    ciphertext: &[u8],
    tag: &[u8],
) -> Result<Zeroizing<Vec<u8>>, JoinTicketError> {
    if client_scalar.len() != SCALAR_LEN {
        return Err(JoinTicketError::ScalarLength {
            len: client_scalar.len(),
        });
    }
    if nonce.len() != NONCE_LEN {
        return Err(JoinTicketError::NonceLength { len: nonce.len() });
    }
    if tag.len() != TAG_LEN {
        return Err(JoinTicketError::TagLength { len: tag.len() });
    }

    // P-256 private scalar (`0x105a5e7bb`, `EVP_PKEY_fromdata` with `priv`).
    let secret =
        SecretKey::from_slice(client_scalar).map_err(|_| JoinTicketError::InvalidScalar)?;

    // P-256 public point (`0x105a5f75f`): 64 bytes get the `0x04` prefix; any
    // other length is passed through as an encoded point.
    let encoded = match eph_pub_key.len() {
        64 => {
            let mut point = Vec::with_capacity(65);
            point.push(0x04);
            point.extend_from_slice(eph_pub_key);
            point
        }
        _ => eph_pub_key.to_vec(),
    };
    let peer = p256::PublicKey::from_sec1_bytes(&encoded).map_err(|_| {
        JoinTicketError::InvalidServerPoint {
            len: eph_pub_key.len(),
        }
    })?;

    // ECDH (`0x1021a0100`): the 32-byte X coordinate.
    let shared = diffie_hellman(secret.to_nonzero_scalar(), peer.as_affine());

    // HKDF-SHA256(salt = 32 × 0x00, info = "ServerFields", L = 32).
    let mut key = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(
        Some(&[0u8; SERVER_FIELDS_SALT_LEN]),
        shared.raw_secret_bytes().as_slice(),
    )
    .expand(SERVER_FIELDS_INFO, key.as_mut())
    .map_err(|_| JoinTicketError::Authentication)?;

    // AES-256-GCM with no associated data (`0x105aee4a`), tag appended.
    let cipher =
        Aes256Gcm::new_from_slice(key.as_ref()).map_err(|_| JoinTicketError::Authentication)?;
    let mut sealed = Zeroizing::new(Vec::with_capacity(ciphertext.len() + tag.len()));
    sealed.extend_from_slice(ciphertext);
    sealed.extend_from_slice(tag);
    let plaintext = cipher
        .decrypt(
            Nonce::from_slice(nonce),
            Payload {
                msg: &sealed,
                aad: &[],
            },
        )
        .map_err(|_| JoinTicketError::Authentication)?;
    Ok(Zeroizing::new(plaintext))
}

/// Returns whether an `ephPubKey` value encodes a P-256 public point.
///
/// The join response carries the value as a raw 64-byte `X‖Y`; a 65-byte
/// uncompressed or 33-byte compressed SEC1 point is also accepted, matching
/// [`decrypt_server_fields`]. This is the curve test used by the live probe:
/// a value that is not on P-256 cannot be the ticket's ECDH peer, and an
/// X25519 key (32 bytes) is too short for this field.
#[must_use]
pub fn is_p256_point(eph_pub_key: &[u8]) -> bool {
    let encoded = match eph_pub_key.len() {
        64 => {
            let mut point = Vec::with_capacity(65);
            point.push(0x04);
            point.extend_from_slice(eph_pub_key);
            point
        }
        _ => eph_pub_key.to_vec(),
    };
    p256::PublicKey::from_sec1_bytes(&encoded).is_ok()
}

/// Returns the SEC1 encoding of a P-256 public point for a raw scalar.
///
/// This is the counterpart of [`decrypt_server_fields`]: a client that
/// generates its own key pair must publish the point the server encrypts to.
/// The official Game Join request does not carry one
/// (`docs/spec/join-ticket-encryption.md` §5.8), so this helper exists for
/// implementations and tests that supply their own pair through a channel
/// outside the join request.
#[must_use]
pub fn public_point_for_scalar(scalar: &[u8; SCALAR_LEN]) -> Option<[u8; 65]> {
    let secret = SecretKey::from_slice(scalar).ok()?;
    let point = secret.public_key().to_encoded_point(false);
    let bytes = point.as_bytes();
    bytes.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        let compact: Vec<u8> = text
            .bytes()
            .filter(|byte| byte.is_ascii_hexdigit())
            .collect();
        compact
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    }

    type Vector = (Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>);

    /// `docs/spec/join-ticket-encryption.md` §9.1.
    fn vector() -> Vector {
        let scalar = hex("6a3f19f2c1d84b7e5a09c3d2e1f40b8877665544332211ffeeddccbbaa998877");
        let eph = hex(
            "4efed899b0f6e9c38fbbb040db51935580957df0a481255a2b0788afccee3e79
             1a539925516341a28f402c65f0f24b7673b9b9718bd8b95007a86e72f6d51aa0",
        );
        let nonce = hex("000102030405060708090a0b");
        let ciphertext = hex(
            "8dad439b715821feb6d3869e1a7a1c0ea32b33a7a2ab94dec7880bce292db142
             25535a5b0ae059df0e64742dc08b92102c704c80612cc55c670bd106aea5a102
             88efbb63e6836a603343130a3028043de88acf34a30d104d09d0cb2e76667039
             7eaec34ea4c9331d283a50",
        );
        let tag = hex("5eb6d05b193b4688178c04ceabaffe42");
        let plaintext = br#"{"Timestamp":1700000000,"SessionId":"synthetic-session","UserId":1234,"APIsecurityToken":"synthetic-token"}"#.to_vec();
        (scalar, eph, nonce, ciphertext, tag, plaintext)
    }

    #[test]
    fn opens_the_spec_vector() {
        let (scalar, eph, nonce, ciphertext, tag, plaintext) = vector();
        let opened = decrypt_server_fields(&scalar, &eph, &nonce, &ciphertext, &tag).unwrap();
        assert_eq!(opened.as_slice(), plaintext);
    }

    #[test]
    fn accepts_the_prefixed_server_point() {
        let (scalar, eph, nonce, ciphertext, tag, plaintext) = vector();
        let mut prefixed = Vec::with_capacity(65);
        prefixed.push(0x04);
        prefixed.extend_from_slice(&eph);
        let opened = decrypt_server_fields(&scalar, &prefixed, &nonce, &ciphertext, &tag).unwrap();
        assert_eq!(opened.as_slice(), plaintext);
    }

    #[test]
    fn a_wrong_scalar_fails_authentication() {
        let (mut scalar, eph, nonce, ciphertext, tag, _) = vector();
        scalar[31] ^= 1;
        assert_eq!(
            decrypt_server_fields(&scalar, &eph, &nonce, &ciphertext, &tag),
            Err(JoinTicketError::Authentication)
        );
    }

    #[test]
    fn wrong_lengths_are_rejected_before_the_cipher() {
        let (scalar, eph, nonce, ciphertext, tag, _) = vector();
        assert_eq!(
            decrypt_server_fields(&scalar[..31], &eph, &nonce, &ciphertext, &tag),
            Err(JoinTicketError::ScalarLength { len: 31 })
        );
        assert_eq!(
            decrypt_server_fields(&scalar, &eph, &nonce[..11], &ciphertext, &tag),
            Err(JoinTicketError::NonceLength { len: 11 })
        );
        assert_eq!(
            decrypt_server_fields(&scalar, &eph, &nonce, &ciphertext, &tag[..15]),
            Err(JoinTicketError::TagLength { len: 15 })
        );
    }

    #[test]
    fn point_check_accepts_the_vector_and_rejects_non_coordinates() {
        let (_, eph, _, _, _, _) = vector();
        assert!(is_p256_point(&eph));
        assert!(is_p256_point(&[&[0x04u8][..], &eph].concat()));
        assert!(!is_p256_point(&[0xff; 64]));
        assert!(!is_p256_point(&eph[..32]));
    }

    #[test]
    fn public_point_matches_the_vector_scalar() {
        let (scalar, _, _, _, _, _) = vector();
        let scalar: [u8; 32] = scalar.try_into().unwrap();
        let point = public_point_for_scalar(&scalar).unwrap();
        assert_eq!(point.len(), 65);
        assert_eq!(point[0], 0x04);
    }
}
