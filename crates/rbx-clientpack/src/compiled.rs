//! The compiled-source container found in a script's `Source` property.

/// The eight-byte signature that introduces a compiled script.
pub const COMPILED_SOURCE_MAGIC: [u8; 8] = [0x52, 0x7a, 0x10, 0x4a, 0x5b, 0x32, 0x09, 0xe0];

/// The largest bytecode version this parser accepts.
///
/// Luau's loader accepts versions 3 through 14. Version 3 uses an older
/// serialization without a type-version byte; the current client emits 14 and
/// only the version 4 and later layout is delimited here.
pub const MAX_BYTECODE_VERSION: u8 = 14;
/// The oldest bytecode version this parser delimits.
pub const MIN_BYTECODE_VERSION: u8 = 4;
/// The oldest Luau type-encoding version this parser accepts.
pub const MIN_TYPES_VERSION: u8 = 1;
/// The newest Luau type-encoding version this parser accepts.
pub const MAX_TYPES_VERSION: u8 = 3;
/// The number of opaque bytes observed after the Luau container.
pub const COMPILED_SOURCE_TRAILER_LEN: usize = 24;

/// A serialized Luau chunk taken from a `Source` property.
///
/// The container format is Luau's, but the instruction stream is compiled for
/// the client's own opcode encoding. It is not directly executable by a stock
/// Luau build; the bytes are preserved unchanged for a caller that knows the
/// encoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bytecode {
    /// The bytecode version, e.g. `14`.
    pub version: u8,
    /// The Luau type-encoding version, e.g. `3`.
    pub types_version: u8,
    /// Every byte after [`COMPILED_SOURCE_MAGIC`], including the trailing
    /// bytes.
    pub payload: Vec<u8>,
    /// How many bytes at the end of `payload` follow the serialized chunk.
    ///
    /// The 0.750 packs always have 24. The trailer is opaque; it is preserved
    /// so a caller can hand the original bytes to the client's own loader.
    pub trailer_len: usize,
}

impl Bytecode {
    /// The serialized Luau chunk without the opaque trailer.
    pub fn container(&self) -> &[u8] {
        &self.payload[..self.payload.len() - self.trailer_len]
    }

    /// The opaque bytes after the serialized chunk.
    pub fn trailer(&self) -> &[u8] {
        &self.payload[self.payload.len() - self.trailer_len..]
    }
}

/// Why a compiled source is rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CompiledError {
    /// The version byte is outside the range this parser understands.
    UnsupportedVersion(u8),
    /// The type-version byte is outside the range Luau documents.
    UnsupportedTypesVersion(u8),
    /// The container ends in the middle of a field.
    Truncated,
    /// A count or index is implausible for the container size.
    OutOfRange,
    /// The 24-byte trailer is missing.
    MissingTrailer,
}

/// Parses the bytes after [`COMPILED_SOURCE_MAGIC`].
pub(crate) fn decode(payload: &[u8]) -> Result<Bytecode, CompiledError> {
    if payload.len() < 3 {
        return Err(CompiledError::Truncated);
    }
    let version = payload[0];
    if !(MIN_BYTECODE_VERSION..=MAX_BYTECODE_VERSION).contains(&version) {
        return Err(CompiledError::UnsupportedVersion(version));
    }
    let types_version = payload[1];
    if !(MIN_TYPES_VERSION..=MAX_TYPES_VERSION).contains(&types_version) {
        return Err(CompiledError::UnsupportedTypesVersion(types_version));
    }

    let mut cursor = Cursor {
        bytes: payload,
        position: 2,
    };

    let string_count = cursor.varint()?;
    let string_count = usize::try_from(string_count).map_err(|_| CompiledError::OutOfRange)?;
    if string_count > cursor.bytes.len() {
        return Err(CompiledError::OutOfRange);
    }
    for _ in 0..string_count {
        let length = cursor.varint()?;
        let length = usize::try_from(length).map_err(|_| CompiledError::OutOfRange)?;
        cursor.skip(length)?;
    }

    // Mapping from user-data type index to the string-table entry naming it,
    // terminated by a zero byte.
    loop {
        let index = cursor.byte()?;
        if index == 0 {
            break;
        }
        cursor.varint()?;
    }

    let function_count = cursor.varint()?;
    let function_count = usize::try_from(function_count).map_err(|_| CompiledError::OutOfRange)?;
    if function_count > cursor.bytes.len() {
        return Err(CompiledError::OutOfRange);
    }
    for _ in 0..function_count {
        let length = cursor.varint()?;
        let length = usize::try_from(length).map_err(|_| CompiledError::OutOfRange)?;
        cursor.skip(length)?;
    }

    let main = cursor.varint()?;
    if function_count > 0 && main >= function_count as u64 {
        return Err(CompiledError::OutOfRange);
    }
    if cursor.bytes.len() - cursor.position < COMPILED_SOURCE_TRAILER_LEN {
        return Err(CompiledError::MissingTrailer);
    }

    Ok(Bytecode {
        version,
        types_version,
        payload: payload.to_vec(),
        trailer_len: cursor.bytes.len() - cursor.position,
    })
}

struct Cursor<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl Cursor<'_> {
    fn byte(&mut self) -> Result<u8, CompiledError> {
        let byte = *self
            .bytes
            .get(self.position)
            .ok_or(CompiledError::Truncated)?;
        self.position += 1;
        Ok(byte)
    }

    fn varint(&mut self) -> Result<u64, CompiledError> {
        let mut value = 0u64;
        let mut shift = 0u32;
        loop {
            let byte = self.byte()?;
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
            shift += 7;
            if shift >= 64 {
                return Err(CompiledError::OutOfRange);
            }
        }
    }

    fn skip(&mut self, length: usize) -> Result<(), CompiledError> {
        let end = self
            .position
            .checked_add(length)
            .ok_or(CompiledError::OutOfRange)?;
        if end > self.bytes.len() {
            return Err(CompiledError::Truncated);
        }
        self.position = end;
        Ok(())
    }
}
