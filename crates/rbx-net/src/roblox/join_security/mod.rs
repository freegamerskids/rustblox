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
//! - [`ocr2`] is transport plumbing the sealing scheme plugs into: it parses
//!   the plaintext OCR2 fields, hands them to an [`Ocr2Protector`], and rewrites
//!   the datagram before RUPP framing. It holds no cipher.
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
//! - The protected world ends at [`Ocr2Protector`] for the transport and at the
//!   session-level sealing hooks for `0x8A`, `0x9B` and the attestation. A
//!   session with none of them configured behaves exactly as the plaintext
//!   rustblox profile.

pub mod challenge;
pub mod error;
pub mod ocr2;
pub mod seal;
pub mod secret;

pub use challenge::ChallengeSolver;
pub use error::SecurityError;
pub use ocr2::{Ocr2Fields, Ocr2Protector, Ocr2TailTransport};
pub use seal::TicketSealer;
pub use secret::SecretBytes;
