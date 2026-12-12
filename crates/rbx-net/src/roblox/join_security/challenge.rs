//! The `0x9B` challenge-solving seam.
//!
//! A server may send a `0x9B` challenge during the join. The session decodes
//! the body and, when a solver is installed, hands it the decoded
//! [`Challenge`] and sends back whatever complete message the solver returns.
//! The solver owns the challenge semantics: the current rustblox profile
//! answers a fixed word, while the live profile runs the server's program.
//!
//! The solver is opt-in. Without one, the session keeps the plaintext
//! behaviour: a configured [`crate::roblox::ClientConfig::challenge_answer`]
//! is echoed, and no answer fails the join.

use crate::roblox::join_security::SecurityError;
use crate::roblox::messages::Challenge;

/// Resolves one server `0x9B` challenge into the complete client response.
pub trait ChallengeSolver {
    /// Returns the complete message to send (starting with its `0x9B` id).
    ///
    /// `challenge` is the decoded server body. The implementation must not
    /// retain or log it beyond the call.
    ///
    /// # Errors
    ///
    /// Returns a [`SecurityError`] when the program is unsupported or
    /// malformed. The session reports it as
    /// [`crate::roblox::Error::Security`] and fails the join.
    fn solve(&mut self, challenge: &Challenge) -> Result<Vec<u8>, SecurityError>;
}
