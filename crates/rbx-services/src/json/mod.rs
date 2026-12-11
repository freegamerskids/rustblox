//! Canonical JSON encoding and decoding for service values.
//!
//! The rules are specified in `docs/spec/server-services.md` section 8. The
//! encoder is deterministic: object keys are sorted by UTF-8 bytes, numbers
//! use the ECMAScript shortest-round-trip decimal form, and non-finite numbers
//! and buffers use the documented marker objects. The decoder reports errors
//! with one-based byte offsets.

mod base64;
mod decode;
mod encode;
mod number;
mod zstd_frame;

use std::fmt;

use crate::value::UnsupportedType;

pub use decode::decode;
pub use encode::encode;

/// Encodes a value, allowing a top-level nil as the JSON text `null`.
///
/// `JSONEncode` itself rejects a top-level nil, but every service payload
/// (DataStore values, MemoryStore items and messaging messages) accepts one
/// and serialises it as `null`.
pub fn encode_value_or_null(value: &crate::value::Value) -> Result<String, EncodeError> {
    if matches!(value, crate::value::Value::Null) {
        Ok("null".to_owned())
    } else {
        encode(value)
    }
}

/// Formats a finite number using the canonical JSON number rule. This is used
/// for metadata character counting.
pub fn encode_number(value: f64) -> String {
    if value.is_finite() {
        number::format_number(value)
    } else {
        String::new()
    }
}

/// The maximum JSON nesting depth, counting the outermost table as one.
pub const MAX_DEPTH: usize = 400;

/// The maximum raw size of a buffer value.
pub const MAX_BUFFER_BYTES: usize = 52_428_800;

/// A canonical JSON encoding failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EncodeError {
    /// The top-level value was nil.
    TopLevelNil,
    /// A table contained itself.
    Cyclic,
    /// A table key was neither a string nor a finite integer number.
    InvalidTableKeyType,
    /// A value has no JSON representation.
    UnsupportedType(UnsupportedType),
    /// A string or string key was not valid UTF-8.
    InvalidUtf8,
    /// The table nesting exceeded [`MAX_DEPTH`].
    Nesting,
    /// A buffer exceeded [`MAX_BUFFER_BYTES`].
    BufferTooLarge,
}

impl fmt::Display for EncodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TopLevelNil => formatter.write_str("JSONEncode: input may not be nil"),
            Self::Cyclic => formatter.write_str("JSONEncode: cyclic table"),
            Self::InvalidTableKeyType => formatter.write_str("JSONEncode: invalid table key type"),
            Self::UnsupportedType(kind) => {
                write!(formatter, "JSONEncode: unsupported value type {kind}")
            }
            Self::InvalidUtf8 => formatter.write_str("JSONEncode: string is not valid UTF-8"),
            Self::Nesting => formatter.write_str("JSONEncode: table nesting exceeds 400"),
            Self::BufferTooLarge => {
                formatter.write_str("JSONEncode: buffer exceeds the 50 MiB limit")
            }
        }
    }
}

impl std::error::Error for EncodeError {}

/// A canonical JSON decoding failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    /// The input is not valid UTF-8; the offset is the first bad byte.
    InvalidUtf8 {
        /// One-based byte offset.
        offset: usize,
    },
    /// The input ended before the value was complete.
    UnexpectedEnd,
    /// A grammar error at a byte.
    InvalidJson {
        /// One-based byte offset.
        offset: usize,
        /// Short reason text.
        reason: &'static str,
    },
    /// Nesting exceeded [`MAX_DEPTH`] at the opening bracket.
    Nesting {
        /// One-based byte offset.
        offset: usize,
    },
    /// A lone or reversed UTF-16 surrogate pair.
    InvalidSurrogate {
        /// One-based byte offset of the escape.
        offset: usize,
    },
    /// An unescaped control character inside a string.
    ControlCharacter {
        /// One-based byte offset.
        offset: usize,
    },
    /// A number whose magnitude is not finite in binary64.
    NumberOutOfRange {
        /// One-based byte offset of the first digit.
        offset: usize,
    },
    /// A buffer marker whose payload is not a pledged zstd base64 frame.
    InvalidBuffer {
        /// One-based byte offset of the marker's opening brace.
        offset: usize,
    },
}

impl fmt::Display for DecodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedEnd => formatter.write_str("JSONDecode: unexpected end of input"),
            Self::InvalidUtf8 { offset } => {
                write!(formatter, "JSONDecode: invalid UTF-8 at byte {offset}")
            }
            Self::InvalidJson { offset, reason } => {
                write!(
                    formatter,
                    "JSONDecode: invalid JSON at byte {offset}: {reason}"
                )
            }
            Self::Nesting { offset } => {
                write!(
                    formatter,
                    "JSONDecode: nesting exceeds 400 at byte {offset}"
                )
            }
            Self::InvalidSurrogate { offset } => {
                write!(
                    formatter,
                    "JSONDecode: invalid surrogate pair at byte {offset}"
                )
            }
            Self::ControlCharacter { offset } => {
                write!(
                    formatter,
                    "JSONDecode: control character in string at byte {offset}"
                )
            }
            Self::NumberOutOfRange { offset } => {
                write!(
                    formatter,
                    "JSONDecode: number out of range at byte {offset}"
                )
            }
            Self::InvalidBuffer { offset } => {
                write!(formatter, "JSONDecode: invalid buffer at byte {offset}")
            }
        }
    }
}

impl std::error::Error for DecodeError {}

#[cfg(test)]
mod tests;
