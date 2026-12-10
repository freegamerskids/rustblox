//! Chunk compression: LZ4 blocks and ZSTD frames.
//!
//! The chunk header does not name the compression method. A compressed
//! payload that starts with the ZSTD frame magic is a ZSTD frame; every other
//! compressed payload is a raw LZ4 block whose output size is the chunk's
//! uncompressed length.

use std::borrow::Cow;
use std::io::Read;

use super::MAX_CHUNK_SIZE;
use super::error::{BinaryError, DecompressionError};

/// The four bytes that begin a ZSTD frame.
pub(crate) const ZSTD_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];

/// Decodes a chunk payload.
///
/// `compressed_len == 0` means the payload is stored verbatim and is returned
/// as a borrow. Otherwise the payload is decompressed and checked against
/// `uncompressed_len`.
pub(crate) fn decompress<'a>(
    payload: &'a [u8],
    compressed_len: u32,
    uncompressed_len: u32,
) -> Result<Cow<'a, [u8]>, BinaryError> {
    if compressed_len == 0 {
        return Ok(Cow::Borrowed(payload));
    }
    if payload.len() < 4 {
        return Err(DecompressionError::PayloadTooShort.into());
    }
    let expected = uncompressed_len as usize;
    if payload.starts_with(&ZSTD_MAGIC) {
        Ok(Cow::Owned(decompress_zstd(payload, expected)?))
    } else {
        Ok(Cow::Owned(decompress_lz4(payload, expected)?))
    }
}

fn decompress_lz4(payload: &[u8], expected: usize) -> Result<Vec<u8>, BinaryError> {
    let mut output = vec![0u8; expected];
    match lz4_flex::block::decompress_into(payload, &mut output) {
        Ok(length) if length == expected => Ok(output),
        Ok(length) => Err(DecompressionError::SizeMismatch {
            expected,
            actual: length,
        }
        .into()),
        Err(_) => Err(DecompressionError::Lz4.into()),
    }
}

fn decompress_zstd(payload: &[u8], expected: usize) -> Result<Vec<u8>, BinaryError> {
    let limit = expected as u64 + 1;
    let decoder = ruzstd::decoding::StreamingDecoder::new_with_max_window_size(
        std::io::Cursor::new(payload),
        MAX_CHUNK_SIZE as u64,
    )
    .map_err(|_| DecompressionError::Zstd)?;
    let mut output = Vec::new();
    decoder
        .take(limit)
        .read_to_end(&mut output)
        .map_err(|_| DecompressionError::Zstd)?;
    if output.len() != expected {
        return Err(DecompressionError::SizeMismatch {
            expected,
            actual: output.len(),
        }
        .into());
    }
    Ok(output)
}

/// Compresses a chunk payload into a raw LZ4 block.
pub(crate) fn compress_lz4(payload: &[u8]) -> Vec<u8> {
    lz4_flex::block::compress(payload)
}
