//! A minimal read-only ZIP reader.
//!
//! The official content packages are ordinary ZIP archives. This reader
//! supports stored and deflated entries, ZIP64 sizes, and backslash-separated
//! entry names (the 0.750 `extracontent-models.zip` uses backslashes). It does
//! not verify CRCs and rejects encrypted entries; CRC verification is for a
//! later integrity pass, not for extraction.

use std::borrow::Cow;
use std::io::Read;

use crate::detect_version;

/// The end-of-central-directory record has a fixed 22-byte prefix.
const EOCD_MIN: usize = 22;
/// The largest ZIP comment is 65535 bytes.
const MAX_COMMENT: usize = 65_535;
/// The signature that starts a local file header.
const LOCAL_SIGNATURE: [u8; 4] = *b"PK\x03\x04";
/// The signature that starts a central-directory entry.
const CENTRAL_SIGNATURE: [u8; 4] = *b"PK\x01\x02";
/// The signature that starts the end-of-central-directory record.
const EOCD_SIGNATURE: [u8; 4] = *b"PK\x05\x06";
/// The signature that starts the ZIP64 end-of-central-directory record.
const ZIP64_EOCD_SIGNATURE: [u8; 4] = *b"PK\x06\x06";
/// The signature that starts the ZIP64 locator.
const ZIP64_LOCATOR_SIGNATURE: [u8; 4] = *b"PK\x06\x07";
/// A size field of all ones means the real value is in the ZIP64 extra field.
const SENTINEL32: u32 = 0xffff_ffff;
/// A count field of all ones means the real value is in the ZIP64 record.
const SENTINEL16: u16 = 0xffff;
/// The largest entry this reader will decompress.
const MAX_ENTRY_SIZE: u64 = 512 * 1024 * 1024;

/// One entry in a ZIP archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZipEntry {
    name: String,
    method: u16,
    flags: u16,
    compressed_size: u64,
    uncompressed_size: u64,
    data_offset: usize,
}

impl ZipEntry {
    /// The entry name, with `\` normalized to `/`.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The advertised uncompressed size.
    pub fn size(&self) -> u64 {
        self.uncompressed_size
    }

    /// Whether the entry is a directory marker.
    pub fn is_dir(&self) -> bool {
        self.name.ends_with('/')
    }

    /// The compression method (0 stored, 8 deflated).
    pub fn method(&self) -> u16 {
        self.method
    }
}

/// A parsed ZIP archive borrowing its input bytes.
#[derive(Debug)]
pub struct ZipArchive<'a> {
    data: &'a [u8],
    entries: Vec<ZipEntry>,
    android: bool,
}

impl<'a> ZipArchive<'a> {
    /// Parses the central directory of a ZIP archive.
    pub fn parse(data: &'a [u8]) -> Result<Self, ZipError> {
        let eocd = find_eocd(data)?;
        let mut count = read_u16(data, eocd + 10)? as u64;
        let mut cd_size = read_u32(data, eocd + 12)? as u64;
        let mut cd_offset = read_u32(data, eocd + 16)? as u64;

        if count == u64::from(SENTINEL16)
            || cd_size == u64::from(SENTINEL32)
            || cd_offset == u64::from(SENTINEL32)
        {
            let (zip64_count, zip64_size, zip64_offset) = read_zip64(data, eocd)?;
            count = zip64_count;
            cd_size = zip64_size;
            cd_offset = zip64_offset;
        }

        let cd_end = cd_offset.checked_add(cd_size).ok_or(ZipError::Truncated)?;
        if cd_end > data.len() as u64 {
            return Err(ZipError::Truncated);
        }
        let cd_end = cd_end as usize;
        let mut cursor = cd_offset as usize;
        let mut entries = Vec::with_capacity(count.min(1_000_000) as usize);

        for _ in 0..count {
            if cursor + 46 > cd_end {
                return Err(ZipError::Truncated);
            }
            if data[cursor..cursor + 4] != CENTRAL_SIGNATURE {
                return Err(ZipError::BadSignature {
                    signature: data[cursor..cursor + 4].to_vec(),
                    offset: cursor,
                });
            }
            let flags = read_u16(data, cursor + 8)?;
            let method = read_u16(data, cursor + 10)?;
            let compressed_size = u64::from(read_u32(data, cursor + 20)?);
            let uncompressed_size = u64::from(read_u32(data, cursor + 24)?);
            let name_len = read_u16(data, cursor + 28)? as usize;
            let extra_len = read_u16(data, cursor + 30)? as usize;
            let comment_len = read_u16(data, cursor + 32)? as usize;
            let mut local_offset = u64::from(read_u32(data, cursor + 42)?);
            let name_start = cursor + 46;
            let extra_start = name_start
                .checked_add(name_len)
                .ok_or(ZipError::Truncated)?;
            let comment_start = extra_start
                .checked_add(extra_len)
                .ok_or(ZipError::Truncated)?;
            let next = comment_start
                .checked_add(comment_len)
                .ok_or(ZipError::Truncated)?;
            if next > cd_end {
                return Err(ZipError::Truncated);
            }
            let name = decode_name(&data[name_start..extra_start], flags)?;
            let mut compressed_size = compressed_size;
            let mut uncompressed_size = uncompressed_size;
            if compressed_size == u64::from(SENTINEL32)
                || uncompressed_size == u64::from(SENTINEL32)
                || local_offset == u64::from(SENTINEL32)
            {
                read_zip64_extra(
                    &data[extra_start..comment_start],
                    &mut uncompressed_size,
                    &mut compressed_size,
                    &mut local_offset,
                )?;
            }
            if uncompressed_size > MAX_ENTRY_SIZE
                || compressed_size > MAX_ENTRY_SIZE
                || compressed_size > data.len() as u64
            {
                return Err(ZipError::TooLarge);
            }
            let data_offset = local_data_offset(data, local_offset, compressed_size)?;
            entries.push(ZipEntry {
                name: normalize_name(&name),
                method,
                flags,
                compressed_size,
                uncompressed_size,
                data_offset,
            });
            cursor = next;
        }

        let android = entries
            .iter()
            .any(|entry| entry.name == "AndroidManifest.xml")
            && entries.iter().any(|entry| {
                entry.name.starts_with("classes") && entry.name.ends_with(".dex")
                    || entry.name.starts_with("lib/") && entry.name.ends_with("libroblox.so")
            });

        Ok(Self {
            data,
            entries,
            android,
        })
    }

    /// Every entry in central-directory order.
    pub fn entries(&self) -> &[ZipEntry] {
        &self.entries
    }

    /// Whether Android application markers (`AndroidManifest.xml`, dex or
    /// `libroblox.so`) are present.
    pub fn is_android_application(&self) -> bool {
        self.android
    }

    /// Reads and decompresses one entry.
    ///
    /// Stored entries borrow the archive; deflated entries are owned.
    pub fn read<'b>(&'b self, entry: &ZipEntry) -> Result<Cow<'b, [u8]>, ZipError> {
        if entry.flags & 1 != 0 {
            return Err(ZipError::Encrypted);
        }
        let start = entry.data_offset;
        let end = start
            .checked_add(entry.compressed_size as usize)
            .ok_or(ZipError::Truncated)?;
        let compressed = self.data.get(start..end).ok_or(ZipError::Truncated)?;
        match entry.method {
            0 => {
                if compressed.len() as u64 != entry.uncompressed_size {
                    return Err(ZipError::SizeMismatch {
                        expected: entry.uncompressed_size,
                        actual: compressed.len() as u64,
                    });
                }
                Ok(Cow::Borrowed(compressed))
            }
            8 => {
                let mut output =
                    Vec::with_capacity(entry.uncompressed_size.min(MAX_ENTRY_SIZE) as usize);
                let mut decoder = flate2::read::DeflateDecoder::new(compressed);
                decoder
                    .read_to_end(&mut output)
                    .map_err(|_| ZipError::Deflate)?;
                if output.len() as u64 != entry.uncompressed_size {
                    return Err(ZipError::SizeMismatch {
                        expected: entry.uncompressed_size,
                        actual: output.len() as u64,
                    });
                }
                Ok(Cow::Owned(output))
            }
            method => Err(ZipError::UnsupportedCompression(method)),
        }
    }

    /// Finds a client version string in an Android application or a generic
    /// archive.
    ///
    /// Android keeps the version in `lib/*/libroblox.so`; other archives may
    /// carry it in a manifest or a small text entry. The search is bounded to
    /// one entry at a time and stops at the first key.
    pub fn client_version(&self) -> Result<Option<String>, ZipError> {
        let mut ordered: Vec<&ZipEntry> = self
            .entries
            .iter()
            .filter(|entry| {
                entry.name.ends_with("libroblox.so")
                    || entry.name == "AndroidManifest.xml"
                    || (entry.name.starts_with("classes") && entry.name.ends_with(".dex"))
            })
            .collect();
        ordered.extend(self.entries.iter().filter(|entry| {
            !entry.name.ends_with("libroblox.so")
                && entry.name != "AndroidManifest.xml"
                && !(entry.name.starts_with("classes") && entry.name.ends_with(".dex"))
                && entry.uncompressed_size <= 8 * 1024 * 1024
        }));
        for entry in ordered {
            let data = self.read(entry)?;
            if let Some(version) = detect_version(&data) {
                return Ok(Some(version));
            }
        }
        Ok(None)
    }
}

/// Why a ZIP archive could not be read.
#[derive(Debug)]
pub enum ZipError {
    /// No end-of-central-directory record was found.
    MissingEnd,
    /// A record is cut short.
    Truncated,
    /// A record starts with the wrong signature.
    BadSignature {
        /// The bytes found instead.
        signature: Vec<u8>,
        /// Where the record was expected.
        offset: usize,
    },
    /// The entry uses a compression method this reader does not implement.
    UnsupportedCompression(u16),
    /// The entry is encrypted.
    Encrypted,
    /// A UTF-8 entry name is not valid UTF-8.
    InvalidName,
    /// Deflate decompression failed.
    Deflate,
    /// The decompressed length differs from the central-directory length.
    SizeMismatch {
        /// The advertised length.
        expected: u64,
        /// The length actually produced.
        actual: u64,
    },
    /// An entry or offset is implausibly large.
    TooLarge,
    /// A ZIP64 record is missing or malformed.
    Zip64,
}

impl std::fmt::Display for ZipError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingEnd => write!(formatter, "no end-of-central-directory record"),
            Self::Truncated => write!(formatter, "archive record is truncated"),
            Self::BadSignature { signature, offset } => write!(
                formatter,
                "unexpected signature at offset {offset}: {}",
                signature
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
            Self::UnsupportedCompression(method) => {
                write!(formatter, "unsupported compression method {method}")
            }
            Self::Encrypted => write!(formatter, "encrypted ZIP entries are not supported"),
            Self::InvalidName => write!(formatter, "entry name is not valid UTF-8"),
            Self::Deflate => write!(formatter, "deflate decompression failed"),
            Self::SizeMismatch { expected, actual } => {
                write!(
                    formatter,
                    "entry length mismatch: expected {expected}, got {actual}"
                )
            }
            Self::TooLarge => write!(formatter, "entry is larger than the reader allows"),
            Self::Zip64 => write!(formatter, "malformed ZIP64 record"),
        }
    }
}

impl std::error::Error for ZipError {}

fn find_eocd(data: &[u8]) -> Result<usize, ZipError> {
    if data.len() < EOCD_MIN {
        return Err(ZipError::MissingEnd);
    }
    let lowest = data.len().saturating_sub(EOCD_MIN + MAX_COMMENT);
    for offset in (lowest..=data.len() - EOCD_MIN).rev() {
        if data[offset..offset + 4] != EOCD_SIGNATURE {
            continue;
        }
        let comment = read_u16(data, offset + 20)? as usize;
        if offset + EOCD_MIN + comment == data.len() {
            return Ok(offset);
        }
    }
    Err(ZipError::MissingEnd)
}

fn read_zip64(data: &[u8], eocd: usize) -> Result<(u64, u64, u64), ZipError> {
    if eocd < 20 {
        return Err(ZipError::Zip64);
    }
    let locator = eocd - 20;
    if data[locator..locator + 4] != ZIP64_LOCATOR_SIGNATURE {
        return Err(ZipError::Zip64);
    }
    let record_offset =
        usize::try_from(read_u64(data, locator + 8)?).map_err(|_| ZipError::Zip64)?;
    let record_end = record_offset.checked_add(56).ok_or(ZipError::Zip64)?;
    if record_end > data.len() {
        return Err(ZipError::Zip64);
    }
    if data[record_offset..record_offset + 4] != ZIP64_EOCD_SIGNATURE {
        return Err(ZipError::Zip64);
    }
    let count = read_u64(data, record_offset + 32)?;
    let size = read_u64(data, record_offset + 40)?;
    let offset = read_u64(data, record_offset + 48)?;
    Ok((count, size, offset))
}

fn read_zip64_extra(
    extra: &[u8],
    uncompressed: &mut u64,
    compressed: &mut u64,
    local_offset: &mut u64,
) -> Result<(), ZipError> {
    let mut cursor = 0;
    while cursor + 4 <= extra.len() {
        let id = read_u16(extra, cursor)?;
        let size = read_u16(extra, cursor + 2)? as usize;
        cursor += 4;
        let end = cursor.checked_add(size).ok_or(ZipError::Zip64)?;
        if end > extra.len() {
            return Err(ZipError::Zip64);
        }
        if id == 0x0001 {
            let mut field = cursor;
            if *uncompressed == u64::from(SENTINEL32) {
                *uncompressed = read_u64(extra, field)?;
                field += 8;
            }
            if *compressed == u64::from(SENTINEL32) {
                *compressed = read_u64(extra, field)?;
                field += 8;
            }
            if *local_offset == u64::from(SENTINEL32) {
                *local_offset = read_u64(extra, field)?;
            }
            return Ok(());
        }
        cursor = end;
    }
    Err(ZipError::Zip64)
}

fn local_data_offset(data: &[u8], offset: u64, compressed_size: u64) -> Result<usize, ZipError> {
    let offset = usize::try_from(offset).map_err(|_| ZipError::TooLarge)?;
    let header_end = offset.checked_add(30).ok_or(ZipError::TooLarge)?;
    if header_end > data.len() {
        return Err(ZipError::Truncated);
    }
    if data[offset..offset + 4] != LOCAL_SIGNATURE {
        return Err(ZipError::BadSignature {
            signature: data[offset..offset + 4].to_vec(),
            offset,
        });
    }
    let name_len = read_u16(data, offset + 26)? as usize;
    let extra_len = read_u16(data, offset + 28)? as usize;
    let start = offset
        .checked_add(30)
        .and_then(|value| value.checked_add(name_len))
        .and_then(|value| value.checked_add(extra_len))
        .ok_or(ZipError::Truncated)?;
    let end = start
        .checked_add(compressed_size as usize)
        .ok_or(ZipError::TooLarge)?;
    if end > data.len() {
        return Err(ZipError::Truncated);
    }
    Ok(start)
}

fn decode_name(bytes: &[u8], flags: u16) -> Result<String, ZipError> {
    if flags & (1 << 11) != 0 {
        String::from_utf8(bytes.to_vec()).map_err(|_| ZipError::InvalidName)
    } else {
        // Entry names produced by the Roblox setup packages are ASCII. Treat
        // any non-ASCII bytes as Latin-1 so the name is always usable.
        Ok(bytes.iter().map(|byte| char::from(*byte)).collect())
    }
}

fn normalize_name(name: &str) -> String {
    name.replace('\\', "/")
}

fn read_u16(data: &[u8], offset: usize) -> Result<u16, ZipError> {
    let bytes = data.get(offset..offset + 2).ok_or(ZipError::Truncated)?;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn read_u32(data: &[u8], offset: usize) -> Result<u32, ZipError> {
    let bytes = data.get(offset..offset + 4).ok_or(ZipError::Truncated)?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn read_u64(data: &[u8], offset: usize) -> Result<u64, ZipError> {
    let bytes = data.get(offset..offset + 8).ok_or(ZipError::Truncated)?;
    Ok(u64::from_le_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ]))
}
