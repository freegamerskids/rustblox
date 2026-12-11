//! Client and server join state machines over `rbx-raknet`.
//!
//! # The ticket boundary
//!
//! Authentication is split at one seam. The session decodes the `0x8A`
//! envelope far enough to reach the claimed player id, the protocol version and
//! the opaque ticket bytes, then calls a caller-supplied [`TicketVerifier`]:
//!
//! ```text
//! bytes on the wire
//!   -> SubmitTicket::decode          (this crate: lengths, varints, magic)
//!   -> TicketRequest                 (borrowed, ticket bytes still opaque)
//!   -> TicketVerifier::verify        (caller: the only authority)
//!   -> TicketVerdict                 (accept with an identity, or typed reject)
//!   -> 0x98 kick + 0x15 disconnect   (this crate, on rejection)
//! ```
//!
//! The session never parses the ticket, never hashes it for a decision, never
//! logs it and never stores it past the verification call. It holds only the
//! returned [`VerifiedIdentity`]. The server sends no `0x81`, `0x97`, `0x84` or
//! `0x83` until the verifier accepts, and the client's application data only
//! reaches the handler after at least one successful accept.
//!
//! # Ordering
//!
//! The server emits `0x93`, then the optional `0x9B`, then `0x81`, `0x97` and
//! `0x84`, and it waits for the client's `0x04` marker echo before it reports
//! [`ServerEvent::Joined`] or allows application sends. The client reports
//! [`ClientEvent::Joined`] only after it has seen `0x81`, `0x97` and `0x84` and
//! has sent the `0x04` echo. It tolerates `0x93` and `0x9B` before or after its
//! own `0x8A`, as section 8.1 requires.
//!
//! Both sides send an empty `0x83` chain as an application keepalive after
//! [`ClientConfig::keepalive_interval_ms`] of application silence; RakNet's own
//! connected ping continues underneath.

use std::fmt;

mod client;
mod server;
mod wire;

pub use client::{ClientConfig, ClientEvent, ClientJoinInfo, ClientSession};
pub use server::{ChallengePolicy, ServerConfig, ServerEvent, ServerJoinInfo, ServerSession};

use crate::roblox::error::JoinRejection;
use crate::roblox::messages::SubmitTicket;

/// How long a server keeps retransmitting the `0x98` kick before it sends the
/// offline `0x15` disconnect.
///
/// The kick is a reliable ordered message; the disconnect is an unframed
/// datagram. Waiting one retransmission window gives the kick a chance to be
/// acknowledged before the transport disappears.
pub const REJECT_LINGER_MS: u64 = 250;

/// The session's high-level state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    /// The RakNet offline handshake is still in progress.
    Connecting,
    /// RakNet is connected and the application join is in progress.
    Joining,
    /// The join completed and application messages flow.
    Joined,
    /// A rejection was sent; the session is waiting for the kick to drain.
    Rejecting,
    /// The session is closing.
    Closing,
    /// The session is closed.
    Closed,
}

impl SessionState {
    /// True once no more application traffic will be accepted.
    pub const fn is_closed(self) -> bool {
        matches!(self, Self::Closed)
    }

    /// True once the join has completed.
    pub const fn is_joined(self) -> bool {
        matches!(self, Self::Joined)
    }
}

/// The identity a [`TicketVerifier`] returns for an accepted ticket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerifiedIdentity {
    /// The authoritative player id derived from the ticket.
    pub player_id: i64,
}

/// The decoded `0x8A` fields a [`TicketVerifier`] is allowed to see.
///
/// The ticket itself is borrowed and opaque. [`fmt::Debug`] redacts the ticket,
/// the session id and the security key; the platform and product strings are
/// harmless build metadata.
pub struct TicketRequest<'a> {
    /// The claimed player id. It is only a claim until the verifier accepts.
    pub player_id: i64,
    /// The opaque ticket bytes supplied by the client.
    pub ticket: &'a [u8],
    /// The client's protocol version word.
    pub protocol_version: u32,
    /// The claimed platform string.
    pub platform: &'a [u8],
    /// The claimed product string.
    pub product_name: &'a [u8],
    /// The opaque session identity.
    pub session_id: &'a [u8],
    /// Whether the two `0x8A` self-check words satisfy
    /// `hash2 = hash1 - 0x0BADF00D`.
    ///
    /// This is a format diagnostic, never proof of identity.
    pub self_check: bool,
}

impl fmt::Debug for TicketRequest<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TicketRequest")
            .field("player_id", &self.player_id)
            .field("ticket", &"<redacted>")
            .field("protocol_version", &self.protocol_version)
            .field("platform", &String::from_utf8_lossy(self.platform))
            .field("product_name", &String::from_utf8_lossy(self.product_name))
            .field("session_id", &"<redacted>")
            .field("self_check", &self.self_check)
            .finish()
    }
}

/// The verifier's decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TicketVerdict {
    /// Accept the join with the authoritative identity.
    Accepted(VerifiedIdentity),
    /// Reject the join with a typed reason.
    Rejected(JoinRejection),
}

/// The caller-supplied ticket authority.
///
/// The verifier is synchronous. An asynchronous auth backend belongs in the
/// caller: it can answer from a cache or reject with
/// [`JoinRejection::InvalidTicket`], and can also call
/// [`ServerSession::reject`] later while the session is still joining.
pub trait TicketVerifier {
    /// Decides whether `request` may join.
    fn verify(&mut self, request: &TicketRequest<'_>) -> TicketVerdict;
}

impl<F> TicketVerifier for F
where
    F: FnMut(&TicketRequest<'_>) -> TicketVerdict,
{
    fn verify(&mut self, request: &TicketRequest<'_>) -> TicketVerdict {
        self(request)
    }
}

impl SubmitTicket {
    /// Builds the borrowed view a verifier receives.
    pub(crate) fn request(&self) -> TicketRequest<'_> {
        TicketRequest {
            player_id: self.player_id(),
            ticket: self.client_ticket(),
            protocol_version: self.protocol_version(),
            platform: self.platform(),
            product_name: self.product_name(),
            session_id: self.session_id(),
            self_check: self.self_check(),
        }
    }
}
