//! The `0x8A` join-message sealing seam.
//!
//! The live join's submit-ticket body is protected; the plaintext layout is
//! the current profile in [`crate::roblox::messages`]. A [`TicketSealer`]
//! receives the complete plaintext message and returns the complete message
//! that goes on the wire, so the scheme can change the body framing, add a
//! nonce or counter, or keep the id — without the session knowing any of it.
//!
//! The session seals exactly one message per connection: the `0x8A` it builds
//! in [`crate::roblox::ClientSession`] when RakNet reports the connection.
//! `0x90`, `0x92` and `0x8F` are not passed through the sealer.

/// Protects the outbound `0x8A` submit-ticket message.
///
/// The implementation must not log, copy to a non-zeroizing buffer, or retain
/// the plaintext beyond the call. Errors are reported to the session as
/// [`crate::roblox::Error::Security`] and fail the join.
pub trait TicketSealer {
    /// Returns the complete message to send for the complete plaintext
    /// `plaintext` message (starting with its `0x8A` id).
    ///
    /// # Errors
    ///
    /// Returns a [`crate::roblox::join_security::SecurityError`] when the key
    /// material is unavailable or the message cannot be protected.
    fn seal(
        &mut self,
        plaintext: &[u8],
    ) -> Result<Vec<u8>, crate::roblox::join_security::SecurityError>;
}
