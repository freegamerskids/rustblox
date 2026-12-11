//! Binary place and model files (`.rbxl`, `.rbxm`).
//!
//! [`read()`] parses a binary file into the crate's plain [`Tree`](crate::Tree);
//! [`write()`] serializes a tree back into the container. The container only
//! carries class names, serialized property names and values, so no
//! reflection database is required; [`BinaryReader::with_property_types`]
//! additionally uses one to pick the right carrier for values whose wire
//! encodings are shared.
//!
//! The reader is defensive: lengths and counts are untrusted, every access is
//! bounds-checked, and malformed input produces a [`BinaryError`] instead of
//! panicking. Unknown chunks are skipped, and unknown property type IDs cause
//! only the rest of that property chunk to be ignored.
//!
//! # References
//!
//! Binary referents are signed 32-bit values whose null value is `-1`. Because
//! [`Ref`](rbx_variant::Ref) is a nonzero identifier, this module maps binary
//! referent `n` to `Ref(n + 1)` and back. The mapping is internal and survives
//! a read/write round trip unchanged.

mod cframe;
mod chunk;
mod compression;
mod cursor;
mod error;
mod reader;
mod transform;
mod value;
mod writer;

pub use error::{BinaryError, DecompressionError};
pub use reader::{BinaryReader, read};
pub use writer::write;

/// The largest compressed or uncompressed chunk this reader accepts.
///
/// Real files need this much room for a single property payload, but the
/// length fields in the file are untrusted, so the reader refuses anything
/// larger before allocating.
pub const MAX_CHUNK_SIZE: usize = 512 * 1024 * 1024;

/// The largest number of chunks this reader accepts in one file.
pub const MAX_CHUNKS: usize = 1_000_000;

/// The largest number of instances this reader accepts in one file.
pub const MAX_INSTANCES: usize = 16 * 1024 * 1024;
