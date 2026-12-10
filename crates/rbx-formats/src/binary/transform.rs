//! Bit transforms and stream helpers used by the binary value encodings.
//!
//! The container mixes little-endian raw fields with big-endian transformed
//! fields. The transforms here are bit permutations, never numeric
//! conversions: signed integers use the zigzag (sign-bit fold) transform and
//! many `f32` streams use the one-bit rotation.

use super::cursor::Cursor;
use super::error::BinaryError;

/// Folds the sign bit of a signed 32-bit integer into its least significant bit.
pub(crate) const fn zigzag_i32(value: i32) -> u32 {
    ((value << 1) ^ (value >> 31)) as u32
}

/// Reverses [`zigzag_i32`].
pub(crate) const fn unzigzag_i32(value: u32) -> i32 {
    ((value >> 1) as i32) ^ -((value & 1) as i32)
}

/// Folds the sign bit of a signed 64-bit integer into its least significant bit.
pub(crate) const fn zigzag_i64(value: i64) -> u64 {
    ((value << 1) ^ (value >> 63)) as u64
}

/// Reverses [`zigzag_i64`].
pub(crate) const fn unzigzag_i64(value: u64) -> i64 {
    ((value >> 1) as i64) ^ -((value & 1) as i64)
}

/// Rotates an `f32` bit pattern one bit to the left.
pub(crate) const fn rotl1(bits: u32) -> u32 {
    bits.rotate_left(1)
}

/// Reverses [`rotl1`].
pub(crate) const fn rotr1(bits: u32) -> u32 {
    bits.rotate_right(1)
}

/// Writes an interleaved component stream.
///
/// `byte(value, column)` returns byte `column` of value `value`, with column
/// zero being the most significant byte. The output holds all first bytes,
/// then all second bytes, and so on.
pub(crate) fn write_interleaved(
    out: &mut Vec<u8>,
    value_count: usize,
    width: usize,
    mut byte: impl FnMut(usize, usize) -> u8,
) {
    out.reserve(value_count.saturating_mul(width));
    for column in 0..width {
        for value in 0..value_count {
            out.push(byte(value, column));
        }
    }
}

/// Reads an interleaved component stream into record-major bytes.
pub(crate) fn read_interleaved(
    cursor: &mut Cursor<'_>,
    value_count: usize,
    width: usize,
) -> Result<Vec<u8>, BinaryError> {
    let length = value_count
        .checked_mul(width)
        .ok_or(BinaryError::UnexpectedEof)?;
    let data = cursor.take(length)?;
    let mut out = vec![0u8; length];
    for column in 0..width {
        for value in 0..value_count {
            out[value * width + column] = data[column * value_count + value];
        }
    }
    Ok(out)
}

/// Writes a big-endian interleaved `u32` stream.
pub(crate) fn write_u32_stream(out: &mut Vec<u8>, values: &[u32]) {
    write_interleaved(out, values.len(), 4, |value, column| {
        (values[value] >> (24 - 8 * column)) as u8
    });
}

/// Reads a big-endian interleaved `u32` stream.
pub(crate) fn read_u32_stream(
    cursor: &mut Cursor<'_>,
    value_count: usize,
) -> Result<Vec<u32>, BinaryError> {
    let length = value_count
        .checked_mul(4)
        .ok_or(BinaryError::UnexpectedEof)?;
    let bytes = cursor.take(length)?;
    let mut out = Vec::with_capacity(value_count);
    for value in 0..value_count {
        out.push(u32::from_be_bytes([
            bytes[value],
            bytes[value_count + value],
            bytes[2 * value_count + value],
            bytes[3 * value_count + value],
        ]));
    }
    Ok(out)
}

/// Writes a big-endian interleaved `u64` stream.
pub(crate) fn write_u64_stream(out: &mut Vec<u8>, values: &[u64]) {
    write_interleaved(out, values.len(), 8, |value, column| {
        (values[value] >> (56 - 8 * column)) as u8
    });
}

/// Reads a big-endian interleaved `u64` stream.
pub(crate) fn read_u64_stream(
    cursor: &mut Cursor<'_>,
    value_count: usize,
) -> Result<Vec<u64>, BinaryError> {
    let length = value_count
        .checked_mul(8)
        .ok_or(BinaryError::UnexpectedEof)?;
    let bytes = cursor.take(length)?;
    let mut out = Vec::with_capacity(value_count);
    for value in 0..value_count {
        let mut element = [0u8; 8];
        for (column, byte) in element.iter_mut().enumerate() {
            *byte = bytes[column * value_count + value];
        }
        out.push(u64::from_be_bytes(element));
    }
    Ok(out)
}

/// Writes a rotated-`f32` component stream.
pub(crate) fn write_f32_stream(out: &mut Vec<u8>, values: &[f32]) {
    let bits: Vec<u32> = values.iter().map(|value| rotl1(value.to_bits())).collect();
    write_u32_stream(out, &bits);
}

/// Reads a rotated-`f32` component stream.
pub(crate) fn read_f32_stream(
    cursor: &mut Cursor<'_>,
    value_count: usize,
) -> Result<Vec<f32>, BinaryError> {
    let bits = read_u32_stream(cursor, value_count)?;
    Ok(bits
        .into_iter()
        .map(|bits| f32::from_bits(rotr1(bits)))
        .collect())
}

/// Writes a referent array: delta, zigzag, big-endian, interleaved.
pub(crate) fn write_referents(out: &mut Vec<u8>, referents: &[i32]) {
    let mut previous = 0i32;
    let mut transformed = Vec::with_capacity(referents.len());
    for &referent in referents {
        transformed.push(zigzag_i32(referent.wrapping_sub(previous)));
        previous = referent;
    }
    write_u32_stream(out, &transformed);
}

/// Reads a referent array, accumulating deltas with wrapping arithmetic.
pub(crate) fn read_referents(
    cursor: &mut Cursor<'_>,
    referent_count: usize,
) -> Result<Vec<i32>, BinaryError> {
    let transformed = read_u32_stream(cursor, referent_count)?;
    let mut previous = 0i32;
    let mut out = Vec::with_capacity(referent_count);
    for value in transformed {
        previous = previous.wrapping_add(unzigzag_i32(value));
        out.push(previous);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        text.split_whitespace()
            .map(|byte| u8::from_str_radix(byte, 16).expect("test hex byte"))
            .collect()
    }

    fn encode_i32_stream(values: &[i32]) -> Vec<u8> {
        let transformed: Vec<u32> = values.iter().copied().map(zigzag_i32).collect();
        let mut out = Vec::new();
        write_u32_stream(&mut out, &transformed);
        out
    }

    fn encode_i64_stream(values: &[i64]) -> Vec<u8> {
        let transformed: Vec<u64> = values.iter().copied().map(zigzag_i64).collect();
        let mut out = Vec::new();
        write_u64_stream(&mut out, &transformed);
        out
    }

    #[test]
    fn zigzag_i32_round_trips_every_extreme() {
        for value in [0, -1, 1, 2, -3, i32::MAX, i32::MIN, -2] {
            assert_eq!(unzigzag_i32(zigzag_i32(value)), value);
        }
    }

    #[test]
    fn zigzag_i64_round_trips_every_extreme() {
        for value in [0, -1, 1, 2, -3, i64::MAX, i64::MIN, -2] {
            assert_eq!(unzigzag_i64(zigzag_i64(value)), value);
        }
    }

    #[test]
    fn vector_7_2_1_zigzag_i32() {
        let encoded = encode_i32_stream(&[0, -1, 2, -3]);
        assert_eq!(
            encoded,
            hex("00 00 00 00 00 00 00 00 00 00 00 00 00 01 04 05")
        );
        let mut cursor = Cursor::new(&encoded);
        let decoded: Vec<i32> = read_u32_stream(&mut cursor, 4)
            .expect("stream")
            .into_iter()
            .map(unzigzag_i32)
            .collect();
        assert_eq!(decoded, [0, -1, 2, -3]);
    }

    #[test]
    fn vector_7_2_2_zigzag_i64() {
        let encoded = encode_i64_stream(&[0, -1, 2, -3]);
        assert_eq!(
            encoded,
            hex("00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 \
                 00 00 00 00 00 00 00 00 00 00 00 00 00 01 04 05")
        );
        let mut cursor = Cursor::new(&encoded);
        let decoded: Vec<i64> = read_u64_stream(&mut cursor, 4)
            .expect("stream")
            .into_iter()
            .map(unzigzag_i64)
            .collect();
        assert_eq!(decoded, [0, -1, 2, -3]);
    }

    #[test]
    fn vector_7_2_3_rotated_f32() {
        let values = [0.0f32, 1.0, -1.0, 0.5, -0.15625];
        let mut encoded = Vec::new();
        write_f32_stream(&mut encoded, &values);
        assert_eq!(
            encoded,
            hex("00 7F 7F 7E 7C 00 00 00 00 40 00 00 00 00 00 00 00 01 00 01")
        );
        let mut cursor = Cursor::new(&encoded);
        let decoded = read_f32_stream(&mut cursor, 5).expect("stream");
        for (actual, expected) in decoded.iter().zip(values) {
            assert_eq!(actual.to_bits(), expected.to_bits());
        }
    }

    #[test]
    fn vector_7_2_3_float_rotation_table() {
        let cases: [(f32, u32, [u8; 4]); 10] = [
            (0.0, 0x0000_0000, [0x00, 0x00, 0x00, 0x00]),
            (1.0, 0x3F80_0000, [0x7F, 0x00, 0x00, 0x00]),
            (-1.0, 0xBF80_0000, [0x7F, 0x00, 0x00, 0x01]),
            (0.5, 0x3F00_0000, [0x7E, 0x00, 0x00, 0x00]),
            (-0.15625, 0xBE20_0000, [0x7C, 0x40, 0x00, 0x01]),
            (2.0, 0x4000_0000, [0x80, 0x00, 0x00, 0x00]),
            (3.0, 0x4040_0000, [0x80, 0x80, 0x00, 0x00]),
            (4.0, 0x4080_0000, [0x81, 0x00, 0x00, 0x00]),
            (5.0, 0x40A0_0000, [0x81, 0x40, 0x00, 0x00]),
            (6.0, 0x40C0_0000, [0x81, 0x80, 0x00, 0x00]),
        ];
        for (value, bits, bytes) in cases {
            assert_eq!(value.to_bits(), bits);
            assert_eq!(rotl1(bits).to_be_bytes(), bytes);
            assert_eq!(rotr1(rotl1(bits)), bits);
        }
    }

    #[test]
    fn vector_7_2_4_interleaving_three_u32() {
        let mut encoded = Vec::new();
        write_u32_stream(&mut encoded, &[0x0102_0304, 0x1112_1314, 0x2122_2324]);
        assert_eq!(encoded, hex("01 11 21 02 12 22 03 13 23 04 14 24"));
        let mut cursor = Cursor::new(&encoded);
        assert_eq!(
            read_u32_stream(&mut cursor, 3).expect("stream"),
            [0x0102_0304, 0x1112_1314, 0x2122_2324]
        );
    }

    #[test]
    fn vector_7_2_5_referent_array() {
        let mut encoded = Vec::new();
        write_referents(&mut encoded, &[7, 5, -1, 5]);
        assert_eq!(
            encoded,
            hex("00 00 00 00 00 00 00 00 00 00 00 00 0E 03 0B 0C")
        );
        let mut cursor = Cursor::new(&encoded);
        assert_eq!(
            read_referents(&mut cursor, 4).expect("referents"),
            [7, 5, -1, 5]
        );
    }

    #[test]
    fn referent_accumulation_wraps_instead_of_panicking() {
        let mut encoded = Vec::new();
        write_referents(&mut encoded, &[i32::MIN, i32::MAX, -1]);
        let mut cursor = Cursor::new(&encoded);
        assert_eq!(
            read_referents(&mut cursor, 3).expect("referents"),
            [i32::MIN, i32::MAX, -1]
        );
    }

    #[test]
    fn truncated_stream_is_an_error() {
        let bytes = [0u8; 6];
        let mut cursor = Cursor::new(&bytes);
        assert!(matches!(
            read_u32_stream(&mut cursor, 2),
            Err(BinaryError::UnexpectedEof)
        ));
    }
}
