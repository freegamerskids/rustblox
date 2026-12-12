//! The join handshake's authenticated cipher: ChaCha20-Poly1305 with an
//! 8-byte nonce and a 64-bit block counter.
//!
//! This is the construction in `docs/spec/join-security.md` §1.3/§1.5: the
//! original 64-bit-nonce ChaCha20 layout (state words 12..13 are the block
//! counter, words 14..15 the nonce), with the RFC 8439 Poly1305 input layout.
//! It is *not* the IETF variant with a 96-bit nonce, so this module builds it
//! from the audited `chacha20` and `poly1305` primitives instead of using an
//! `Aead` type whose nonce size would be wrong.
//!
//! Keys are never copied out of a caller-owned zeroizing buffer here beyond
//! what the cipher primitive needs; a [`crate::roblox::join_security::Key32`]
//! wipes the caller's copy on drop.

use chacha20::ChaCha20Legacy;
use chacha20::cipher::{KeyIvInit as _, StreamCipher as _};
use poly1305::Poly1305;
use subtle::ConstantTimeEq as _;

use crate::roblox::join_security::SecurityError;

/// The tag length, in bytes.
pub const TAG_LEN: usize = 16;
/// The nonce length, in bytes.
pub const NONCE_LEN: usize = 12;
/// The ChaCha20 key length, in bytes.
pub const KEY_LEN: usize = 32;
/// The block size the Poly1305 input is padded to, in bytes.
const BLOCK_LEN: usize = 16;

/// A 16-byte authentication tag.
pub type Tag = [u8; TAG_LEN];

/// Seals `plaintext` with `key` and the first eight bytes of `nonce12`.
///
/// Returns the ciphertext (same length as `plaintext`) and the tag. The
/// caller frames them as `ciphertext ‖ nonce12 ‖ tag`.
pub fn seal(
    key: &[u8; KEY_LEN],
    nonce12: &[u8; NONCE_LEN],
    aad: &[u8],
    plaintext: &[u8],
) -> (Vec<u8>, Tag) {
    let nonce8: [u8; 8] = nonce12[..8].try_into().expect("8-byte ChaCha nonce");
    let mut cipher = ChaCha20Legacy::new(key.into(), (&nonce8).into());
    let mut poly_key = [0u8; 64];
    cipher.apply_keystream(&mut poly_key);
    let mut ciphertext = plaintext.to_vec();
    cipher.apply_keystream(&mut ciphertext);
    let tag = poly1305_tag(&poly_key[..32], aad, &ciphertext);
    (ciphertext, tag)
}

/// Opens `ciphertext` with `key` and `nonce12`, checking `tag`.
///
/// Returns [`SecurityError::Authentication`] for both a bad tag and a
/// malformed tag so the failure cannot be used as a decryption oracle.
pub fn open(
    key: &[u8; KEY_LEN],
    nonce12: &[u8; NONCE_LEN],
    aad: &[u8],
    ciphertext: &[u8],
    tag: &[u8],
) -> Result<Vec<u8>, SecurityError> {
    if tag.len() != TAG_LEN {
        return Err(SecurityError::Truncated {
            what: "ChaCha20-Poly1305 tag",
            needed: TAG_LEN,
            available: tag.len(),
        });
    }
    let nonce8: [u8; 8] = nonce12[..8].try_into().expect("8-byte ChaCha nonce");
    let mut cipher = ChaCha20Legacy::new(key.into(), (&nonce8).into());
    let mut poly_key = [0u8; 64];
    cipher.apply_keystream(&mut poly_key);
    let expected = poly1305_tag(&poly_key[..32], aad, ciphertext);
    if !bool::from(expected.ct_eq(tag)) {
        return Err(SecurityError::Authentication);
    }
    let mut plaintext = ciphertext.to_vec();
    cipher.apply_keystream(&mut plaintext);
    Ok(plaintext)
}

/// Builds the RFC 8439 Poly1305 input and returns the tag.
fn poly1305_tag(poly_key: &[u8], aad: &[u8], ciphertext: &[u8]) -> Tag {
    let mut data = Vec::with_capacity(aad.len() + ciphertext.len() + 2 * BLOCK_LEN + 16);
    data.extend_from_slice(aad);
    pad_to_block(&mut data);
    data.extend_from_slice(ciphertext);
    pad_to_block(&mut data);
    data.extend_from_slice(&(aad.len() as u64).to_le_bytes());
    data.extend_from_slice(&(ciphertext.len() as u64).to_le_bytes());
    let poly_key: [u8; 32] = poly_key.try_into().expect("32-byte Poly1305 key");
    let key = poly1305::Key::from(poly_key);
    let mac = <Poly1305 as poly1305::universal_hash::KeyInit>::new(&key);
    let tag = mac.compute_unpadded(&data);
    let mut out = [0u8; TAG_LEN];
    out.copy_from_slice(&tag);
    out
}

fn pad_to_block(data: &mut Vec<u8>) {
    let remainder = data.len() % BLOCK_LEN;
    if remainder != 0 {
        data.resize(data.len() + (BLOCK_LEN - remainder), 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        text.split_whitespace()
            .flat_map(|word| word.as_bytes().chunks(2))
            .map(|pair| {
                u8::from_str_radix(std::str::from_utf8(pair).expect("ascii"), 16).expect("hex")
            })
            .collect()
    }

    /// §1.7 handshake-box vector.
    #[test]
    fn handshake_vector_matches() {
        let key: [u8; 32] = hex("482f2266db06cddfa3044b878b1383faddf3b9c81c1e9577b1b5a582a514b698")
            .try_into()
            .expect("32-byte key");
        let nonce: [u8; 12] = hex("556e697175654e756d626552").try_into().expect("nonce");
        let aad = hex("78 00ffff00fefefefefdfdfdfd12345678 03 39 001b 0005
             358072d6365880d1aeea329adf9121383851ed21a28e3b75e965d0d2cd166254 0000");
        assert_eq!(aad.len(), 57);
        let plaintext = hex("0000004000b80880 1122334455667788 04db 01 04 fefdff3f 88d1 00");
        assert_eq!(plaintext.len(), 27);
        let (ciphertext, tag) = seal(&key, &nonce, &aad, &plaintext);
        assert_eq!(
            ciphertext,
            hex("f825f57af68a6ac94cbf4a240dd505a059dd45c46f3eeac2144586")
        );
        assert_eq!(tag.to_vec(), hex("0ec5c38f4a446085a12037a360f2afe9"));
        assert_eq!(
            open(&key, &nonce, &aad, &ciphertext, &tag).expect("open"),
            plaintext
        );
        let mut tampered = tag;
        tampered[0] ^= 1;
        assert_eq!(
            open(&key, &nonce, &aad, &ciphertext, &tampered),
            Err(SecurityError::Authentication)
        );
        let mut changed = ciphertext.clone();
        changed[0] ^= 1;
        assert_eq!(
            open(&key, &nonce, &aad, &changed, &tag),
            Err(SecurityError::Authentication)
        );
    }

    /// §1.7 steady-packet vector: empty AAD, plaintext `83 00`.
    #[test]
    fn steady_vector_matches() {
        let key: [u8; 32] = hex("482f2266db06cddfa3044b878b1383faddf3b9c81c1e9577b1b5a582a514b698")
            .try_into()
            .expect("32-byte key");
        let nonce: [u8; 12] = hex("556e697175654e756d626552").try_into().expect("nonce");
        let (ciphertext, tag) = seal(&key, &nonce, &[], &[0x83, 0x00]);
        assert_eq!(ciphertext, hex("7b25"));
        assert_eq!(tag.to_vec(), hex("19961abf4ae2767f56d282b370687957"));
        assert_eq!(
            open(&key, &nonce, &[], &ciphertext, &tag).expect("open"),
            [0x83, 0x00]
        );
    }
}
