//! Errors produced by the binary place and model reader and writer.

use std::error::Error;
use std::fmt;

use rbx_variant::{Ref, VariantType};

/// A failure while reading or writing a binary place or model file.
///
/// Every structural problem is reported as one of these variants; malformed
/// input never panics and is never silently reinterpreted.
#[derive(Debug)]
#[non_exhaustive]
pub enum BinaryError {
    /// An underlying I/O error occurred while writing.
    Io(std::io::Error),
    /// The input ended before a complete header, chunk or value.
    UnexpectedEof,
    /// The file does not begin with the binary signature.
    InvalidMagic,
    /// The input starts like an XML place or model file, not a binary one.
    XmlFormat,
    /// The file header declares a version this reader does not support.
    UnsupportedVersion(u16),
    /// A chunk's declared compressed or uncompressed size is too large.
    ChunkTooLarge {
        /// The declared size in bytes.
        declared: u64,
        /// The reader's configured maximum chunk size.
        limit: u64,
    },
    /// The file contains more chunks than the reader accepts.
    TooManyChunks {
        /// The reader's configured maximum chunk count.
        limit: usize,
    },
    /// A compressed chunk could not be decompressed.
    Decompression(DecompressionError),
    /// A chunk was structurally invalid.
    InvalidChunk(&'static str),
    /// The file header was invalid.
    InvalidHeader(&'static str),
    /// An `INST` or `PRNT` chunk was invalid.
    InvalidInstance(&'static str),
    /// A `PROP` chunk or one of its values was invalid.
    InvalidProperty(&'static str),
    /// A [`Tree`](crate::Tree) passed to the writer is inconsistent.
    InvalidTree(&'static str),
    /// A value has no binary encoding.
    UnsupportedValue(VariantType),
    /// A reference cannot be represented as a binary referent.
    UnsupportedReferent(Ref),
    /// A chunk that may appear at most once appeared again.
    DuplicateChunk(&'static str),
    /// The required `END` chunk was never reached.
    MissingEndChunk,
    /// The required `PRNT` chunk is absent.
    MissingParentChunk,
}

impl fmt::Display for BinaryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "I/O error: {error}"),
            Self::UnexpectedEof => formatter.write_str("unexpected end of input"),
            Self::InvalidMagic => formatter.write_str("not a binary Roblox place or model file"),
            Self::XmlFormat => {
                formatter.write_str("XML place and model files are not binary files")
            }
            Self::UnsupportedVersion(version) => {
                write!(formatter, "unsupported binary format version {version}")
            }
            Self::ChunkTooLarge { declared, limit } => {
                write!(formatter, "chunk size {declared} exceeds the limit {limit}")
            }
            Self::TooManyChunks { limit } => {
                write!(formatter, "file contains more than {limit} chunks")
            }
            Self::Decompression(error) => write!(formatter, "decompression failed: {error}"),
            Self::InvalidChunk(reason)
            | Self::InvalidHeader(reason)
            | Self::InvalidInstance(reason)
            | Self::InvalidProperty(reason)
            | Self::InvalidTree(reason) => formatter.write_str(reason),
            Self::UnsupportedValue(ty) => write!(formatter, "{ty:?} has no binary encoding"),
            Self::UnsupportedReferent(referent) => {
                write!(formatter, "referent {} is out of range", referent.get())
            }
            Self::DuplicateChunk(name) => write!(formatter, "duplicate {name} chunk"),
            Self::MissingEndChunk => formatter.write_str("file ends without an END chunk"),
            Self::MissingParentChunk => formatter.write_str("file has no PRNT chunk"),
        }
    }
}

impl Error for BinaryError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Decompression(error) => Some(error),
            _ => None,
        }
    }
}

impl From<std::io::Error> for BinaryError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<DecompressionError> for BinaryError {
    fn from(error: DecompressionError) -> Self {
        Self::Decompression(error)
    }
}

/// Why a compressed chunk payload could not be decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DecompressionError {
    /// A compressed payload was shorter than the four-byte method prefix.
    PayloadTooShort,
    /// The payload was not a valid LZ4 block.
    Lz4,
    /// The payload was not a valid ZSTD frame.
    Zstd,
    /// The decoder produced a different number of bytes than the chunk declares.
    SizeMismatch {
        /// The length expected from the chunk header.
        expected: usize,
        /// The number of bytes the decoder produced.
        actual: usize,
    },
}

impl fmt::Display for DecompressionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PayloadTooShort => formatter.write_str("compressed payload is too short"),
            Self::Lz4 => formatter.write_str("invalid LZ4 block"),
            Self::Zstd => formatter.write_str("invalid ZSTD frame"),
            Self::SizeMismatch { expected, actual } => {
                write!(formatter, "expected {expected} bytes but decoded {actual}")
            }
        }
    }
}

impl Error for DecompressionError {}
