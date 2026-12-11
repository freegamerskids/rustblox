//! Byte-aligned reading and writing helpers shared by the codecs.
//!
//! RakNet headers mix big-endian fields with little-endian `u24` values, so
//! the reader and writer expose both explicitly. Every read is bounds-checked
//! and returns a typed error.

use crate::Limits;
use crate::error::{Error, Result};

/// A bounds-checked cursor over a byte slice.
#[derive(Debug, Clone)]
pub struct Reader<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    /// Creates a reader over `data`.
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }

    /// Bytes consumed so far.
    pub fn position(&self) -> usize {
        self.position
    }

    /// Bytes left.
    pub fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.position)
    }

    /// True when no bytes are left.
    pub fn is_empty(&self) -> bool {
        self.remaining() == 0
    }

    /// The unconsumed remainder.
    pub fn rest(&self) -> &'a [u8] {
        &self.data[self.position..]
    }

    /// Reads one byte.
    pub fn u8(&mut self) -> Result<u8> {
        let byte = *self.data.get(self.position).ok_or(Error::Truncated {
            needed: 1,
            remaining: 0,
        })?;
        self.position += 1;
        Ok(byte)
    }

    /// Reads `len` bytes.
    pub fn bytes(&mut self, len: usize) -> Result<&'a [u8]> {
        let end = self
            .position
            .checked_add(len)
            .ok_or(Error::Malformed("byte count overflows the address space"))?;
        if end > self.data.len() {
            return Err(Error::Truncated {
                needed: len,
                remaining: self.remaining(),
            });
        }
        let slice = &self.data[self.position..end];
        self.position = end;
        Ok(slice)
    }

    /// Skips `len` bytes.
    pub fn skip(&mut self, len: usize) -> Result<()> {
        self.bytes(len).map(|_| ())
    }

    /// Reads a big-endian `u16`.
    pub fn u16_be(&mut self) -> Result<u16> {
        let bytes = self.bytes(2)?;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    /// Reads a little-endian `u16`.
    pub fn u16_le(&mut self) -> Result<u16> {
        let bytes = self.bytes(2)?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    /// Reads a big-endian `u24` into the low 24 bits of a `u32`.
    pub fn u24_be(&mut self) -> Result<u32> {
        let bytes = self.bytes(3)?;
        Ok(u32::from_be_bytes([0, bytes[0], bytes[1], bytes[2]]))
    }

    /// Reads a little-endian `u24` into the low 24 bits of a `u32`.
    pub fn u24_le(&mut self) -> Result<u32> {
        let bytes = self.bytes(3)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], 0]))
    }

    /// Reads a big-endian `u32`.
    pub fn u32_be(&mut self) -> Result<u32> {
        let bytes = self.bytes(4)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    /// Reads a little-endian `u32`.
    pub fn u32_le(&mut self) -> Result<u32> {
        let bytes = self.bytes(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    /// Reads a big-endian `u64`.
    pub fn u64_be(&mut self) -> Result<u64> {
        let bytes = self.bytes(8)?;
        let mut array = [0u8; 8];
        array.copy_from_slice(bytes);
        Ok(u64::from_be_bytes(array))
    }

    /// Reads a big-endian `i32`.
    pub fn i32_be(&mut self) -> Result<i32> {
        self.u32_be().map(|value| value as i32)
    }

    /// Reads an unsigned LEB128 value that must fit `u64`.
    pub fn var_uint(&mut self) -> Result<u64> {
        let mut result = 0u64;
        let mut shift = 0u32;
        for index in 0..10 {
            let byte = self.u8()?;
            let payload = u64::from(byte & 0x7F);
            if index == 9 {
                if byte & 0x80 != 0 || payload > 1 {
                    return Err(Error::VarIntOverflow);
                }
                result |= payload << shift;
                return Ok(result);
            }
            result |= payload << shift;
            if byte & 0x80 == 0 {
                return Ok(result);
            }
            shift += 7;
        }
        Err(Error::VarIntOverflow)
    }

    /// Reads an unsigned LEB128 value and bounds it by `limit`.
    pub fn var_uint_usize(&mut self, limit: usize) -> Result<usize> {
        let value = self.var_uint()?;
        let value = usize::try_from(value).map_err(|_| Error::VarIntOverflow)?;
        if value > limit {
            return Err(Error::LimitExceeded {
                what: "LEB128 length",
                limit,
            });
        }
        Ok(value)
    }

    /// Reads a zigzag-encoded signed LEB128 value.
    pub fn var_int(&mut self) -> Result<i64> {
        let raw = self.var_uint()?;
        Ok(((raw >> 1) as i64) ^ -((raw & 1) as i64))
    }

    /// Reads a LEB128-length-prefixed byte string.
    pub fn var_string(&mut self, limit: usize) -> Result<&'a [u8]> {
        let len = self.var_uint_usize(limit)?;
        self.bytes(len)
    }

    /// Reads a big-endian `u32` length followed by that many bytes.
    pub fn u32_string_be(&mut self, limit: usize) -> Result<&'a [u8]> {
        let len = self.u32_be()?;
        let len = usize::try_from(len).map_err(|_| Error::Malformed("length too large"))?;
        if len > limit {
            return Err(Error::LimitExceeded {
                what: "string length",
                limit,
            });
        }
        self.bytes(len)
    }

    /// Reads a LEB128-length-prefixed string and requires valid UTF-8.
    pub fn var_utf8(&mut self, limit: usize) -> Result<&'a str> {
        let bytes = self.var_string(limit)?;
        std::str::from_utf8(bytes).map_err(|_| Error::Malformed("string is not UTF-8"))
    }

    /// Reads the rest of the input, bounded by `limit`.
    pub fn rest_bounded(&mut self, limit: usize) -> Result<&'a [u8]> {
        let len = self.remaining();
        if len > limit {
            return Err(Error::LimitExceeded {
                what: "remaining bytes",
                limit,
            });
        }
        self.bytes(len)
    }

    /// Convenience: reads a bounds-checked LEB128 length and returns it as `usize`.
    pub fn var_len(&mut self, limits: &Limits) -> Result<usize> {
        self.var_uint_usize(limits.max_message_bytes)
    }
}

/// A growable byte writer with RakNet's primitive encodings.
#[derive(Debug, Clone, Default)]
pub struct Writer {
    data: Vec<u8>,
}

impl Writer {
    /// Creates an empty writer.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a writer with capacity reserved.
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            data: Vec::with_capacity(capacity),
        }
    }

    /// Consumes the writer and returns the bytes.
    pub fn into_inner(self) -> Vec<u8> {
        self.data
    }

    /// Borrows the bytes written so far.
    pub fn as_slice(&self) -> &[u8] {
        &self.data
    }

    /// Number of bytes written.
    pub fn len(&self) -> usize {
        self.data.len()
    }

    /// True when nothing was written.
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// Appends one byte.
    pub fn u8(&mut self, value: u8) -> &mut Self {
        self.data.push(value);
        self
    }

    /// Appends bytes.
    pub fn bytes(&mut self, bytes: &[u8]) -> &mut Self {
        self.data.extend_from_slice(bytes);
        self
    }

    /// Appends `count` zero bytes.
    pub fn zeros(&mut self, count: usize) -> &mut Self {
        self.data.resize(self.data.len() + count, 0);
        self
    }

    /// Appends a big-endian `u16`.
    pub fn u16_be(&mut self, value: u16) -> &mut Self {
        self.data.extend_from_slice(&value.to_be_bytes());
        self
    }

    /// Appends a little-endian `u16`.
    pub fn u16_le(&mut self, value: u16) -> &mut Self {
        self.data.extend_from_slice(&value.to_le_bytes());
        self
    }

    /// Appends a big-endian `u24` (low 24 bits of `value`).
    pub fn u24_be(&mut self, value: u32) -> &mut Self {
        let bytes = value.to_be_bytes();
        self.data.extend_from_slice(&bytes[1..]);
        self
    }

    /// Appends a little-endian `u24` (low 24 bits of `value`).
    pub fn u24_le(&mut self, value: u32) -> &mut Self {
        let bytes = value.to_le_bytes();
        self.data.extend_from_slice(&bytes[..3]);
        self
    }

    /// Appends a big-endian `u32`.
    pub fn u32_be(&mut self, value: u32) -> &mut Self {
        self.data.extend_from_slice(&value.to_be_bytes());
        self
    }

    /// Appends a little-endian `u32`.
    pub fn u32_le(&mut self, value: u32) -> &mut Self {
        self.data.extend_from_slice(&value.to_le_bytes());
        self
    }

    /// Appends a big-endian `u64`.
    pub fn u64_be(&mut self, value: u64) -> &mut Self {
        self.data.extend_from_slice(&value.to_be_bytes());
        self
    }

    /// Appends an unsigned LEB128 value.
    pub fn var_uint(&mut self, mut value: u64) -> &mut Self {
        loop {
            let mut byte = (value & 0x7F) as u8;
            value >>= 7;
            if value != 0 {
                byte |= 0x80;
            }
            self.data.push(byte);
            if value == 0 {
                return self;
            }
        }
    }

    /// Appends a zigzag-encoded signed LEB128 value.
    pub fn var_int(&mut self, value: i64) -> &mut Self {
        let raw = ((value << 1) ^ (value >> 63)) as u64;
        self.var_uint(raw)
    }

    /// Appends a LEB128-length-prefixed byte string.
    pub fn var_string(&mut self, bytes: &[u8]) -> &mut Self {
        self.var_uint(bytes.len() as u64).bytes(bytes)
    }

    /// Appends a big-endian `u32` length followed by the bytes.
    pub fn u32_string_be(&mut self, bytes: &[u8]) -> &mut Self {
        self.u32_be(bytes.len() as u32).bytes(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn var_uint_round_trip() {
        let values = [
            0,
            1,
            127,
            128,
            300,
            16_383,
            16_384,
            u32::MAX as u64,
            u64::MAX / 2,
            u64::MAX,
        ];
        for value in values {
            let mut writer = Writer::new();
            writer.var_uint(value);
            let bytes = writer.into_inner();
            let mut reader = Reader::new(&bytes);
            assert_eq!(reader.var_uint().unwrap(), value);
            assert!(reader.is_empty());
        }
    }

    #[test]
    fn var_int_round_trip() {
        for value in [
            0i64,
            1,
            -1,
            63,
            -64,
            i32::MAX as i64,
            i32::MIN as i64,
            i64::MIN,
            i64::MAX,
        ] {
            let mut writer = Writer::new();
            writer.var_int(value);
            let bytes = writer.into_inner();
            assert_eq!(Reader::new(&bytes).var_int().unwrap(), value);
        }
    }

    #[test]
    fn var_uint_overflow_is_an_error() {
        let bytes = [0xFF; 10];
        assert_eq!(
            Reader::new(&bytes).var_uint().unwrap_err(),
            Error::VarIntOverflow
        );
        let bytes = [0x80; 11];
        assert_eq!(
            Reader::new(&bytes).var_uint().unwrap_err(),
            Error::VarIntOverflow
        );
    }

    #[test]
    fn var_string_respects_limits() {
        let mut writer = Writer::new();
        writer.var_string(&[1, 2, 3]);
        let bytes = writer.into_inner();
        assert_eq!(
            Reader::new(&bytes).var_string(2).unwrap_err(),
            Error::LimitExceeded {
                what: "LEB128 length",
                limit: 2
            }
        );
        assert_eq!(
            Reader::new(&[0x03, 1]).var_string(16).unwrap_err(),
            Error::Truncated {
                needed: 3,
                remaining: 1
            }
        );
    }

    #[test]
    fn primitives() {
        let mut writer = Writer::new();
        writer
            .u8(0xAB)
            .u16_be(0x1234)
            .u24_be(0x123456)
            .u24_le(0x123456)
            .u32_be(0x12345678)
            .u32_le(0x12345678)
            .u64_be(0x0123_4567_89AB_CDEF);
        let bytes = writer.into_inner();
        let mut reader = Reader::new(&bytes);
        assert_eq!(reader.u8().unwrap(), 0xAB);
        assert_eq!(reader.u16_be().unwrap(), 0x1234);
        assert_eq!(reader.u24_be().unwrap(), 0x123456);
        assert_eq!(reader.u24_le().unwrap(), 0x123456);
        assert_eq!(reader.u32_be().unwrap(), 0x12345678);
        assert_eq!(reader.u32_le().unwrap(), 0x12345678);
        assert_eq!(reader.u64_be().unwrap(), 0x0123_4567_89AB_CDEF);
        assert!(reader.is_empty());
    }

    #[test]
    fn truncation_every_prefix_is_an_error() {
        let mut writer = Writer::new();
        writer.u64_be(u64::MAX).u32_be(7).u24_le(9).u16_be(11);
        let bytes = writer.into_inner();
        for cut in 0..bytes.len() {
            let mut reader = Reader::new(&bytes[..cut]);
            let result = reader
                .u64_be()
                .and_then(|_| reader.u32_be())
                .and_then(|_| reader.u24_le())
                .and_then(|_| reader.u16_be());
            assert!(result.is_err(), "prefix {cut} unexpectedly decoded");
        }
        assert!(Reader::new(&bytes).u64_be().is_ok());
    }
}
