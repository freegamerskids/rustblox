//! Typed errors returned by every decoder and session operation.

use std::fmt;

/// A typed transport error.
///
/// Decoders never panic on malformed input; every malformed byte sequence is
/// reported as one of these variants. All variants are allocation-free apart
/// from the numbers they carry.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// The input ended before a field could be read.
    Truncated {
        /// Bytes the field needed.
        needed: usize,
        /// Bytes that remained.
        remaining: usize,
    },
    /// The 16-byte offline magic was absent or wrong.
    InvalidMagic,
    /// The message ID is not part of the selected profile.
    UnknownPacketId(u8),
    /// The RakNet protocol version is not supported.
    UnsupportedProtocolVersion(u8),
    /// The peer asked for the stock RakNet security branch, which is out of scope.
    UnsupportedSecurity,
    /// An address started with a version other than 4 or 6.
    InvalidAddressVersion(u8),
    /// The input is structurally invalid; the string names the rule.
    Malformed(&'static str),
    /// A declared length or count exceeds a configured policy limit.
    LimitExceeded {
        /// The bounded quantity.
        what: &'static str,
        /// The configured limit.
        limit: usize,
    },
    /// A LEB128 field does not fit 64 bits or runs past the input.
    VarIntOverflow,
    /// A frame's reliability value is 5, 6 or 7 (reserved).
    InvalidReliability(u8),
    /// A frame's ordering channel is greater than 31.
    InvalidChannel(u8),
    /// A datagram flags byte is invalid for the connected phase.
    InvalidDatagramFlags(u8),
    /// An ACK/NAK record tag is neither 0x00 (range) nor 0x01 (single).
    InvalidAckTag(u8),
    /// An ACK/NAK range has `max < min`.
    InvalidAckRange {
        /// Range start.
        min: u32,
        /// Range end.
        max: u32,
    },
    /// A split fragment's count/index pair is invalid.
    InvalidSplit {
        /// Sender-chosen split id.
        id: u16,
        /// Declared fragment count.
        count: u32,
        /// Declared fragment index.
        index: u32,
    },
    /// Two fragments of one split message disagree on reliability, ordering or channel.
    SplitMismatch(&'static str),
    /// The payload needs a compression codec that was compiled out.
    CompressionUnavailable,
    /// A compressed envelope selected an unknown algorithm.
    InvalidCompressionFlag(u8),
    /// A compressed envelope is malformed or produced the wrong size.
    Compression(&'static str),
    /// The operation is not valid in the current session state.
    State(&'static str),
    /// The session has already closed.
    Closed(&'static str),
    /// A timer expired.
    TimedOut(&'static str),
    /// A feature is deliberately unsupported.
    Unsupported(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated { needed, remaining } => {
                write!(
                    f,
                    "truncated input: needed {needed} bytes, {remaining} remain"
                )
            }
            Self::InvalidMagic => f.write_str("invalid offline magic"),
            Self::UnknownPacketId(id) => write!(f, "unknown packet id 0x{id:02X}"),
            Self::UnsupportedProtocolVersion(version) => {
                write!(f, "unsupported RakNet protocol version {version}")
            }
            Self::UnsupportedSecurity => f.write_str("RakNet security is not supported"),
            Self::InvalidAddressVersion(version) => {
                write!(f, "invalid address version {version}")
            }
            Self::Malformed(rule) => write!(f, "malformed input: {rule}"),
            Self::LimitExceeded { what, limit } => {
                write!(f, "{what} exceeds the limit of {limit}")
            }
            Self::VarIntOverflow => f.write_str("LEB128 value overflows 64 bits"),
            Self::InvalidReliability(value) => {
                write!(f, "invalid reliability value {value}")
            }
            Self::InvalidChannel(channel) => {
                write!(f, "ordering channel {channel} is greater than 31")
            }
            Self::InvalidDatagramFlags(flags) => {
                write!(f, "invalid connected datagram flags 0x{flags:02X}")
            }
            Self::InvalidAckTag(tag) => write!(f, "invalid ACK/NAK record tag 0x{tag:02X}"),
            Self::InvalidAckRange { min, max } => {
                write!(f, "inverted ACK/NAK range {min}..={max}")
            }
            Self::InvalidSplit { id, count, index } => {
                write!(f, "invalid split {id}: count {count}, index {index}")
            }
            Self::SplitMismatch(field) => {
                write!(f, "split fragments disagree on {field}")
            }
            Self::CompressionUnavailable => f.write_str("compression codec not compiled in"),
            Self::InvalidCompressionFlag(flag) => {
                write!(f, "unknown compression flag 0x{flag:02X}")
            }
            Self::Compression(reason) => write!(f, "compression error: {reason}"),
            Self::State(reason) => write!(f, "invalid session state: {reason}"),
            Self::Closed(reason) => write!(f, "session closed: {reason}"),
            Self::TimedOut(what) => write!(f, "timed out: {what}"),
            Self::Unsupported(feature) => write!(f, "unsupported: {feature}"),
        }
    }
}

impl std::error::Error for Error {}

/// Result alias used throughout the crate.
pub type Result<T, E = Error> = std::result::Result<T, E>;
