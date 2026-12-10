//! Chunk framing and the payload layouts of the known chunk types.

use std::collections::{BTreeMap, HashSet};
use std::io::Write;

use rbx_variant::{Ref, SharedString};

use super::MAX_CHUNK_SIZE;
use super::MAX_INSTANCES;
use super::compression::{compress_lz4, decompress};
use super::cursor::Cursor;
use super::error::BinaryError;
use super::transform::read_referents;

/// The 14-byte magic and signature sequence that begins every binary file.
pub(crate) const MAGIC: [u8; 8] = *b"<roblox!";
/// The PNG-like signature that follows the ASCII magic.
pub(crate) const SIGNATURE: [u8; 6] = [0x89, 0xFF, 0x0D, 0x0A, 0x1A, 0x0A];
/// The fixed file header size.
pub(crate) const FILE_HEADER_SIZE: usize = 32;
/// The `END` chunk name, including its trailing NUL byte.
pub(crate) const END_NAME: [u8; 4] = *b"END\0";
/// The footer that a writer puts in the `END` chunk.
pub(crate) const END_PAYLOAD: [u8; 9] = *b"</roblox>";
/// The smallest payload this writer bothers compressing.
const COMPRESSION_THRESHOLD: usize = 256;

/// The header fields that this crate uses.
#[derive(Debug, Clone, Copy)]
#[allow(dead_code)] // The counts are advisory; reading never trusts them.
pub(crate) struct FileHeader {
    /// The number of class chunks the writer recorded.
    pub(crate) class_count: u32,
    /// The number of instances the writer recorded.
    pub(crate) instance_count: u32,
}

/// Parses the fixed 32-byte file header.
pub(crate) fn parse_file_header(data: &[u8]) -> Result<FileHeader, BinaryError> {
    if data.starts_with(b"<roblox") && !data.starts_with(&MAGIC) {
        return Err(BinaryError::XmlFormat);
    }
    if data.len() < FILE_HEADER_SIZE {
        return Err(BinaryError::UnexpectedEof);
    }
    if data[..8] != MAGIC {
        return Err(BinaryError::InvalidMagic);
    }
    if data[8..14] != SIGNATURE {
        return Err(BinaryError::InvalidMagic);
    }
    let version = u16::from_le_bytes([data[14], data[15]]);
    if version != 0 {
        return Err(BinaryError::UnsupportedVersion(version));
    }
    let class_count = u32::from_le_bytes([data[16], data[17], data[18], data[19]]);
    let instance_count = u32::from_le_bytes([data[20], data[21], data[22], data[23]]);
    // Bytes 24..32 are reserved and ignored on read.
    Ok(FileHeader {
        class_count,
        instance_count,
    })
}

/// Writes the fixed 32-byte file header.
pub(crate) fn write_file_header(
    writer: &mut impl Write,
    class_count: u32,
    instance_count: u32,
) -> Result<(), BinaryError> {
    writer.write_all(&MAGIC)?;
    writer.write_all(&SIGNATURE)?;
    writer.write_all(&0u16.to_le_bytes())?;
    writer.write_all(&class_count.to_le_bytes())?;
    writer.write_all(&instance_count.to_le_bytes())?;
    writer.write_all(&[0u8; 8])?;
    Ok(())
}

/// The seven chunk names this format defines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChunkKind {
    /// String-to-string metadata.
    Meta,
    /// Shared-string pool.
    Sstr,
    /// Class declaration and instance referents.
    Inst,
    /// Property values for one class.
    Prop,
    /// Parent associations.
    Prnt,
    /// Opaque signature block.
    Sign,
    /// Terminator.
    End,
    /// A chunk this reader does not know.
    Unknown,
}

impl ChunkKind {
    /// Classifies a raw four-byte chunk name.
    pub(crate) fn from_name(name: [u8; 4]) -> Self {
        match name {
            [b'M', b'E', b'T', b'A'] => Self::Meta,
            [b'S', b'S', b'T', b'R'] => Self::Sstr,
            [b'I', b'N', b'S', b'T'] => Self::Inst,
            [b'P', b'R', b'O', b'P'] => Self::Prop,
            [b'P', b'R', b'N', b'T'] => Self::Prnt,
            [b'S', b'I', b'G', b'N'] => Self::Sign,
            [b'E', b'N', b'D', b'\0'] => Self::End,
            _ => Self::Unknown,
        }
    }
}

/// One chunk's framing fields.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ChunkHeader {
    /// The chunk name.
    pub(crate) kind: ChunkKind,
    /// The compressed payload length, or zero when stored verbatim.
    pub(crate) compressed_len: u32,
    /// The payload length after decompression.
    pub(crate) uncompressed_len: u32,
}

/// Reads a 16-byte chunk header.
pub(crate) fn read_chunk_header(cursor: &mut Cursor<'_>) -> Result<ChunkHeader, BinaryError> {
    let name = cursor.take(4)?;
    let mut raw_name = [0u8; 4];
    raw_name.copy_from_slice(name);
    let compressed_len = cursor.read_u32_le()?;
    let uncompressed_len = cursor.read_u32_le()?;
    let _reserved = cursor.read_u32_le()?;
    Ok(ChunkHeader {
        kind: ChunkKind::from_name(raw_name),
        compressed_len,
        uncompressed_len,
    })
}

/// Writes one framed chunk, compressing it with LZ4 when that helps.
pub(crate) fn write_chunk(
    writer: &mut impl Write,
    name: [u8; 4],
    payload: &[u8],
    allow_compression: bool,
) -> Result<(), BinaryError> {
    if payload.len() > MAX_CHUNK_SIZE {
        return Err(BinaryError::ChunkTooLarge {
            declared: payload.len() as u64,
            limit: MAX_CHUNK_SIZE as u64,
        });
    }
    let compressed = if allow_compression && payload.len() >= COMPRESSION_THRESHOLD {
        let compressed = compress_lz4(payload);
        (compressed.len() < payload.len()).then_some(compressed)
    } else {
        None
    };
    let (compressed_len, uncompressed_len) = match &compressed {
        Some(compressed) => (compressed.len() as u32, payload.len() as u32),
        None => (0, payload.len() as u32),
    };
    writer.write_all(&name)?;
    writer.write_all(&compressed_len.to_le_bytes())?;
    writer.write_all(&uncompressed_len.to_le_bytes())?;
    writer.write_all(&0u32.to_le_bytes())?;
    match compressed {
        Some(compressed) => writer.write_all(&compressed)?,
        None => writer.write_all(payload)?,
    }
    Ok(())
}

/// Parses a `META` payload.
pub(crate) fn parse_meta(payload: &[u8]) -> Result<BTreeMap<String, String>, BinaryError> {
    let mut cursor = Cursor::new(payload);
    let entry_count = cursor.read_u32_le()?;
    let mut metadata = BTreeMap::new();
    for _ in 0..entry_count {
        let key = cursor.read_string_lossy()?;
        let value = cursor.read_string_lossy()?;
        metadata.insert(key, value);
    }
    if !cursor.is_empty() {
        return Err(BinaryError::InvalidChunk("trailing bytes in META chunk"));
    }
    Ok(metadata)
}

/// Parses an `SSTR` payload into shared strings, in file order.
pub(crate) fn parse_sstr(payload: &[u8]) -> Result<Vec<SharedString>, BinaryError> {
    let mut cursor = Cursor::new(payload);
    let version = cursor.read_u32_le()?;
    if version != 0 {
        return Err(BinaryError::InvalidChunk("unsupported SSTR version"));
    }
    let string_count = cursor.read_u32_le()?;
    let mut strings = Vec::new();
    for _ in 0..string_count {
        let _hash = cursor.take(16)?;
        let bytes = cursor.read_len_prefixed()?;
        strings.push(SharedString::new(bytes.to_vec()));
    }
    if !cursor.is_empty() {
        return Err(BinaryError::InvalidChunk("trailing bytes in SSTR chunk"));
    }
    Ok(strings)
}

/// The instances declared by one `INST` chunk.
#[derive(Debug, Clone)]
pub(crate) struct InstanceGroup {
    /// The class identifier used by `PROP` chunks.
    pub(crate) class_id: u32,
    /// The class name shared by every instance in the group.
    pub(crate) class_name: String,
    /// Instance referents, in `PROP` value order.
    pub(crate) referents: Vec<Ref>,
}

/// Parses an `INST` payload and checks referent uniqueness across the file.
pub(crate) fn parse_inst(
    payload: &[u8],
    seen_referents: &mut HashSet<Ref>,
) -> Result<InstanceGroup, BinaryError> {
    let mut cursor = Cursor::new(payload);
    let class_id = cursor.read_u32_le()?;
    let class_name = cursor.read_string_lossy()?;
    let object_format = cursor.read_u8()?;
    let instance_count = cursor.read_u32_le()? as usize;
    if instance_count > MAX_INSTANCES.saturating_sub(seen_referents.len()) {
        return Err(BinaryError::InvalidInstance(
            "INST chunk declares too many instances",
        ));
    }
    let raw_referents = read_referents(&mut cursor, instance_count)?;
    let mut referents = Vec::with_capacity(raw_referents.len());
    for raw in raw_referents {
        if raw < 0 {
            return Err(BinaryError::InvalidInstance(
                "INST chunk contains a negative referent",
            ));
        }
        let referent = Ref::new(raw as u64 + 1)
            .ok_or(BinaryError::InvalidInstance("invalid instance referent"))?;
        if !seen_referents.insert(referent) {
            return Err(BinaryError::InvalidInstance(
                "INST chunks repeat an instance referent",
            ));
        }
        referents.push(referent);
    }
    match object_format {
        0 => {}
        1 => {
            // Service markers. The tree has no service flag, so consume them.
            let _markers = cursor.take(instance_count)?;
        }
        _ => {
            return Err(BinaryError::InvalidInstance(
                "INST chunk uses an unknown object format",
            ));
        }
    }
    if !cursor.is_empty() {
        return Err(BinaryError::InvalidInstance("trailing bytes in INST chunk"));
    }
    Ok(InstanceGroup {
        class_id,
        class_name,
        referents,
    })
}

/// Parses a `PRNT` payload into `(child, parent)` pairs in file order.
pub(crate) fn parse_prnt(payload: &[u8]) -> Result<Vec<(Ref, Option<Ref>)>, BinaryError> {
    let mut cursor = Cursor::new(payload);
    let version = cursor.read_u8()?;
    if version != 0 {
        return Err(BinaryError::InvalidInstance("unsupported PRNT version"));
    }
    let association_count = cursor.read_u32_le()? as usize;
    if association_count > MAX_INSTANCES {
        return Err(BinaryError::InvalidInstance(
            "PRNT chunk declares too many associations",
        ));
    }
    let children = read_referents(&mut cursor, association_count)?;
    let parents = read_referents(&mut cursor, association_count)?;
    if !cursor.is_empty() {
        return Err(BinaryError::InvalidInstance("trailing bytes in PRNT chunk"));
    }
    let mut pairs = Vec::with_capacity(association_count);
    for (child, parent) in children.into_iter().zip(parents) {
        if child < 0 {
            return Err(BinaryError::InvalidInstance(
                "PRNT chunk contains a negative child referent",
            ));
        }
        let child = Ref::new(child as u64 + 1)
            .ok_or(BinaryError::InvalidInstance("invalid child referent"))?;
        let parent = match parent {
            -1 => None,
            value if value >= 0 => Some(
                Ref::new(value as u64 + 1)
                    .ok_or(BinaryError::InvalidInstance("invalid parent referent"))?,
            ),
            _ => {
                return Err(BinaryError::InvalidInstance(
                    "PRNT chunk contains an invalid parent referent",
                ));
            }
        };
        pairs.push((child, parent));
    }
    Ok(pairs)
}

/// Decompresses a chunk payload and returns its bytes.
pub(crate) fn chunk_payload<'a>(
    payload: &'a [u8],
    compressed_len: u32,
    uncompressed_len: u32,
) -> Result<std::borrow::Cow<'a, [u8]>, BinaryError> {
    decompress(payload, compressed_len, uncompressed_len)
}

#[cfg(test)]
mod tests {
    use super::super::compression::ZSTD_MAGIC;
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        text.split_whitespace()
            .map(|byte| u8::from_str_radix(byte, 16).expect("test hex byte"))
            .collect()
    }

    #[test]
    fn vector_7_1_1_file_header() {
        let bytes = hex("3C 72 6F 62 6C 6F 78 21 89 FF 0D 0A 1A 0A 00 00 \
             01 00 00 00 01 00 00 00 00 00 00 00 00 00 00 00");
        let header = parse_file_header(&bytes).expect("header");
        assert_eq!(header.class_count, 1);
        assert_eq!(header.instance_count, 1);
    }

    #[test]
    fn header_rejects_wrong_magic_version_and_xml() {
        let mut bytes = hex("3C 72 6F 62 6C 6F 78 21 89 FF 0D 0A 1A 0A 00 00 \
             01 00 00 00 01 00 00 00 00 00 00 00 00 00 00 00");
        bytes[0] = b'X';
        assert!(matches!(
            parse_file_header(&bytes),
            Err(BinaryError::InvalidMagic)
        ));

        let mut bytes = hex("3C 72 6F 62 6C 6F 78 21 89 FF 0D 0A 1A 0A 00 00 \
             01 00 00 00 01 00 00 00 00 00 00 00 00 00 00 00");
        bytes[14] = 1;
        assert!(matches!(
            parse_file_header(&bytes),
            Err(BinaryError::UnsupportedVersion(1))
        ));

        assert!(matches!(
            parse_file_header(b"<roblox version=\"4\">0123456789ABCDEF"),
            Err(BinaryError::XmlFormat)
        ));
        assert!(matches!(
            parse_file_header(b"<roblox>"),
            Err(BinaryError::XmlFormat)
        ));
        assert!(matches!(
            parse_file_header(b"short"),
            Err(BinaryError::UnexpectedEof)
        ));
    }

    #[test]
    fn vector_7_1_2_meta_payload_and_chunk() {
        let payload = hex("01 00 00 00 \
             12 00 00 00 45 78 70 6C 69 63 69 74 41 75 74 6F 4A 6F 69 6E 74 73 \
             04 00 00 00 74 72 75 65");
        let metadata = parse_meta(&payload).expect("metadata");
        assert_eq!(metadata.len(), 1);
        assert_eq!(
            metadata.get("ExplicitAutoJoints").map(String::as_str),
            Some("true")
        );

        let framed = hex("4D 45 54 41 00 00 00 00 22 00 00 00 00 00 00 00 \
             01 00 00 00 \
             12 00 00 00 45 78 70 6C 69 63 69 74 41 75 74 6F 4A 6F 69 6E 74 73 \
             04 00 00 00 74 72 75 65");
        let mut written = Vec::new();
        write_chunk(&mut written, *b"META", &payload, true).expect("chunk");
        assert_eq!(written, framed);
    }

    #[test]
    fn vector_7_1_3_sstr_payload() {
        let payload = hex("00 00 00 00 01 00 00 00 \
             00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 \
             06 00 00 00 73 68 61 72 65 64");
        let strings = parse_sstr(&payload).expect("shared strings");
        assert_eq!(strings.len(), 1);
        assert_eq!(strings[0].as_bytes(), b"shared");
    }

    #[test]
    fn vector_7_1_4_inst_payload_one_folder() {
        let payload = hex("00 00 00 00 \
             06 00 00 00 46 6F 6C 64 65 72 \
             00 \
             01 00 00 00 \
             00 00 00 00");
        let mut seen = HashSet::new();
        let group = parse_inst(&payload, &mut seen).expect("INST");
        assert_eq!(group.class_id, 0);
        assert_eq!(group.class_name, "Folder");
        assert_eq!(group.referents, [Ref::new(1).expect("ref")]);
    }

    #[test]
    fn vector_7_1_5_inst_payload_two_folders() {
        let payload = hex("00 00 00 00 \
             06 00 00 00 46 6F 6C 64 65 72 \
             00 \
             02 00 00 00 \
             00 00 00 00 00 00 00 02");
        let mut seen = HashSet::new();
        let group = parse_inst(&payload, &mut seen).expect("INST");
        assert_eq!(
            group.referents,
            [Ref::new(1).expect("ref"), Ref::new(2).expect("ref")]
        );
    }

    #[test]
    fn vector_7_1_7_prnt_payload_one_root() {
        let payload = hex("00 \
             01 00 00 00 \
             00 00 00 00 \
             00 00 00 01");
        assert_eq!(
            parse_prnt(&payload).expect("PRNT"),
            [(Ref::new(1).expect("ref"), None)]
        );
    }

    #[test]
    fn vector_7_1_8_prnt_payload_post_order() {
        let payload = hex("00 \
             02 00 00 00 \
             00 00 00 00 00 00 02 01 \
             00 00 00 00 00 00 00 01");
        assert_eq!(
            parse_prnt(&payload).expect("PRNT"),
            [
                (Ref::new(2).expect("ref"), Some(Ref::new(1).expect("ref"))),
                (Ref::new(1).expect("ref"), None),
            ]
        );
    }

    #[test]
    fn vector_7_1_9_end_chunk() {
        let expected = hex("45 4E 44 00 00 00 00 00 09 00 00 00 00 00 00 00 \
             3C 2F 72 6F 62 6C 6F 78 3E");
        let mut written = Vec::new();
        write_chunk(&mut written, END_NAME, &END_PAYLOAD, false).expect("END");
        assert_eq!(written, expected);
        let mut cursor = Cursor::new(&written);
        let header = read_chunk_header(&mut cursor).expect("chunk header");
        assert_eq!(header.kind, ChunkKind::End);
        assert_eq!(header.compressed_len, 0);
        assert_eq!(header.uncompressed_len, 9);
    }

    #[test]
    fn compression_round_trips_lz4_and_zstd() {
        let payload: Vec<u8> = (0..2048u32).map(|value| (value % 7) as u8).collect();

        let mut framed = Vec::new();
        write_chunk(&mut framed, *b"PROP", &payload, true).expect("lz4 chunk");
        let mut cursor = Cursor::new(&framed);
        let header = read_chunk_header(&mut cursor).expect("header");
        assert!(header.compressed_len > 0);
        let raw = cursor
            .take(header.compressed_len as usize)
            .expect("payload");
        assert_eq!(
            chunk_payload(raw, header.compressed_len, header.uncompressed_len)
                .expect("lz4")
                .as_ref(),
            payload.as_slice()
        );

        let zstd = ruzstd::encoding::compress_to_vec(
            payload.as_slice(),
            ruzstd::encoding::CompressionLevel::Fastest,
        );
        assert!(zstd.starts_with(&ZSTD_MAGIC));
        let mut framed = Vec::new();
        framed.extend_from_slice(b"PROP");
        framed.extend_from_slice(&(zstd.len() as u32).to_le_bytes());
        framed.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        framed.extend_from_slice(&[0u8; 4]);
        framed.extend_from_slice(&zstd);
        let mut cursor = Cursor::new(&framed);
        let header = read_chunk_header(&mut cursor).expect("header");
        let raw = cursor
            .take(header.compressed_len as usize)
            .expect("payload");
        assert_eq!(
            chunk_payload(raw, header.compressed_len, header.uncompressed_len)
                .expect("zstd")
                .as_ref(),
            payload.as_slice()
        );
    }
}
