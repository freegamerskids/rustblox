//! Parsing of a complete binary file into a [`Tree`].

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;

use rbx_variant::{Ref, SharedString};

use super::chunk::{
    FILE_HEADER_SIZE, InstanceGroup, chunk_payload, parse_file_header, parse_inst, parse_meta,
    parse_prnt, parse_sstr, read_chunk_header,
};
use super::cursor::Cursor;
use super::error::BinaryError;
use super::value::{DecodedValues, decode_values};
use super::{MAX_CHUNK_SIZE, MAX_CHUNKS};
use crate::{Item, NoPropertyTypes, PropertyType, PropertyTypes, Tree};

/// A chunk whose payload is decoded in the second pass.
struct PendingChunk<'a> {
    payload: &'a [u8],
    compressed_len: u32,
    uncompressed_len: u32,
}

impl PendingChunk<'_> {
    fn bytes(&self) -> Result<Cow<'_, [u8]>, BinaryError> {
        chunk_payload(self.payload, self.compressed_len, self.uncompressed_len)
    }
}

/// Reads a binary place or model file.
///
/// The returned tree contains every instance the file declares. Property
/// chunks of unknown type, and known types without a `Variant` representation
/// (the legacy quaternion CFrame), are skipped while the rest of the file
/// still loads.
///
/// The reader decodes by wire type alone. Use [`BinaryReader::with_property_types`]
/// when the reflection-declared property types are available, so values whose
/// carriers share a wire encoding (`String`/`ProtectedString`/`ContentId`/
/// `BinaryString`, and `SharedString`/`NetAssetRef`) decode to the right one.
pub fn read(bytes: &[u8]) -> Result<Tree, BinaryError> {
    BinaryReader::new().read(bytes)
}

/// A binary reader configured with an optional property-type provider.
///
/// A provider makes the reader descriptor-first: when it knows the class, a
/// property it cannot name is skipped, and the declared type selects the
/// carrier for the shared wire encodings.
#[derive(Clone)]
pub struct BinaryReader<'types> {
    property_types: &'types dyn PropertyTypes,
}

impl fmt::Debug for BinaryReader<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BinaryReader")
            .finish_non_exhaustive()
    }
}

impl Default for BinaryReader<'static> {
    fn default() -> Self {
        Self::new()
    }
}

impl BinaryReader<'static> {
    /// Creates a reader that decodes by wire type alone.
    pub fn new() -> Self {
        Self {
            property_types: &NoPropertyTypes,
        }
    }
}

impl<'types> BinaryReader<'types> {
    /// Supplies a provider that knows which classes and properties exist.
    ///
    /// When the provider knows a class, its answer is authoritative: a
    /// property it does not name is skipped and a known property decodes its
    /// shared wire encoding using the declared type.
    pub fn with_property_types<'next>(
        self,
        property_types: &'next dyn PropertyTypes,
    ) -> BinaryReader<'next> {
        BinaryReader { property_types }
    }

    /// Parses a binary document.
    pub fn read(&self, bytes: &[u8]) -> Result<Tree, BinaryError> {
        read_document(bytes, self.property_types)
    }
}

fn read_document(bytes: &[u8], property_types: &dyn PropertyTypes) -> Result<Tree, BinaryError> {
    let _header = parse_file_header(bytes)?;
    let mut cursor = Cursor::new(&bytes[FILE_HEADER_SIZE..]);

    let mut metadata = BTreeMap::new();
    let mut saw_metadata = false;
    let mut shared_strings: Vec<SharedString> = Vec::new();
    let mut saw_shared_strings = false;
    let mut groups: Vec<InstanceGroup> = Vec::new();
    let mut group_by_class_id: HashMap<u32, usize> = HashMap::new();
    let mut seen_referents: HashSet<Ref> = HashSet::new();
    let mut pending_properties: Vec<PendingChunk<'_>> = Vec::new();
    let mut pending_parents: Option<PendingChunk<'_>> = None;
    let mut saw_end = false;
    let mut chunk_count = 0usize;

    while !cursor.is_empty() {
        chunk_count += 1;
        if chunk_count > MAX_CHUNKS {
            return Err(BinaryError::TooManyChunks { limit: MAX_CHUNKS });
        }
        let header = read_chunk_header(&mut cursor)?;
        if header.compressed_len != 0 && header.compressed_len < 4 {
            return Err(BinaryError::InvalidChunk(
                "compressed chunk is shorter than four bytes",
            ));
        }
        // Only chunks this reader decodes are subject to the output-size
        // limit; an unknown or opaque chunk is skipped by its framing even if
        // a future writer declares a larger uncompressed size for it.
        let decoded_here = matches!(
            header.kind,
            super::chunk::ChunkKind::Meta
                | super::chunk::ChunkKind::Sstr
                | super::chunk::ChunkKind::Inst
                | super::chunk::ChunkKind::Prop
                | super::chunk::ChunkKind::Prnt
        );
        let largest = (header.compressed_len as u64).max(header.uncompressed_len as u64);
        if decoded_here && largest > MAX_CHUNK_SIZE as u64 {
            return Err(BinaryError::ChunkTooLarge {
                declared: largest,
                limit: MAX_CHUNK_SIZE as u64,
            });
        }
        let payload_size = if header.compressed_len == 0 {
            header.uncompressed_len as usize
        } else {
            header.compressed_len as usize
        };
        let payload = cursor.take(payload_size)?;

        match header.kind {
            super::chunk::ChunkKind::End => {
                saw_end = true;
                break;
            }
            super::chunk::ChunkKind::Meta => {
                if saw_metadata {
                    return Err(BinaryError::DuplicateChunk("META"));
                }
                saw_metadata = true;
                let decoded =
                    chunk_payload(payload, header.compressed_len, header.uncompressed_len)?;
                metadata = parse_meta(&decoded)?;
            }
            super::chunk::ChunkKind::Sstr => {
                if saw_shared_strings {
                    return Err(BinaryError::DuplicateChunk("SSTR"));
                }
                saw_shared_strings = true;
                let decoded =
                    chunk_payload(payload, header.compressed_len, header.uncompressed_len)?;
                shared_strings = parse_sstr(&decoded)?;
            }
            super::chunk::ChunkKind::Inst => {
                let decoded =
                    chunk_payload(payload, header.compressed_len, header.uncompressed_len)?;
                let group = parse_inst(&decoded, &mut seen_referents)?;
                if group_by_class_id.contains_key(&group.class_id) {
                    return Err(BinaryError::InvalidInstance(
                        "INST chunks repeat a class identifier",
                    ));
                }
                group_by_class_id.insert(group.class_id, groups.len());
                groups.push(group);
            }
            super::chunk::ChunkKind::Prop => pending_properties.push(PendingChunk {
                payload,
                compressed_len: header.compressed_len,
                uncompressed_len: header.uncompressed_len,
            }),
            super::chunk::ChunkKind::Prnt => {
                if pending_parents.is_some() {
                    return Err(BinaryError::DuplicateChunk("PRNT"));
                }
                pending_parents = Some(PendingChunk {
                    payload,
                    compressed_len: header.compressed_len,
                    uncompressed_len: header.uncompressed_len,
                });
            }
            // A signature cannot be verified and is not needed to load.
            super::chunk::ChunkKind::Sign => {}
            // Unknown chunks are skipped by the framing.
            super::chunk::ChunkKind::Unknown => {}
        }
    }

    if !saw_end {
        return Err(BinaryError::MissingEndChunk);
    }
    let pending_parents = pending_parents.ok_or(BinaryError::MissingParentChunk)?;

    let mut items: HashMap<Ref, Item> = HashMap::with_capacity(seen_referents.len());
    for group in &groups {
        for &referent in &group.referents {
            items.insert(
                referent,
                Item {
                    referent,
                    class: group.class_name.clone(),
                    properties: BTreeMap::new(),
                    children: Vec::new(),
                    parent: None,
                },
            );
        }
    }

    for pending in pending_properties {
        let decoded = pending.bytes()?;
        let mut cursor = Cursor::new(decoded.as_ref());
        let class_id = cursor.read_u32_le()?;
        let class_index = *group_by_class_id
            .get(&class_id)
            .ok_or(BinaryError::InvalidProperty(
                "PROP chunk names a class with no INST chunk",
            ))?;
        let property_name = cursor.read_string_lossy()?;
        if cursor.is_empty() {
            // A chunk that ends after the property name is from a newer
            // writer; ignore it rather than inventing a value.
            continue;
        }
        let type_id = cursor.read_u8()?;
        let group = &groups[class_index];
        if group.referents.is_empty() {
            continue;
        }
        let declared: Option<PropertyType> = if property_types.knows_class(&group.class_name) {
            match property_types.property_type(&group.class_name, &property_name) {
                Some(property_type) => Some(property_type),
                // The descriptor database does not name this property, so
                // its value cannot be interpreted. Skip it as the format
                // requires instead of inventing a property.
                None => continue,
            }
        } else {
            None
        };
        match decode_values(
            type_id,
            &mut cursor,
            group.referents.len(),
            &shared_strings,
            declared,
        )? {
            DecodedValues::Skip => continue,
            DecodedValues::Values(values) => {
                if !cursor.is_empty() {
                    return Err(BinaryError::InvalidProperty(
                        "trailing bytes after property values",
                    ));
                }
                for (referent, value) in group.referents.iter().zip(values) {
                    let item = items.get_mut(referent).ok_or(BinaryError::InvalidProperty(
                        "PROP chunk value belongs to an unknown instance",
                    ))?;
                    item.properties.insert(property_name.clone(), value);
                }
            }
        }
    }

    let decoded_parents = pending_parents.bytes()?;
    let associations = parse_prnt(&decoded_parents)?;
    let mut roots = Vec::new();
    let mut listed_children: HashSet<Ref> = HashSet::new();
    for (child, parent) in associations {
        if !items.contains_key(&child) {
            return Err(BinaryError::InvalidInstance(
                "PRNT chunk names a child that no INST chunk declares",
            ));
        }
        if !listed_children.insert(child) {
            return Err(BinaryError::InvalidInstance(
                "PRNT chunk lists a child more than once",
            ));
        }
        if let Some(parent) = parent {
            if parent == child {
                return Err(BinaryError::InvalidInstance(
                    "an instance cannot be its own parent",
                ));
            }
            let parent_item = items.get_mut(&parent).ok_or(BinaryError::InvalidInstance(
                "PRNT chunk names a parent that no INST chunk declares",
            ))?;
            parent_item.children.push(child);
        } else {
            roots.push(child);
        }
        let item = items.get_mut(&child).ok_or(BinaryError::InvalidInstance(
            "PRNT chunk names a child that no INST chunk declares",
        ))?;
        item.parent = parent;
    }

    // Instances with no PRNT association have no parent information; treat
    // them as roots, after the associations that were listed.
    for group in &groups {
        for &referent in &group.referents {
            if !listed_children.contains(&referent) {
                roots.push(referent);
            }
        }
    }

    reject_parent_cycles(&items)?;

    Ok(Tree {
        roots,
        items,
        metadata,
    })
}

/// Rejects parent links that never reach a root.
fn reject_parent_cycles(items: &HashMap<Ref, Item>) -> Result<(), BinaryError> {
    let mut state: HashMap<Ref, u8> = HashMap::with_capacity(items.len());
    for &start in items.keys() {
        if state.get(&start).copied().unwrap_or(0) == 2 {
            continue;
        }
        let mut path = Vec::new();
        let mut current = Some(start);
        while let Some(referent) = current {
            match state.get(&referent).copied().unwrap_or(0) {
                2 => break,
                1 => {
                    return Err(BinaryError::InvalidInstance("parent links form a cycle"));
                }
                _ => {}
            }
            state.insert(referent, 1);
            path.push(referent);
            current = items.get(&referent).and_then(|item| item.parent);
        }
        for referent in path {
            state.insert(referent, 2);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binary::MAX_INSTANCES;
    use crate::binary::chunk::{END_NAME, END_PAYLOAD, write_chunk, write_file_header};
    use crate::binary::error::BinaryError;

    fn hex(text: &str) -> Vec<u8> {
        text.split_whitespace()
            .map(|byte| u8::from_str_radix(byte, 16).expect("test hex byte"))
            .collect()
    }

    fn file(instance_count: u32, chunks: &[Vec<u8>]) -> Vec<u8> {
        let mut bytes = Vec::new();
        write_file_header(&mut bytes, 0, instance_count).expect("header");
        for chunk in chunks {
            bytes.extend_from_slice(chunk);
        }
        bytes
    }

    fn chunk(name: [u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        write_chunk(&mut bytes, name, payload, false).expect("chunk");
        bytes
    }

    fn end_chunk() -> Vec<u8> {
        let mut bytes = Vec::new();
        write_chunk(&mut bytes, END_NAME, &END_PAYLOAD, false).expect("END");
        bytes
    }

    fn folder_tree(referent: u64, name: &str) -> Tree {
        let referent = Ref::new(referent).expect("ref");
        let mut item = Item {
            referent,
            class: String::from("Folder"),
            properties: BTreeMap::new(),
            children: Vec::new(),
            parent: None,
        };
        item.properties.insert(
            String::from("Name"),
            rbx_variant::Variant::String(name.into()),
        );
        Tree {
            roots: vec![referent],
            items: HashMap::from([(referent, item)]),
            metadata: BTreeMap::new(),
        }
    }

    #[test]
    fn vector_7_1_10_complete_file() {
        let bytes = hex("3C 72 6F 62 6C 6F 78 21 89 FF 0D 0A 1A 0A 00 00 \
             01 00 00 00 01 00 00 00 00 00 00 00 00 00 00 00 \
             49 4E 53 54 00 00 00 00 17 00 00 00 00 00 00 00 \
             00 00 00 00 06 00 00 00 46 6F 6C 64 65 72 00 \
             01 00 00 00 00 00 00 00 \
             50 52 4F 50 00 00 00 00 12 00 00 00 00 00 00 00 \
             00 00 00 00 04 00 00 00 4E 61 6D 65 01 \
             01 00 00 00 41 \
             50 52 4E 54 00 00 00 00 0D 00 00 00 00 00 00 00 \
             00 01 00 00 00 00 00 00 00 00 00 00 01 \
             45 4E 44 00 00 00 00 00 09 00 00 00 00 00 00 00 \
             3C 2F 72 6F 62 6C 6F 78 3E");
        let tree = read(&bytes).expect("tree");
        assert_eq!(tree, folder_tree(1, "A"));
    }

    #[test]
    fn vector_7_1_6_prop_name() {
        let inst = hex("00 00 00 00 \
             06 00 00 00 46 6F 6C 64 65 72 \
             00 \
             01 00 00 00 \
             00 00 00 00");
        let prop = hex("00 00 00 00 \
             04 00 00 00 4E 61 6D 65 \
             01 \
             01 00 00 00 41");
        let prnt = hex("00 01 00 00 00 00 00 00 00 00 00 00 01");
        let bytes = file(
            1,
            &[
                chunk(*b"INST", &inst),
                chunk(*b"PROP", &prop),
                chunk(*b"PRNT", &prnt),
                end_chunk(),
            ],
        );
        let tree = read(&bytes).expect("tree");
        let referent = Ref::new(1).expect("ref");
        assert_eq!(
            tree.items[&referent].properties.get("Name"),
            Some(&rbx_variant::Variant::String(String::from("A")))
        );
    }

    #[test]
    fn sstr_after_prop_is_resolved() {
        let inst = hex("00 00 00 00 \
             06 00 00 00 46 6F 6C 64 65 72 \
             00 \
             01 00 00 00 \
             00 00 00 00");
        let prop = hex("00 00 00 00 \
             04 00 00 00 4E 61 6D 65 \
             1C \
             00 00 00 00");
        let sstr = hex("00 00 00 00 01 00 00 00 \
             00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 \
             06 00 00 00 73 68 61 72 65 64");
        let prnt = hex("00 01 00 00 00 00 00 00 00 00 00 00 01");
        let bytes = file(
            1,
            &[
                chunk(*b"INST", &inst),
                chunk(*b"PROP", &prop),
                chunk(*b"SSTR", &sstr),
                chunk(*b"PRNT", &prnt),
                end_chunk(),
            ],
        );
        let tree = read(&bytes).expect("tree");
        let referent = Ref::new(1).expect("ref");
        assert_eq!(
            tree.items[&referent].properties.get("Name"),
            Some(&rbx_variant::Variant::SharedString(SharedString::new(
                b"shared".to_vec()
            )))
        );
    }

    #[test]
    fn vector_7_1_2_meta_is_read() {
        let payload = hex("01 00 00 00 \
             12 00 00 00 45 78 70 6C 69 63 69 74 41 75 74 6F 4A 6F 69 6E 74 73 \
             04 00 00 00 74 72 75 65");
        let prnt = hex("00 00 00 00 00");
        let bytes = file(
            0,
            &[
                chunk(*b"META", &payload),
                chunk(*b"PRNT", &prnt),
                end_chunk(),
            ],
        );
        let tree = read(&bytes).expect("tree");
        assert_eq!(
            tree.metadata.get("ExplicitAutoJoints").map(String::as_str),
            Some("true")
        );
        assert!(tree.items.is_empty());
    }

    #[test]
    fn unknown_chunks_and_sign_are_skipped() {
        let prnt = hex("00 00 00 00 00");
        let mut bytes = file(
            0,
            &[
                chunk(*b"JUNK", &[1, 2, 3, 4]),
                chunk(*b"SIGN", &[9, 9]),
                chunk(*b"PRNT", &prnt),
                end_chunk(),
            ],
        );
        bytes.extend_from_slice(&[0xAA; 5]); // trailing padding is ignored
        let tree = read(&bytes).expect("tree");
        assert!(tree.items.is_empty());

        // An unknown chunk with a huge declared uncompressed size is skipped
        // by its compressed framing; the reader never decompresses it.
        let mut bytes = hex("3C 72 6F 62 6C 6F 78 21 89 FF 0D 0A 1A 0A 00 00 \
             00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00");
        bytes.extend_from_slice(b"JUNK");
        bytes.extend_from_slice(&4u32.to_le_bytes());
        bytes.extend_from_slice(&(MAX_CHUNK_SIZE as u32 + 1).to_le_bytes());
        bytes.extend_from_slice(&[0u8; 4]);
        bytes.extend_from_slice(&[0xAA; 4]);
        bytes.extend_from_slice(&chunk(*b"PRNT", &prnt));
        bytes.extend_from_slice(&end_chunk());
        let tree = read(&bytes).expect("unknown chunk skipped");
        assert!(tree.items.is_empty());
    }

    #[test]
    fn unknown_property_types_are_skipped() {
        let inst = hex("00 00 00 00 06 00 00 00 46 6F 6C 64 65 72 00 01 00 00 00 00 00 00 00");
        let prop = hex("00 00 00 00 04 00 00 00 4E 61 6D 65 7F DE AD BE EF");
        let prnt = hex("00 01 00 00 00 00 00 00 00 00 00 00 01");
        let bytes = file(
            1,
            &[
                chunk(*b"INST", &inst),
                chunk(*b"PROP", &prop),
                chunk(*b"PRNT", &prnt),
                end_chunk(),
            ],
        );
        let tree = read(&bytes).expect("tree");
        assert!(tree.items[&Ref::new(1).expect("ref")].properties.is_empty());
    }

    #[test]
    fn property_chunk_without_a_type_byte_is_ignored() {
        let inst = hex("00 00 00 00 06 00 00 00 46 6F 6C 64 65 72 00 01 00 00 00 00 00 00 00");
        let prop = hex("00 00 00 00 04 00 00 00 4E 61 6D 65");
        let prnt = hex("00 01 00 00 00 00 00 00 00 00 00 00 01");
        let bytes = file(
            1,
            &[
                chunk(*b"INST", &inst),
                chunk(*b"PROP", &prop),
                chunk(*b"PRNT", &prnt),
                end_chunk(),
            ],
        );
        let tree = read(&bytes).expect("tree");
        assert!(tree.items[&Ref::new(1).expect("ref")].properties.is_empty());
    }

    #[test]
    fn truncated_and_missing_terminators_are_errors() {
        let bytes = hex("3C 72 6F 62 6C 6F 78 21 89 FF 0D 0A 1A 0A 00 00 \
             01 00 00 00 01 00 00 00 00 00 00 00 00 00 00 00");
        assert!(matches!(read(&bytes), Err(BinaryError::MissingEndChunk)));

        let mut truncated = bytes.clone();
        truncated.extend_from_slice(b"MET");
        assert!(matches!(read(&truncated), Err(BinaryError::UnexpectedEof)));

        let mut bad_lengths = bytes;
        bad_lengths.extend_from_slice(b"META");
        bad_lengths.extend_from_slice(&100u32.to_le_bytes());
        bad_lengths.extend_from_slice(&10u32.to_le_bytes());
        bad_lengths.extend_from_slice(&[0u8; 4]);
        assert!(matches!(
            read(&bad_lengths),
            Err(BinaryError::UnexpectedEof)
        ));
    }

    #[test]
    fn bad_magic_and_xml_are_reported() {
        assert!(matches!(read(b""), Err(BinaryError::UnexpectedEof)));
        assert!(matches!(
            read(b"not a binary file at all, definitely not"),
            Err(BinaryError::InvalidMagic)
        ));
        assert!(matches!(
            read(b"<roblox version=\"4\">0123456789ABCDEF"),
            Err(BinaryError::XmlFormat)
        ));
        assert!(matches!(read(b"<roblox>"), Err(BinaryError::XmlFormat)));
    }

    #[test]
    fn malformed_compressed_payloads_are_errors() {
        let mut zstd = hex("3C 72 6F 62 6C 6F 78 21 89 FF 0D 0A 1A 0A 00 00 \
             00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00");
        zstd.extend_from_slice(b"META");
        zstd.extend_from_slice(&4u32.to_le_bytes());
        zstd.extend_from_slice(&64u32.to_le_bytes());
        zstd.extend_from_slice(&[0u8; 4]);
        zstd.extend_from_slice(&[0x28, 0xB5, 0x2F, 0xFD]);
        assert!(matches!(read(&zstd), Err(BinaryError::Decompression(_))));

        let mut lz4 = hex("3C 72 6F 62 6C 6F 78 21 89 FF 0D 0A 1A 0A 00 00 \
             00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00");
        lz4.extend_from_slice(b"META");
        lz4.extend_from_slice(&4u32.to_le_bytes());
        lz4.extend_from_slice(&64u32.to_le_bytes());
        lz4.extend_from_slice(&[0u8; 4]);
        lz4.extend_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF]);
        assert!(matches!(read(&lz4), Err(BinaryError::Decompression(_))));
    }

    #[test]
    fn missing_prnt_is_an_error() {
        let bytes = file(0, &[end_chunk()]);
        assert!(matches!(read(&bytes), Err(BinaryError::MissingParentChunk)));
    }

    #[test]
    fn duplicate_singleton_chunks_are_rejected() {
        let prnt = hex("00 00 00 00 00");
        let meta = hex("00 00 00 00");
        let bytes = file(
            0,
            &[
                chunk(*b"META", &meta),
                chunk(*b"META", &meta),
                chunk(*b"PRNT", &prnt),
                end_chunk(),
            ],
        );
        assert!(matches!(
            read(&bytes),
            Err(BinaryError::DuplicateChunk("META"))
        ));

        let bytes = file(
            0,
            &[
                chunk(*b"SSTR", &hex("00 00 00 00 00 00 00 00")),
                chunk(*b"SSTR", &hex("00 00 00 00 00 00 00 00")),
                chunk(*b"PRNT", &prnt),
                end_chunk(),
            ],
        );
        assert!(matches!(
            read(&bytes),
            Err(BinaryError::DuplicateChunk("SSTR"))
        ));

        let bytes = file(
            0,
            &[chunk(*b"PRNT", &prnt), chunk(*b"PRNT", &prnt), end_chunk()],
        );
        assert!(matches!(
            read(&bytes),
            Err(BinaryError::DuplicateChunk("PRNT"))
        ));
    }

    #[test]
    fn malformed_referents_and_parents_are_rejected() {
        // Two folders, then a PRNT chunk that lists folder 0 twice.
        let inst =
            hex("00 00 00 00 06 00 00 00 46 6F 6C 64 65 72 00 02 00 00 00 00 00 00 00 00 00 00 02");
        let duplicate = hex("00 02 00 00 00 \
             00 00 00 00 00 00 00 00 \
             00 00 00 00 00 00 01 00");
        let bytes = file(
            2,
            &[
                chunk(*b"INST", &inst),
                chunk(*b"PRNT", &duplicate),
                end_chunk(),
            ],
        );
        assert!(matches!(
            read(&bytes),
            Err(BinaryError::InvalidInstance(
                "PRNT chunk lists a child more than once"
            ))
        ));

        // One child whose parent referent names no instance.
        let bad_parent = hex("00 01 00 00 00 \
             00 00 00 00 \
             00 00 00 06");
        let bytes = file(
            1,
            &[
                chunk(*b"INST", &inst),
                chunk(*b"PRNT", &bad_parent),
                end_chunk(),
            ],
        );
        assert!(matches!(
            read(&bytes),
            Err(BinaryError::InvalidInstance(
                "PRNT chunk names a parent that no INST chunk declares"
            ))
        ));
    }

    #[test]
    fn parent_cycles_are_rejected() {
        let inst =
            hex("00 00 00 00 06 00 00 00 46 6F 6C 64 65 72 00 02 00 00 00 00 00 00 00 00 00 00 02");
        // child 0 -> parent 1, child 1 -> parent 0
        let cycle = hex("00 02 00 00 00 \
             00 00 00 00 00 00 00 02 \
             00 00 00 00 00 00 02 01");
        let bytes = file(
            2,
            &[chunk(*b"INST", &inst), chunk(*b"PRNT", &cycle), end_chunk()],
        );
        assert!(matches!(
            read(&bytes),
            Err(BinaryError::InvalidInstance("parent links form a cycle"))
        ));
    }

    #[test]
    fn property_trailing_bytes_and_value_errors_are_rejected() {
        let inst = hex("00 00 00 00 06 00 00 00 46 6F 6C 64 65 72 00 01 00 00 00 00 00 00 00");
        let prnt = hex("00 01 00 00 00 00 00 00 00 00 00 00 01");
        let trailing = hex("00 00 00 00 04 00 00 00 4E 61 6D 65 02 01 00");
        let bytes = file(
            1,
            &[
                chunk(*b"INST", &inst),
                chunk(*b"PROP", &trailing),
                chunk(*b"PRNT", &prnt),
                end_chunk(),
            ],
        );
        assert!(matches!(
            read(&bytes),
            Err(BinaryError::InvalidProperty(
                "trailing bytes after property values"
            ))
        ));

        // Unknown CFrame selector.
        let bad_cframe = hex("00 00 00 00 06 00 00 00 43 46 72 61 6D 65 10 01");
        let bytes = file(
            1,
            &[
                chunk(*b"INST", &inst),
                chunk(*b"PROP", &bad_cframe),
                chunk(*b"PRNT", &prnt),
                end_chunk(),
            ],
        );
        assert!(matches!(
            read(&bytes),
            Err(BinaryError::InvalidProperty(
                "CFrame has an unknown rotation selector"
            ))
        ));
    }

    #[test]
    fn property_for_unknown_class_is_rejected() {
        let prop = hex("09 00 00 00 04 00 00 00 4E 61 6D 65 01 01 00 00 00 41");
        let prnt = hex("00 00 00 00 00");
        let bytes = file(
            0,
            &[chunk(*b"PROP", &prop), chunk(*b"PRNT", &prnt), end_chunk()],
        );
        assert!(matches!(
            read(&bytes),
            Err(BinaryError::InvalidProperty(
                "PROP chunk names a class with no INST chunk"
            ))
        ));
    }

    #[test]
    fn shared_string_indices_are_checked() {
        let inst = hex("00 00 00 00 06 00 00 00 46 6F 6C 64 65 72 00 01 00 00 00 00 00 00 00");
        let prop = hex("00 00 00 00 04 00 00 00 4E 61 6D 65 1C 00 00 00 01");
        let prnt = hex("00 01 00 00 00 00 00 00 00 00 00 00 01");
        let bytes = file(
            1,
            &[
                chunk(*b"INST", &inst),
                chunk(*b"PROP", &prop),
                chunk(*b"PRNT", &prnt),
                end_chunk(),
            ],
        );
        assert!(matches!(
            read(&bytes),
            Err(BinaryError::InvalidProperty(
                "shared string index is out of range"
            ))
        ));
    }

    #[test]
    fn too_large_chunk_length_is_rejected_before_reading() {
        let mut bytes = hex("3C 72 6F 62 6C 6F 78 21 89 FF 0D 0A 1A 0A 00 00 \
             00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00");
        bytes.extend_from_slice(b"PROP");
        bytes.extend_from_slice(&(MAX_CHUNK_SIZE as u32 + 1).to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&[0u8; 4]);
        assert!(matches!(
            read(&bytes),
            Err(BinaryError::ChunkTooLarge { .. })
        ));

        // A small compressed payload may not claim a huge output size.
        let mut bytes = hex("3C 72 6F 62 6C 6F 78 21 89 FF 0D 0A 1A 0A 00 00 \
             00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00");
        bytes.extend_from_slice(b"PROP");
        bytes.extend_from_slice(&4u32.to_le_bytes());
        bytes.extend_from_slice(&(MAX_CHUNK_SIZE as u32 + 1).to_le_bytes());
        bytes.extend_from_slice(&[0u8; 4]);
        bytes.extend_from_slice(&[0u8; 4]);
        assert!(matches!(
            read(&bytes),
            Err(BinaryError::ChunkTooLarge { .. })
        ));
    }

    #[test]
    fn instance_count_is_capped() {
        let mut bytes = hex("3C 72 6F 62 6C 6F 78 21 89 FF 0D 0A 1A 0A 00 00 \
             00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00");
        // INST with a count larger than the per-chunk limit and no payload.
        let mut payload = Vec::new();
        payload.extend_from_slice(&0u32.to_le_bytes());
        payload.extend_from_slice(&6u32.to_le_bytes());
        payload.extend_from_slice(b"Folder");
        payload.push(0);
        payload.extend_from_slice(&(MAX_INSTANCES as u32 + 1).to_le_bytes());
        bytes.extend_from_slice(&chunk(*b"INST", &payload));
        assert!(matches!(
            read(&bytes),
            Err(BinaryError::InvalidInstance(
                "INST chunk declares too many instances"
            ))
        ));
    }
}
