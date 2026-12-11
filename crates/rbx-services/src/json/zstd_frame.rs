//! Minimal deterministic zstd frame writer and a bounded reader.
//!
//! The canonical buffer marker only requires a valid zstd frame that pledges
//! its content size; the compressed bytes themselves are explicitly not fixed
//! by the spec. The writer therefore emits a valid frame built from raw and
//! run-length blocks: it is deterministic, needs no C dependency, and the
//! decoder accepts any conforming frame from another encoder.
//!
//! The reader uses `ruzstd` for parsing and enforces the two rules the marker
//! needs: a pledged content size and at most 50 MiB of output.

use std::io::Read;

/// The zstd frame magic number.
const MAGIC: [u8; 4] = [0x28, 0xb5, 0x2f, 0xfd];
/// The largest block size in a frame with a 128 KiB window.
const MAX_BLOCK: usize = 131_072;
/// Output cap for buffer markers.
const MAX_OUTPUT: usize = 52_428_800;

/// Encodes `data` as a valid zstd frame with a pledged content size.
pub fn encode(data: &[u8]) -> Vec<u8> {
    let content_size = u32::try_from(data.len()).expect("callers cap buffers below 4 GiB");
    let mut output = Vec::with_capacity(data.len() + 32);
    output.extend_from_slice(&MAGIC);
    // Frame header descriptor: FCS field is four bytes, no single segment,
    // no checksum and no dictionary.
    output.push(0x80);
    // Window descriptor: exponent 7, mantissa 0 => 128 KiB window.
    output.push(0x38);
    output.extend_from_slice(&content_size.to_le_bytes());

    if data.is_empty() {
        write_block_header(&mut output, true, 0, 0);
        return output;
    }
    let block_count = data.len().div_ceil(MAX_BLOCK);
    for (index, chunk) in data.chunks(MAX_BLOCK).enumerate() {
        let last = index + 1 == block_count;
        if chunk.len() > 3 && chunk.iter().all(|byte| *byte == chunk[0]) {
            write_block_header(&mut output, last, 1, chunk.len() as u32);
            output.push(chunk[0]);
        } else {
            write_block_header(&mut output, last, 0, chunk.len() as u32);
            output.extend_from_slice(chunk);
        }
    }
    output
}

fn write_block_header(output: &mut Vec<u8>, last: bool, block_type: u32, size: u32) {
    let header = u32::from(last) | (block_type << 1) | (size << 3);
    output.extend_from_slice(&header.to_le_bytes()[..3]);
}

/// Decodes one full zstd frame with a pledged content size.
///
/// Returns `None` for any malformed frame, a frame without a content size, or
/// output above the buffer limit.
pub fn decode(frame: &[u8]) -> Option<Vec<u8>> {
    use ruzstd::decoding::StreamingDecoder;

    let expected = pledged_content_size(frame)?;
    if expected > MAX_OUTPUT as u64 {
        return None;
    }
    let mut decoder = StreamingDecoder::new(frame).ok()?;
    let mut output = Vec::with_capacity(expected as usize);
    {
        let mut limited = (&mut decoder).take(MAX_OUTPUT as u64 + 1);
        limited.read_to_end(&mut output).ok()?;
    }
    if output.len() as u64 != expected || output.len() > MAX_OUTPUT {
        return None;
    }
    if !decoder.get_ref().is_empty() {
        return None;
    }
    Some(output)
}

/// Parses just enough of the frame header to require and read a pledged
/// content size.
fn pledged_content_size(frame: &[u8]) -> Option<u64> {
    if frame.len() < 5 || frame[..4] != MAGIC {
        return None;
    }
    let descriptor = frame[4];
    let content_size_flag = descriptor >> 6;
    let single_segment = descriptor & 0x20 != 0;
    let dictionary_flag = descriptor & 0x03;
    let mut position = 5;
    if !single_segment {
        position += 1;
    }
    let dictionary_bytes = match dictionary_flag {
        0 => 0,
        1 => 1,
        2 => 2,
        _ => 4,
    };
    position += dictionary_bytes;
    let content_size_bytes = match content_size_flag {
        0 => {
            if single_segment {
                1
            } else {
                0
            }
        }
        1 => 2,
        2 => 4,
        _ => 8,
    };
    if content_size_bytes == 0 || position + content_size_bytes > frame.len() {
        return None;
    }
    let mut size = 0u64;
    for index in 0..content_size_bytes {
        size |= u64::from(frame[position + index]) << (8 * index);
    }
    if content_size_bytes == 2 {
        size += 256;
    }
    Some(size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_raw_and_runs() {
        let inputs: [&[u8]; 5] = [
            b"",
            b"rustblox",
            b"hello",
            &[7u8; 200_000],
            b"HelloFromRobloxHelloFromRobloxHelloFromRobloxHelloFromRoblox",
        ];
        for input in inputs {
            let frame = encode(input);
            assert_eq!(decode(&frame).as_deref(), Some(input));
        }
    }

    #[test]
    fn rejects_unpledged_frames() {
        // A frame header with neither single segment nor an FCS field.
        let frame = [0x28, 0xb5, 0x2f, 0xfd, 0x00, 0x00, 0x01, 0x00, 0x00];
        assert!(decode(&frame).is_none());
    }

    #[test]
    fn rejects_garbage() {
        assert!(decode(b"not a frame").is_none());
    }
}
