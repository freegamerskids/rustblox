//! A bounds-checked byte cursor for chunk and value payloads.

use super::error::BinaryError;

/// A position in an immutable byte slice.
///
/// Every read either succeeds or returns [`BinaryError::UnexpectedEof`]; no
/// operation indexes past the end or panics.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Cursor<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> Cursor<'a> {
    /// Starts at the beginning of `data`.
    pub(crate) const fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }

    /// Whether every byte has been consumed.
    pub(crate) const fn is_empty(&self) -> bool {
        self.position == self.data.len()
    }

    /// Reads the next `length` bytes.
    pub(crate) fn take(&mut self, length: usize) -> Result<&'a [u8], BinaryError> {
        let end = self
            .position
            .checked_add(length)
            .ok_or(BinaryError::UnexpectedEof)?;
        if end > self.data.len() {
            return Err(BinaryError::UnexpectedEof);
        }
        let bytes = &self.data[self.position..end];
        self.position = end;
        Ok(bytes)
    }

    /// Reads one byte.
    pub(crate) fn read_u8(&mut self) -> Result<u8, BinaryError> {
        let bytes = self.take(1)?;
        Ok(bytes[0])
    }

    /// Reads a little-endian `i16`.
    pub(crate) fn read_i16_le(&mut self) -> Result<i16, BinaryError> {
        let bytes = self.take(2)?;
        Ok(i16::from_le_bytes([bytes[0], bytes[1]]))
    }

    /// Reads a little-endian `u16`.
    pub(crate) fn read_u16_le(&mut self) -> Result<u16, BinaryError> {
        let bytes = self.take(2)?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    /// Reads a little-endian `u32`.
    pub(crate) fn read_u32_le(&mut self) -> Result<u32, BinaryError> {
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    /// Reads a little-endian `u64`.
    pub(crate) fn read_u64_le(&mut self) -> Result<u64, BinaryError> {
        let bytes = self.take(8)?;
        Ok(u64::from_le_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]))
    }

    /// Reads a little-endian `i64`.
    pub(crate) fn read_i64_le(&mut self) -> Result<i64, BinaryError> {
        let bytes = self.take(8)?;
        Ok(i64::from_le_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]))
    }

    /// Reads a little-endian `f32` by bit pattern.
    pub(crate) fn read_f32_le(&mut self) -> Result<f32, BinaryError> {
        Ok(f32::from_bits(self.read_u32_le()?))
    }

    /// Reads a little-endian `f64` by bit pattern.
    pub(crate) fn read_f64_le(&mut self) -> Result<f64, BinaryError> {
        Ok(f64::from_bits(self.read_u64_le()?))
    }

    /// Reads a little-endian length followed by that many bytes.
    pub(crate) fn read_len_prefixed(&mut self) -> Result<&'a [u8], BinaryError> {
        let length = self.read_u32_le()? as usize;
        self.take(length)
    }

    /// Reads a little-endian length-prefixed string, replacing invalid UTF-8.
    pub(crate) fn read_string_lossy(&mut self) -> Result<String, BinaryError> {
        let bytes = self.read_len_prefixed()?;
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }
}
