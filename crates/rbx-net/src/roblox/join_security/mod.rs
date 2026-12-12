//! Live join security: the steps between a plaintext RakNet handshake and a
//! server that accepts a stock client.
//!
//! The live edge drops a plaintext Open Connection Request 2 and a join whose
//! `0x8A` body is not sealed. The behaviour and wire shapes are specified in
//! `docs/spec/join-security.md`; this module is the implementation side of the
//! clean-room split and derives every constant and algorithm from that
//! document, not from a client binary.
//!
//! # Layers
//!
//! - [`seal`] and [`challenge`] are the session-level seams for the sealed
//!   `0x8A` body and the `0x9B` answer.
//! - [`session_crypto`] owns the X25519 keypair, the handshake box sealing and
//!   the steady datagram cipher.
//! - [`secure_transport`] applies that cipher at the transport boundary: it
//!   replaces `rbx-raknet`'s plaintext OCR2, opens the sealed Reply 2 and seals
//!   every datagram afterwards.
//! - [`ocr2`] parses the plaintext OCR2 fields `rbx-raknet` produces.
//! - [`secret`] owns key bytes: wiped on drop, redacted in `Debug`, compared in
//!   constant time.
//! - [`error`] types every failure without carrying secrets.
//!
//! # Boundaries
//!
//! - Key derivation and cipher use belong here, not in `rbx-raknet`: the
//!   transport crate stays a plaintext RakNet implementation shared with
//!   rustblox-to-rustblox sessions.
//! - No key, ticket, challenge blob or attestation payload is logged. A
//!   [`SecurityError`] names a field or step, never its value.
//! - The transport-level protection ends at [`SecureTransport`]; the
//!   session-level hooks for `0x8A`, `0x9B` and the attestation are separate
//!   seams ([`TicketSealer`], [`ChallengeSolver`]). A session with none of them
//!   configured behaves exactly as the plaintext rustblox profile.

pub mod aead;
pub mod challenge;
pub mod error;
pub mod keys;
pub mod ocr2;
pub mod seal;
pub mod secret;
pub mod secure_transport;
pub mod session_crypto;

pub use aead::{NONCE_LEN, TAG_LEN};
pub use challenge::ChallengeSolver;
pub use error::SecurityError;
pub use keys::{Key32, KeyPair};
pub use ocr2::Ocr2Fields;
pub use seal::TicketSealer;
pub use secret::SecretBytes;
pub use secure_transport::SecureTransport;
pub use session_crypto::{LiveSessionCrypto, Reply2Open};
