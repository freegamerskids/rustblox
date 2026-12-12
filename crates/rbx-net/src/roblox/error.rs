//! Typed errors and rejection outcomes for the Roblox session layer.
//!
//! Decoders never panic on malformed input: every byte sequence is either
//! accepted or reported as a [`DecodeError`]. Session operations add state,
//! transport and rejection failures on top through [`Error`].
//!
//! A join can also end in a [`JoinRejection`]. The enum is the typed form of
//! the rejection paths listed in `docs/spec/net-transport-roblox.md` section
//! 8.10. Its reason codes are rustblox-local (`[INFERENCE]`): the spec only
//! sources code `257` for an authentication failure, so every other code here
//! is a local policy value carried in the stock `0x15` disconnect.

use std::fmt;
use std::io::ErrorKind;

use rbx_raknet::Rejection;
use rbx_raknet::error::Error as RakNetError;

/// A malformed session message.
///
/// Every decoder returns this instead of panicking, and every length is checked
/// against the remaining bytes and the configured [`JoinLimits`] before a
/// buffer is allocated.
///
/// [`JoinLimits`]: crate::roblox::messages::JoinLimits
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DecodeError {
    /// The input ended before a field could be read.
    Truncated {
        /// Bytes the field still needed.
        needed: usize,
        /// Bytes that remained.
        remaining: usize,
    },
    /// The decoder finished before the input did.
    TrailingBytes {
        /// Bytes that were left over.
        remaining: usize,
    },
    /// The message started with an id the decoder did not expect.
    UnexpectedId {
        /// The id the decoder required.
        expected: u8,
        /// The id that was found.
        found: u8,
    },
    /// A field was structurally invalid; the string names the rule.
    InvalidField(&'static str),
    /// A text field was not valid UTF-8.
    InvalidUtf8,
    /// A declared length or count exceeded its policy cap.
    LimitExceeded {
        /// The bounded quantity.
        field: &'static str,
        /// The configured cap.
        limit: usize,
    },
    /// A nested envelope is understood but its codec is compiled out.
    Unsupported(&'static str),
    /// A nested [`rbx_raknet`] codec error.
    Codec(RakNetError),
}

impl From<RakNetError> for DecodeError {
    fn from(error: RakNetError) -> Self {
        match error {
            RakNetError::Truncated { needed, remaining } => Self::Truncated { needed, remaining },
            RakNetError::Malformed(rule) => Self::InvalidField(rule),
            RakNetError::LimitExceeded { what, limit } => {
                Self::LimitExceeded { field: what, limit }
            }
            other => Self::Codec(other),
        }
    }
}

impl fmt::Display for DecodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated { needed, remaining } => write!(
                formatter,
                "truncated message: needed {needed} bytes, {remaining} remain"
            ),
            Self::TrailingBytes { remaining } => {
                write!(formatter, "{remaining} trailing bytes after the message")
            }
            Self::UnexpectedId { expected, found } => {
                write!(
                    formatter,
                    "expected message id 0x{expected:02X}, found 0x{found:02X}"
                )
            }
            Self::InvalidField(rule) => write!(formatter, "invalid field: {rule}"),
            Self::InvalidUtf8 => formatter.write_str("text field is not valid UTF-8"),
            Self::LimitExceeded { field, limit } => {
                write!(formatter, "{field} exceeds the limit of {limit} bytes")
            }
            Self::Unsupported(what) => write!(formatter, "{what} is not supported"),
            Self::Codec(error) => write!(formatter, "codec error: {error}"),
        }
    }
}

impl std::error::Error for DecodeError {}

/// A failure of the datagram transport.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TransportError {
    /// The operating system refused a socket operation.
    Io {
        /// The [`ErrorKind`] reported by the OS.
        kind: ErrorKind,
        /// The OS message, for diagnostics only.
        message: String,
    },
    /// The transport was closed locally and cannot carry datagrams.
    Closed,
    /// An address cannot be represented by this transport.
    UnsupportedAddress,
    /// A join security step failed while the transport was rewriting a
    /// datagram.
    Security(crate::roblox::join_security::SecurityError),
    /// The RtcIo/QUIC transport failed while carrying a datagram.
    ///
    /// The message is the transport's redacted diagnostic; it never contains
    /// a token or an exporter key.
    Rtcio(String),
}

impl From<std::io::Error> for TransportError {
    fn from(error: std::io::Error) -> Self {
        Self::Io {
            kind: error.kind(),
            message: error.to_string(),
        }
    }
}

impl fmt::Display for TransportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { kind, message } => {
                write!(formatter, "transport I/O error ({kind:?}): {message}")
            }
            Self::Closed => formatter.write_str("transport is closed"),
            Self::UnsupportedAddress => {
                formatter.write_str("transport cannot represent the address")
            }
            Self::Security(error) => write!(formatter, "join security error: {error}"),
            Self::Rtcio(message) => write!(formatter, "RtcIo transport error: {message}"),
        }
    }
}

impl std::error::Error for TransportError {}

/// A typed reason a join or session was rejected.
///
/// The transport spec names the wire paths (section 8.10) but leaves most
/// reason codes server-defined. Rustblox uses the codes below for the paths it
/// distinguishes; `257` is the only publicly sourced authentication code and
/// maps to [`JoinRejection::InvalidTicket`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum JoinRejection {
    /// The supplied ticket has expired.
    ExpiredTicket,
    /// The supplied ticket is invalid or was not issued to the claimed player.
    InvalidTicket,
    /// The peer's application protocol version does not match.
    VersionMismatch,
    /// The server has no free connection slot.
    ServerFull,
    /// The peer is banned from the server.
    Banned,
    /// The RakNet product password does not match.
    InvalidPassword,
    /// The `0x9B` challenge was not answered or the answer was wrong.
    ChallengeFailed,
    /// The join did not reach the schema/globals exchange in time.
    Timeout,
    /// The peer violated the session's message ordering.
    ProtocolViolation,
    /// A server-defined reason code that rustblox does not interpret.
    Other(i32),
}

impl JoinRejection {
    /// The reason code carried in the `0x15` disconnect.
    ///
    /// These codes are rustblox-local policy (`[INFERENCE]`) except for
    /// [`JoinRejection::InvalidTicket`]'s fallback reading of `257`.
    pub const fn reason_code(self) -> i32 {
        match self {
            Self::ExpiredTicket => 0x0201,
            Self::InvalidTicket => 0x0202,
            Self::VersionMismatch => 0x0203,
            Self::ServerFull => 0x0204,
            Self::Banned => 0x0205,
            Self::InvalidPassword => 0x0206,
            Self::ChallengeFailed => 0x0207,
            Self::Timeout => 0x0208,
            Self::ProtocolViolation => 0x0209,
            Self::Other(code) => code,
        }
    }

    /// The human-readable message sent in a `0x98` kick.
    pub const fn message(self) -> &'static str {
        match self {
            Self::ExpiredTicket => "join ticket expired",
            Self::InvalidTicket => "join ticket is invalid",
            Self::VersionMismatch => "protocol version mismatch",
            Self::ServerFull => "server is full",
            Self::Banned => "banned from this server",
            Self::InvalidPassword => "invalid product password",
            Self::ChallengeFailed => "challenge answer rejected",
            Self::Timeout => "join timed out",
            Self::ProtocolViolation => "protocol violation",
            Self::Other(_) => "join rejected",
        }
    }

    /// Maps a wire reason code to a typed rejection, if it is one.
    ///
    /// Zero is an orderly close, not a rejection. Code `257` is the only
    /// publicly sourced authentication code; every non-zero unknown code is
    /// still returned as [`JoinRejection::Other`] so a caller can log it.
    pub const fn from_reason_code(code: i32) -> Option<Self> {
        match code {
            0 => None,
            0x0201 => Some(Self::ExpiredTicket),
            0x0202 => Some(Self::InvalidTicket),
            0x0203 => Some(Self::VersionMismatch),
            0x0204 => Some(Self::ServerFull),
            0x0205 => Some(Self::Banned),
            0x0206 => Some(Self::InvalidPassword),
            0x0207 => Some(Self::ChallengeFailed),
            0x0208 => Some(Self::Timeout),
            0x0209 => Some(Self::ProtocolViolation),
            // The single publicly sourced authentication failure code.
            257 => Some(Self::InvalidTicket),
            other => Some(Self::Other(other)),
        }
    }

    /// Maps a RakNet offline rejection to a typed join rejection.
    pub const fn from_offline(rejection: Rejection) -> Self {
        match rejection {
            Rejection::NoFreeIncomingConnections => Self::ServerFull,
            Rejection::Banned => Self::Banned,
            Rejection::InvalidPassword => Self::InvalidPassword,
            Rejection::ConnectionAttemptFailed => Self::ProtocolViolation,
            Rejection::AlreadyConnected { .. } => Self::ProtocolViolation,
        }
    }

    /// Maps a RakNet disconnect reason to a typed rejection when one applies.
    pub fn from_disconnect_reason(reason: &rbx_raknet::DisconnectReason) -> Option<Self> {
        match reason {
            rbx_raknet::DisconnectReason::Rejected(rejection) => {
                Some(Self::from_offline(*rejection))
            }
            rbx_raknet::DisconnectReason::IncompatibleProtocol { .. } => {
                Some(Self::VersionMismatch)
            }
            rbx_raknet::DisconnectReason::Remote { reason } => {
                reason.and_then(Self::from_reason_code)
            }
            rbx_raknet::DisconnectReason::Timeout => Some(Self::Timeout),
            rbx_raknet::DisconnectReason::Local { .. }
            | rbx_raknet::DisconnectReason::HandshakeFailed(_) => None,
        }
    }
}

impl fmt::Display for JoinRejection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.message())
    }
}

/// Any failure of a session operation.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// A session message was malformed.
    Decode(DecodeError),
    /// The RakNet layer reported an error.
    RakNet(RakNetError),
    /// The datagram transport failed.
    Transport(TransportError),
    /// The operation is not valid in the current state.
    State(&'static str),
    /// A length would exceed a policy cap while encoding.
    LimitExceeded {
        /// The bounded quantity.
        field: &'static str,
        /// The configured cap.
        limit: usize,
    },
    /// A nested envelope needs a codec that this build does not include.
    Unsupported(&'static str),
    /// The session has closed.
    Closed,
    /// The join was rejected with a typed reason.
    Rejected(JoinRejection),
    /// A join-data schema, record or value was invalid.
    Join(crate::roblox::join::JoinError),
    /// A `0x85` physics message was invalid or could not be encoded.
    Physics(crate::roblox::physics::PhysicsError),
    /// A specialised visual or network-state property update was invalid.
    Visual(crate::roblox::visual::VisualError),
    /// A remote event or remote function message was invalid.
    Remote(crate::roblox::remote::RemoteError),
    /// A live join security step failed.
    Security(crate::roblox::join_security::SecurityError),
}

impl From<DecodeError> for Error {
    fn from(error: DecodeError) -> Self {
        Self::Decode(error)
    }
}

impl From<RakNetError> for Error {
    fn from(error: RakNetError) -> Self {
        Self::RakNet(error)
    }
}

impl From<TransportError> for Error {
    fn from(error: TransportError) -> Self {
        Self::Transport(error)
    }
}

impl From<crate::roblox::join::JoinError> for Error {
    fn from(error: crate::roblox::join::JoinError) -> Self {
        Self::Join(error)
    }
}

impl From<crate::roblox::physics::PhysicsError> for Error {
    fn from(error: crate::roblox::physics::PhysicsError) -> Self {
        Self::Physics(error)
    }
}

impl From<crate::roblox::visual::VisualError> for Error {
    fn from(error: crate::roblox::visual::VisualError) -> Self {
        Self::Visual(error)
    }
}

impl From<crate::roblox::join_security::SecurityError> for Error {
    fn from(error: crate::roblox::join_security::SecurityError) -> Self {
        Self::Security(error)
    }
}

impl From<crate::roblox::remote::RemoteError> for Error {
    fn from(error: crate::roblox::remote::RemoteError) -> Self {
        Self::Remote(error)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Decode(error) => write!(formatter, "{error}"),
            Self::RakNet(error) => write!(formatter, "RakNet error: {error}"),
            Self::Transport(error) => write!(formatter, "{error}"),
            Self::State(rule) => write!(formatter, "invalid session state: {rule}"),
            Self::LimitExceeded { field, limit } => {
                write!(formatter, "{field} exceeds the limit of {limit} bytes")
            }
            Self::Unsupported(what) => write!(formatter, "{what} is not supported"),
            Self::Closed => formatter.write_str("session is closed"),
            Self::Rejected(rejection) => write!(formatter, "join rejected: {rejection}"),
            Self::Join(error) => write!(formatter, "join data error: {error}"),
            Self::Physics(error) => write!(formatter, "physics error: {error}"),
            Self::Visual(error) => write!(formatter, "specialised property error: {error}"),
            Self::Remote(error) => write!(formatter, "remote error: {error}"),
            Self::Security(error) => write!(formatter, "join security error: {error}"),
        }
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejection_codes_are_stable() {
        assert_eq!(JoinRejection::ExpiredTicket.reason_code(), 0x0201);
        assert_eq!(JoinRejection::InvalidTicket.reason_code(), 0x0202);
        assert_eq!(JoinRejection::VersionMismatch.reason_code(), 0x0203);
        assert_eq!(JoinRejection::ServerFull.reason_code(), 0x0204);
        assert_eq!(JoinRejection::Banned.reason_code(), 0x0205);
        assert_eq!(JoinRejection::InvalidPassword.reason_code(), 0x0206);
        assert_eq!(JoinRejection::ChallengeFailed.reason_code(), 0x0207);
        assert_eq!(JoinRejection::Timeout.reason_code(), 0x0208);
        assert_eq!(JoinRejection::ProtocolViolation.reason_code(), 0x0209);
        assert_eq!(JoinRejection::Other(9).reason_code(), 9);
    }

    #[test]
    fn reason_codes_map_back_to_typed_outcomes() {
        assert_eq!(JoinRejection::from_reason_code(0), None);
        assert_eq!(
            JoinRejection::from_reason_code(0x0201),
            Some(JoinRejection::ExpiredTicket)
        );
        // The only publicly sourced authentication failure code.
        assert_eq!(
            JoinRejection::from_reason_code(257),
            Some(JoinRejection::InvalidTicket)
        );
        assert_eq!(
            JoinRejection::from_reason_code(0x0123),
            Some(JoinRejection::Other(0x0123))
        );
    }

    #[test]
    fn offline_rejections_map_to_typed_outcomes() {
        assert_eq!(
            JoinRejection::from_offline(Rejection::NoFreeIncomingConnections),
            JoinRejection::ServerFull
        );
        assert_eq!(
            JoinRejection::from_offline(Rejection::Banned),
            JoinRejection::Banned
        );
        assert_eq!(
            JoinRejection::from_offline(Rejection::InvalidPassword),
            JoinRejection::InvalidPassword
        );
    }
}
