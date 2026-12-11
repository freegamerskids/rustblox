//! The Luau bytecode version 14 container as Roblox ships it.
//!
//! A compiled `Source` is the eight-byte signature from the crate root followed
//! by one of these containers and a 24-byte digest. The container is a normal
//! Luau 14 serialized chunk ([`Luau bytecode format`]) except that every
//! instruction's opcode byte is multiplied by 227 modulo 256. Operands,
//! auxiliary words and every other field are untouched.
//!
//! [`Luau bytecode format`]: https://github.com/luau-lang/luau/blob/master/Common/include/Luau/Bytecode.h

use crate::Error;

/// The only bytecode version this crate translates.
pub const VERSION: u8 = 14;

/// The only type-encoding version this crate translates.
pub const TYPE_VERSION: u8 = 3;

/// The highest opcode value defined by Luau 14.
pub const MAX_OPCODE: u8 = 94;

/// Decodes one stored opcode byte.
///
/// The stored byte is `op * 227 mod 256`; 203 is the multiplicative inverse of
/// 227 modulo 256. Returns the plain Luau opcode.
#[must_use]
pub const fn decode_opcode(stored: u8) -> u8 {
    stored.wrapping_mul(203)
}

/// Encodes one plain Luau opcode byte the way the official compiler stores it.
///
/// This is the inverse of [`decode_opcode`]; it exists for round-trip tests and
/// for producing test vectors, not for runtime translation.
#[must_use]
pub const fn encode_opcode(op: u8) -> u8 {
    op.wrapping_mul(227)
}

/// Returns whether `op` is followed by an auxiliary 32-bit word.
///
/// This mirrors Luau's `getOpLength`: an instruction is either one or two
/// words, and only the opcode decides which.
#[must_use]
pub const fn takes_aux(op: u8) -> bool {
    matches!(
        op,
        7 | 8
            | 12
            | 15
            | 16
            | 20
            | 27..=32
            | 53
            | 55
            | 58
            | 60
            | 66
            | 68
            | 74
            | 75
            | 77..=80
            | 83..=88
            | 90
            | 91
            | 93
            | 94
    )
}

/// Returns the byte offset and instruction count of a function's code array.
///
/// `function` is one function blob from a [`Container`]. The result is the
/// offset of the first instruction word and the number of words.
///
/// # Errors
///
/// Returns [`Error::Truncated`] if the blob ends before the code array, or
/// [`Error::VarIntOverflow`] if its counts do not fit memory.
pub fn locate_code(function: &[u8]) -> Result<(usize, usize), Error> {
    let mut reader = Reader::new(function);
    // maxstacksize, numparams, numupvalues, isvararg, flags
    reader.skip(5, "function header")?;
    let type_info = reader.varint()?;
    reader.skip_len(type_info, "type information")?;
    let count = reader.varint()?;
    let bytes = count.checked_mul(4).ok_or(Error::VarIntOverflow)?;
    let bytes = usize::try_from(bytes).map_err(|_| Error::VarIntOverflow)?;
    let offset = reader.pos;
    reader.skip(bytes, "function code")?;
    let count = usize::try_from(count).map_err(|_| Error::VarIntOverflow)?;
    Ok((offset, count))
}

/// One parsed Luau 14 compiled-source container.
///
/// Parsing validates the version fields, the string table, the userdata type
/// mapping and the function framing. It deliberately does not parse constants
/// or debug data: translation only needs the function blobs.
#[derive(Debug, Clone)]
pub struct Container<'a> {
    bytes: &'a [u8],
    version: u8,
    type_version: u8,
    strings: Vec<&'a [u8]>,
    userdata: Vec<(u8, u32)>,
    functions: Vec<&'a [u8]>,
    function_offsets: Vec<usize>,
    main: u32,
    header_end: usize,
    end: usize,
}

impl<'a> Container<'a> {
    /// Parses a container that starts at its version byte, without the
    /// compiled-source signature and without the trailing digest.
    ///
    /// # Errors
    ///
    /// Returns an error if the version is not 14, the type version is not 3, a
    /// count or length runs past the input, or framing is otherwise invalid.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        let mut reader = Reader::new(bytes);
        let version = reader.u8("bytecode version")?;
        if version != VERSION {
            return Err(Error::UnsupportedVersion(version));
        }
        let type_version = reader.u8("type-encoding version")?;
        if type_version != TYPE_VERSION {
            return Err(Error::UnsupportedTypeVersion(type_version));
        }

        let string_count = reader.varint()?;
        reader.check_count(string_count, "string table")?;
        let mut strings =
            Vec::with_capacity(usize::try_from(string_count).map_err(|_| Error::VarIntOverflow)?);
        for _ in 0..string_count {
            let length = reader.varint()?;
            strings.push(reader.slice(length, "string table entry")?);
        }

        let mut userdata = Vec::new();
        loop {
            let index = reader.u8("userdata type mapping")?;
            if index == 0 {
                break;
            }
            let name = reader.varint()?;
            let name = u32::try_from(name).map_err(|_| Error::VarIntOverflow)?;
            userdata.push((index, name));
        }

        let header_end = reader.pos;
        let function_count = reader.varint()?;
        reader.check_count(function_count, "function table")?;
        let mut functions =
            Vec::with_capacity(usize::try_from(function_count).map_err(|_| Error::VarIntOverflow)?);
        let mut function_offsets = Vec::with_capacity(functions.capacity());
        for _ in 0..function_count {
            let length = reader.varint()?;
            function_offsets.push(reader.pos);
            functions.push(reader.slice(length, "function")?);
        }
        let main = reader.varint()?;
        let main = u32::try_from(main).map_err(|_| Error::VarIntOverflow)?;
        let main_index = usize::try_from(main).map_err(|_| Error::VarIntOverflow)?;
        if main_index >= functions.len() {
            return Err(Error::MainFunctionOutOfRange {
                main,
                functions: functions.len(),
            });
        }
        let end = reader.pos;

        Ok(Self {
            bytes,
            version,
            type_version,
            strings,
            userdata,
            functions,
            function_offsets,
            main,
            header_end,
            end,
        })
    }

    /// The bytecode version (always 14).
    #[must_use]
    pub const fn version(&self) -> u8 {
        self.version
    }

    /// The type-encoding version (always 3).
    #[must_use]
    pub const fn type_version(&self) -> u8 {
        self.type_version
    }

    /// The chunk's string table.
    #[must_use]
    pub fn strings(&self) -> &[&'a [u8]] {
        &self.strings
    }

    /// The userdata type mapping entries: `(type index, string-table name)`.
    #[must_use]
    pub fn userdata(&self) -> &[(u8, u32)] {
        &self.userdata
    }

    /// The function blobs in serialization order.
    #[must_use]
    pub fn functions(&self) -> &[&'a [u8]] {
        &self.functions
    }

    /// The index of the main function.
    #[must_use]
    pub const fn main(&self) -> u32 {
        self.main
    }

    /// The absolute byte offset and instruction count of a function's code.
    ///
    /// The offset indexes into the container bytes, not into the function
    /// blob. This is mainly useful for diagnostics and tests that need to
    /// inspect or corrupt one instruction.
    ///
    /// # Errors
    ///
    /// Returns [`Error::FunctionOutOfRange`] if `index` names no function, and
    /// the same framing errors as [`locate_code`].
    pub fn function_code(&self, index: usize) -> Result<(usize, usize), Error> {
        let function = *self.functions.get(index).ok_or(Error::FunctionOutOfRange {
            index,
            functions: self.functions.len(),
        })?;
        let offset = self.function_offsets[index];
        let (relative, count) = locate_code(function)?;
        Ok((offset + relative, count))
    }

    /// The bytes after the main-function index.
    ///
    /// In every measured 0.750 content pack this is exactly 24 bytes; a stock
    /// Luau chunk has none.
    #[must_use]
    pub fn trailer(&self) -> &'a [u8] {
        &self.bytes[self.end..]
    }

    /// Translates this container into a stock Luau 14 chunk.
    ///
    /// Opcode bytes are decoded in place and the trailer is dropped. All other
    /// bytes, including string table ordering, constants, debug data and
    /// auxiliary words, are preserved exactly.
    ///
    /// # Errors
    ///
    /// Returns an error if a function blob is malformed, an auxiliary word is
    /// missing, or an opcode byte does not decode to a known opcode.
    pub fn translate(&self) -> Result<Vec<u8>, Error> {
        self.rewrite(Direction::Decode)
    }

    /// Encodes a stock Luau 14 chunk the way the official compiler stores it.
    ///
    /// This is the inverse of [`Container::translate`]. It exists so the
    /// translation can be tested against a stock compiler without storing any
    /// Roblox bytes, and for producing test vectors.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Container::translate`], and rejects an
    /// instruction byte above [`MAX_OPCODE`].
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        self.rewrite(Direction::Encode)
    }

    fn rewrite(&self, direction: Direction) -> Result<Vec<u8>, Error> {
        let mut patched = Vec::with_capacity(self.functions.len());
        for (index, function) in self.functions.iter().enumerate() {
            patched.push(rewrite_function(function, index, direction)?);
        }

        let mut out = Vec::with_capacity(self.bytes.len());
        out.extend_from_slice(&self.bytes[..self.header_end]);
        write_varint(&mut out, self.functions.len() as u64);
        for function in &patched {
            write_varint(&mut out, function.len() as u64);
            out.extend_from_slice(function);
        }
        write_varint(&mut out, u64::from(self.main));
        Ok(out)
    }
}

/// Translates a container that starts at its version byte.
///
/// Shorthand for [`Container::parse`] followed by [`Container::translate`].
///
/// # Errors
///
/// See [`Container::parse`] and [`Container::translate`].
pub fn translate(chunk: &[u8]) -> Result<Vec<u8>, Error> {
    Container::parse(chunk)?.translate()
}

/// Encodes a stock chunk as the official compiler stores it.
///
/// Shorthand for [`Container::parse`] followed by [`Container::encode`].
///
/// # Errors
///
/// See [`Container::parse`] and [`Container::encode`].
pub fn encode(chunk: &[u8]) -> Result<Vec<u8>, Error> {
    Container::parse(chunk)?.encode()
}

#[derive(Debug, Clone, Copy)]
enum Direction {
    Decode,
    Encode,
}

fn rewrite_function(
    function: &[u8],
    function_index: usize,
    direction: Direction,
) -> Result<Vec<u8>, Error> {
    let (offset, count) = locate_code(function)?;
    let mut out = function.to_vec();
    let mut instruction = 0;
    while instruction < count {
        let word_offset = offset + instruction * 4;
        let word = read_u32(&out, word_offset)?;
        let stored = (word & 0xff) as u8;
        let op = match direction {
            Direction::Decode => {
                let op = decode_opcode(stored);
                if op > MAX_OPCODE {
                    return Err(Error::UnknownOpcode {
                        byte: stored,
                        instruction,
                        function: function_index,
                    });
                }
                op
            }
            Direction::Encode => {
                if stored > MAX_OPCODE {
                    return Err(Error::UnknownOpcode {
                        byte: stored,
                        instruction,
                        function: function_index,
                    });
                }
                stored
            }
        };
        let replacement = match direction {
            Direction::Decode => op,
            Direction::Encode => encode_opcode(op),
        };
        let rewritten = (word & 0xffff_ff00) | u32::from(replacement);
        out[word_offset..word_offset + 4].copy_from_slice(&rewritten.to_le_bytes());

        let step = if takes_aux(op) { 2 } else { 1 };
        if instruction + step > count {
            return Err(Error::MissingAuxiliary {
                opcode: op,
                instruction,
                function: function_index,
            });
        }
        instruction += step;
    }
    Ok(out)
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, Error> {
    let end = offset.checked_add(4).ok_or(Error::VarIntOverflow)?;
    let slice = bytes
        .get(offset..end)
        .ok_or(Error::Truncated("instruction"))?;
    let mut word = [0u8; 4];
    word.copy_from_slice(slice);
    Ok(u32::from_le_bytes(word))
}

fn write_varint(out: &mut Vec<u8>, mut value: u64) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn u8(&mut self, field: &'static str) -> Result<u8, Error> {
        let byte = *self.bytes.get(self.pos).ok_or(Error::Truncated(field))?;
        self.pos += 1;
        Ok(byte)
    }

    fn varint(&mut self) -> Result<u64, Error> {
        let mut value = 0u64;
        let mut shift = 0u32;
        loop {
            let byte = self.u8("variable-length integer")?;
            if shift >= 64 {
                return Err(Error::VarIntOverflow);
            }
            let payload = u64::from(byte & 0x7f);
            if shift == 63 && payload > 1 {
                return Err(Error::VarIntOverflow);
            }
            value |= payload << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
            shift = shift.checked_add(7).ok_or(Error::VarIntOverflow)?;
        }
    }

    fn skip(&mut self, length: usize, field: &'static str) -> Result<(), Error> {
        let end = self.pos.checked_add(length).ok_or(Error::VarIntOverflow)?;
        if end > self.bytes.len() {
            return Err(Error::Truncated(field));
        }
        self.pos = end;
        Ok(())
    }

    fn skip_len(&mut self, length: u64, field: &'static str) -> Result<(), Error> {
        let length = usize::try_from(length).map_err(|_| Error::VarIntOverflow)?;
        self.skip(length, field)
    }

    fn slice(&mut self, length: u64, field: &'static str) -> Result<&'a [u8], Error> {
        let remaining = self.bytes.len() - self.pos;
        let length_usize = usize::try_from(length).map_err(|_| Error::VarIntOverflow)?;
        // Report an out-of-range length before trying to form a slice.
        if length_usize > remaining {
            return Err(Error::LengthOutOfRange {
                field,
                declared: length,
                remaining,
            });
        }
        let end = self.pos + length_usize;
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn check_count(&self, count: u64, field: &'static str) -> Result<(), Error> {
        let remaining = self.bytes.len() - self.pos;
        // Every entry needs at least one byte, so a larger count cannot fit.
        if count > remaining as u64 {
            return Err(Error::LengthOutOfRange {
                field,
                declared: count,
                remaining,
            });
        }
        Ok(())
    }
}
