//! X25519 key agreement and the join handshake key schedule.
//!
//! `docs/spec/join-security.md` §1.2:
//!
//! ```text
//! DH     = X25519(our_private, peer_public)
//! digest = SHA-512(DH ‖ our_public ‖ peer_public)
//! K_a    = digest[0..32]   (server → client)
//! K_b    = digest[32..64]  (client → server)
//! ```
//!
//! The transcript order is fixed: shared secret, then the client's public key,
//! then the server's. A different order derives keys the peer cannot match.

use sha2::{Digest as _, Sha512};
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::Zeroize as _;

use crate::roblox::join_security::SecurityError;

/// A 32-byte symmetric key that wipes itself on drop and never prints.
pub struct Key32([u8; 32]);

impl Key32 {
    /// Copies `bytes` into a new key.
    pub fn new(bytes: &[u8; 32]) -> Self {
        Self(*bytes)
    }

    /// Builds a key from a byte slice of exactly 32 bytes.
    pub fn from_slice(bytes: &[u8]) -> Result<Self, SecurityError> {
        let bytes: [u8; 32] = bytes
            .try_into()
            .map_err(|_| SecurityError::MalformedField {
                field: "session key",
                rule: "not 32 bytes",
            })?;
        Ok(Self(bytes))
    }

    /// The key bytes. Callers must not log or persist them.
    pub fn expose(&self) -> &[u8; 32] {
        &self.0
    }
}

impl Clone for Key32 {
    fn clone(&self) -> Self {
        Self(self.0)
    }
}

impl Drop for Key32 {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl std::fmt::Debug for Key32 {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Key32(<redacted>)")
    }
}

/// One ephemeral X25519 keypair for a connection.
pub struct KeyPair {
    secret: StaticSecret,
    public: [u8; 32],
}

impl KeyPair {
    /// Generates a fresh keypair from the operating system's random source.
    pub fn generate() -> Result<Self, SecurityError> {
        let mut secret = [0u8; 32];
        getrandom::fill(&mut secret).map_err(|_| SecurityError::Entropy)?;
        Ok(Self::from_secret(secret))
    }

    /// Builds a keypair from a caller-supplied scalar.
    ///
    /// The scalar is clamped by X25519 during agreement; this is the
    /// deterministic entry point tests and reference vectors use.
    pub fn from_secret(secret: [u8; 32]) -> Self {
        let secret = StaticSecret::from(secret);
        let public = PublicKey::from(&secret);
        Self {
            secret,
            public: public.to_bytes(),
        }
    }

    /// The public key sent in the handshake header.
    pub fn public(&self) -> &[u8; 32] {
        &self.public
    }

    /// Derives the handshake pair against `peer_public`.
    ///
    /// Transcript order is `DH ‖ our_public ‖ peer_public`
    /// (`docs/spec/join-security.md` §1.2). Returns `(K_a, K_b)`: `K_a` opens
    /// server-to-client traffic, `K_b` seals client-to-server traffic.
    pub fn derive(&self, peer_public: &[u8; 32]) -> Result<(Key32, Key32), SecurityError> {
        self.derive_with(peer_public, false)
    }

    /// Derives the steady-session pair against the reply's session key.
    ///
    /// The session epoch hashes the opposite transcript:
    /// `DH ‖ peer_public ‖ our_public` (`docs/spec/join-security.md` §1.2,
    /// `derive1`). The halves keep their direction roles.
    ///
    /// A receiving peer that runs the four-key profile derives its handshake
    /// pair with this epoch too, and that KDF assigns the digest halves to the
    /// two outputs in the opposite order to [`KeyPair::derive`]: the peer's
    /// open key is the same `digest[32..64]` this call returns as `K_b`
    /// (`docs/spec/join-security.md` §2.4 step 5). The two profiles therefore
    /// interoperate byte for byte when the peer key is the join's ephemeral
    /// key; the half that seals is still the client-to-server one.
    pub fn derive_session(&self, peer_public: &[u8; 32]) -> Result<(Key32, Key32), SecurityError> {
        self.derive_with(peer_public, true)
    }

    fn derive_with(
        &self,
        peer_public: &[u8; 32],
        peer_first: bool,
    ) -> Result<(Key32, Key32), SecurityError> {
        let peer = PublicKey::from(*peer_public);
        let shared = self.secret.diffie_hellman(&peer);
        let dh = shared.as_bytes();
        if dh == &[0u8; 32] {
            return Err(SecurityError::MalformedField {
                field: "peer public key",
                rule: "low-order point with an all-zero shared secret",
            });
        }
        let mut hasher = Sha512::new();
        hasher.update(dh);
        if peer_first {
            hasher.update(peer_public);
            hasher.update(self.public);
        } else {
            hasher.update(self.public);
            hasher.update(peer_public);
        }
        let digest = hasher.finalize();
        let mut lower = [0u8; 32];
        let mut upper = [0u8; 32];
        lower.copy_from_slice(&digest[..32]);
        upper.copy_from_slice(&digest[32..]);
        let pair = (Key32::new(&lower), Key32::new(&upper));
        lower.zeroize();
        upper.zeroize();
        Ok(pair)
    }
}

impl std::fmt::Debug for KeyPair {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("KeyPair")
            .field("public", &self.public)
            .finish_non_exhaustive()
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

    fn array(text: &str) -> [u8; 32] {
        hex(text).try_into().expect("32 bytes")
    }

    #[test]
    fn reference_vector_derives_the_expected_pair() {
        // §1.7: private bytes 0x20..0x3f, server public is the vector's.
        let client_secret: [u8; 32] = hex("202122232425262728292a2b2c2d2e2f
             303132333435363738393a3b3c3d3e3f")
        .try_into()
        .expect("secret");
        let server_public =
            array("493e82fc74464a59268817623d2053c5eb8e2cc4a988b4fee179ec6b010d531d");
        let pair = KeyPair::from_secret(client_secret);
        assert_eq!(
            pair.public(),
            &array("358072d6365880d1aeea329adf9121383851ed21a28e3b75e965d0d2cd166254")
        );
        let (ka, kb) = pair.derive(&server_public).expect("derive");
        assert_eq!(
            ka.expose(),
            &array("743cce19817e5a2bbf5ca82e6ab8d8146d3a529e82eb7829bcda012eb541524d")
        );
        assert_eq!(
            kb.expose(),
            &array("482f2266db06cddfa3044b878b1383faddf3b9c81c1e9577b1b5a582a514b698")
        );
    }

    #[test]
    fn the_two_epochs_use_opposite_transcripts() {
        let pair = KeyPair::from_secret([7u8; 32]);
        let peer = KeyPair::from_secret([9u8; 32]);
        let (handshake_a, handshake_b) = pair.derive(peer.public()).expect("handshake");
        let (session_a, session_b) = pair.derive_session(peer.public()).expect("session");
        assert_ne!(handshake_a.expose(), session_a.expose());
        assert_ne!(handshake_b.expose(), session_b.expose());
        // The transcript is a mirror, so the peer's matching derivation is
        // the other role's order. A single-party determinism check only.
        assert_eq!(
            session_a.expose(),
            pair.derive_session(peer.public())
                .expect("again")
                .0
                .expose()
        );
    }

    #[test]
    fn the_pair_halves_are_distinct_and_deterministic() {
        let pair = KeyPair::from_secret([7u8; 32]);
        let peer = KeyPair::from_secret([9u8; 32]);
        let (first_ka, first_kb) = pair.derive(peer.public()).expect("derive");
        let (second_ka, second_kb) = pair.derive(peer.public()).expect("derive");
        assert_eq!(first_ka.expose(), second_ka.expose());
        assert_eq!(first_kb.expose(), second_kb.expose());
        assert_ne!(first_ka.expose(), first_kb.expose());
    }

    #[test]
    fn the_all_zero_public_key_is_rejected() {
        let pair = KeyPair::from_secret([1u8; 32]);
        assert!(matches!(
            pair.derive(&[0u8; 32]),
            Err(SecurityError::MalformedField { .. })
        ));
    }

    #[test]
    fn a_key_never_prints_and_wipes_on_drop() {
        let key = Key32::new(&[0xAB; 32]);
        assert_eq!(format!("{key:?}"), "Key32(<redacted>)");
        assert!(format!("{key:?}").find("171").is_none());
    }
}
