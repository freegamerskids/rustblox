//! Typed errors for the effects crate.

use std::error::Error;
use std::fmt;

/// A request that the effects system cannot satisfy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectError {
    /// An effect with this id already exists in the registry.
    DuplicateId(u64),
    /// A texture has a zero width or height.
    InvalidTextureSize {
        /// Requested width in pixels.
        width: u32,
        /// Requested height in pixels.
        height: u32,
    },
    /// The pixel buffer is not `width * height * 4` bytes long.
    PixelBufferLength {
        /// Required byte count.
        expected: usize,
        /// Supplied byte count.
        actual: usize,
    },
}

impl fmt::Display for EffectError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateId(id) => write!(formatter, "an effect with id {id} already exists"),
            Self::InvalidTextureSize { width, height } => {
                write!(formatter, "a texture cannot be {width} by {height} pixels")
            }
            Self::PixelBufferLength { expected, actual } => {
                write!(
                    formatter,
                    "the pixel buffer needs {expected} bytes but has {actual}"
                )
            }
        }
    }
}

impl Error for EffectError {}
