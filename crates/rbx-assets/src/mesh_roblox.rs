//! Roblox FileMesh container decoding for versions 1.00 through 5.00.
//!
//! This is the clean-room decoder for `docs/spec/mesh-format.md`. It emits the
//! same [`Mesh`] value as the glTF and OBJ paths, with source-space bounds and
//! unit-box positions, and it attaches the container's LOD face ranges. The
//! chunked versions 6.00 and 7.00 are recognised for framing only and rejected
//! as unsupported, because their payloads need a Draco decoder.

use std::fmt;

use rbx_math::{Vector2, Vector3};

use crate::error::{LoadError, LoadErrorKind, decode, too_large};
use crate::hash::MAX_ASSET_BYTES;
use crate::mesh::{MAX_MESH_TRIANGLES, MAX_MESH_VERTICES, Mesh, MeshLod, RawMesh};

/// The decoded vertex and index data cap from the mesh and asset specs.
const MAX_DECODED_BYTES: u64 = 128 * 1024 * 1024;

/// Bytes a normalized vertex retains (position, normal, UV).
const VERTEX_BYTES: u64 = 32;

/// Bytes a triangle index record retains.
const TRIANGLE_BYTES: u64 = 12;

/// Full v4/v5 vertex record: position, normal, UV, tangent and colour.
const FULL_VERTEX_SIZE: u64 = 40;

const HEADER_V2: u16 = 12;
const HEADER_V3: u16 = 16;
const HEADER_V4: u16 = 24;
const HEADER_V5: u16 = 32;

const VERSION_PREFIX: &[u8] = b"version ";

/// Whether `bytes` begins the FileMesh version line.
///
/// A body with this prefix is always routed to the FileMesh decoder, even when
/// the rest of the version line is malformed; it is never retried as OBJ.
pub(crate) fn starts_with_version_line(bytes: &[u8]) -> bool {
    bytes.starts_with(VERSION_PREFIX)
}

/// Decodes a Roblox FileMesh container.
pub(crate) fn decode_file_mesh(bytes: &[u8]) -> Result<Mesh, LoadError> {
    if bytes.len() as u64 > MAX_ASSET_BYTES {
        return Err(too_large("FileMesh asset is larger than 512 MiB"));
    }
    let (version, body) = parse_version_line(bytes)?;
    match version {
        "1.00" => decode_text(bytes, body, version, true),
        "1.01" => decode_text(bytes, body, version, false),
        "2.00" => decode_v2(bytes, body, version),
        "3.00" | "3.01" => decode_v3(bytes, body, version),
        "4.00" | "4.01" => decode_v4(bytes, body, version, false),
        "5.00" => decode_v4(bytes, body, version, true),
        "6.00" | "7.00" => reject_chunked(bytes, body, version),
        _ => Err(unsupported_at(version, 8, "version is not supported")),
    }
}

fn parse_version_line(bytes: &[u8]) -> Result<(&str, usize), LoadError> {
    if !starts_with_version_line(bytes) {
        return Err(decode("FileMesh does not begin with `version `"));
    }
    if bytes.len() < 12 {
        return Err(decode(
            "FileMesh version line at offset 0x00: the 12-byte prefix is truncated",
        ));
    }
    let version_bytes = &bytes[8..12];
    if !(version_bytes[0].is_ascii_digit()
        && version_bytes[1] == b'.'
        && version_bytes[2].is_ascii_digit()
        && version_bytes[3].is_ascii_digit())
    {
        return Err(decode(
            "FileMesh version line at offset 0x08: expected `<major>.<minor>` digits",
        ));
    }
    let version = std::str::from_utf8(version_bytes)
        .map_err(|_| decode("FileMesh version line at offset 0x08 is not ASCII"))?;
    if bytes.len() == 12 {
        return Err(decode_at(version, 12, "the version line has no terminator"));
    }
    let body = match bytes[12] {
        b'\n' => 13,
        b'\r' if bytes.get(13) == Some(&b'\n') => 14,
        b'\r' => 13,
        _ => {
            return Err(decode_at(
                version,
                12,
                "the version line terminator is not LF, CRLF or CR",
            ));
        }
    };
    match version {
        "1.00" | "1.01" | "2.00" | "3.00" | "3.01" | "4.00" | "4.01" | "5.00" | "6.00" | "7.00" => {
            Ok((version, body))
        }
        _ => Err(unsupported_at(version, 8, "version is not supported")),
    }
}

fn decode_at(version: &str, offset: usize, detail: impl fmt::Display) -> LoadError {
    LoadError::new(
        LoadErrorKind::Decode,
        format!("FileMesh version {version} at offset 0x{offset:04x}: {detail}"),
    )
}

fn unsupported_at(version: &str, offset: usize, detail: impl fmt::Display) -> LoadError {
    LoadError::new(
        LoadErrorKind::UnsupportedFormat,
        format!("FileMesh version {version} at offset 0x{offset:04x}: {detail}"),
    )
}

fn too_large_at(version: &str, offset: usize, detail: impl fmt::Display) -> LoadError {
    LoadError::new(
        LoadErrorKind::TooLarge,
        format!("FileMesh version {version} at offset 0x{offset:04x}: {detail}"),
    )
}

/// Checks the shared vertex, triangle and decoded-byte limits.
fn check_counts(
    version: &str,
    offset: usize,
    vertices: u64,
    triangles: u64,
) -> Result<(), LoadError> {
    if vertices == 0 || triangles == 0 {
        return Err(decode_at(
            version,
            offset,
            "the mesh has no vertices or no faces",
        ));
    }
    if vertices > MAX_MESH_VERTICES as u64 {
        return Err(too_large_at(
            version,
            offset,
            format!("{vertices} vertices exceed the 4,000,000 limit"),
        ));
    }
    if triangles > MAX_MESH_TRIANGLES as u64 {
        return Err(too_large_at(
            version,
            offset,
            format!("{triangles} triangles exceed the 4,000,000 limit"),
        ));
    }
    let decoded = vertices
        .checked_mul(VERTEX_BYTES)
        .and_then(|data| {
            triangles
                .checked_mul(TRIANGLE_BYTES)
                .and_then(|indices| data.checked_add(indices))
        })
        .ok_or_else(|| too_large_at(version, offset, "decoded mesh size overflows"))?;
    if decoded > MAX_DECODED_BYTES {
        return Err(too_large_at(
            version,
            offset,
            format!("decoded vertex and index data is {decoded} bytes, over 128 MiB"),
        ));
    }
    Ok(())
}

fn single_lod(triangles: u32) -> Vec<MeshLod> {
    vec![MeshLod {
        first_triangle: 0,
        triangle_count: triangles,
    }]
}

// ---------------------------------------------------------------------------
// Version 1.00 and 1.01 text form
// ---------------------------------------------------------------------------

struct Text<'a> {
    version: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Text<'a> {
    fn new(version: &'a str, bytes: &'a [u8], pos: usize) -> Self {
        Self {
            version,
            bytes,
            pos,
        }
    }

    fn error(&self, offset: usize, detail: impl fmt::Display) -> LoadError {
        decode_at(self.version, offset, detail)
    }

    fn skip_whitespace(&mut self) {
        while self
            .bytes
            .get(self.pos)
            .is_some_and(u8::is_ascii_whitespace)
        {
            self.pos += 1;
        }
    }

    fn parse_count(&mut self, what: &str) -> Result<u64, LoadError> {
        self.skip_whitespace();
        let start = self.pos;
        while self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
            self.pos += 1;
        }
        if self.pos == start {
            return Err(self.error(start, format!("expected a decimal {what}")));
        }
        let text = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| self.error(start, format!("{what} is not ASCII")))?;
        let value: u64 = text
            .parse()
            .map_err(|_| self_error_too_large(self.version, start, what, text))?;
        match self.bytes.get(self.pos) {
            None => {}
            Some(byte) if byte.is_ascii_whitespace() => {}
            Some(_) => {
                return Err(self.error(self.pos, format!("{what} is not a decimal integer")));
            }
        }
        Ok(value)
    }

    fn parse_vector(&mut self) -> Result<[f32; 3], LoadError> {
        self.skip_whitespace();
        if self.bytes.get(self.pos) != Some(&b'[') {
            return Err(self.error(self.pos, "expected `[` to begin a vector"));
        }
        self.pos += 1;
        let mut values = [0.0f32; 3];
        for (slot, value) in values.iter_mut().enumerate() {
            self.skip_whitespace();
            if slot > 0 {
                if self.bytes.get(self.pos) != Some(&b',') {
                    return Err(self.error(self.pos, "expected `,` between vector components"));
                }
                self.pos += 1;
                self.skip_whitespace();
            }
            let start = self.pos;
            while let Some(byte) = self.bytes.get(self.pos) {
                if *byte == b',' || *byte == b']' || byte.is_ascii_whitespace() {
                    break;
                }
                self.pos += 1;
            }
            if self.pos == start {
                return Err(self.error(start, "expected a vector component"));
            }
            let text = std::str::from_utf8(&self.bytes[start..self.pos])
                .map_err(|_| self.error(start, "vector component is not ASCII"))?;
            let parsed: f32 = text.parse().map_err(|_| {
                self.error(start, format!("vector component {text:?} is not a number"))
            })?;
            if !parsed.is_finite() {
                return Err(self.error(start, format!("vector component {text:?} is not finite")));
            }
            *value = parsed;
        }
        self.skip_whitespace();
        if self.bytes.get(self.pos) != Some(&b']') {
            return Err(self.error(self.pos, "expected `]` after three vector components"));
        }
        self.pos += 1;
        Ok(values)
    }
}

fn self_error_too_large(version: &str, offset: usize, what: &str, text: &str) -> LoadError {
    too_large_at(
        version,
        offset,
        format!("{what} {text} does not fit in 64 bits"),
    )
}

fn decode_text(
    bytes: &[u8],
    body: usize,
    version: &str,
    halve_positions: bool,
) -> Result<Mesh, LoadError> {
    let mut text = Text::new(version, bytes, body);
    text.skip_whitespace();
    let count_offset = text.pos;
    let num_faces = text.parse_count("face count")?;
    let num_vertices = num_faces
        .checked_mul(3)
        .ok_or_else(|| too_large_at(version, count_offset, "vertex count overflows"))?;
    check_counts(version, count_offset, num_vertices, num_faces)?;
    let mut raw = RawMesh::with_capacity(num_vertices as usize, num_faces as usize);
    let position_scale = if halve_positions { 0.5 } else { 1.0 };
    for face in 0..num_faces {
        for _ in 0..3 {
            let position = text.parse_vector()?;
            let normal = text.parse_vector()?;
            let uv = text.parse_vector()?;
            raw.push_vertex(
                Vector3::new(
                    position[0] * position_scale,
                    position[1] * position_scale,
                    position[2] * position_scale,
                ),
                Vector3::new(normal[0], normal[1], normal[2]),
                Vector2::new(uv[0], 1.0 - uv[1]),
            )?;
        }
        let base = (face * 3) as u32;
        raw.push_triangle(base, base + 1, base + 2)?;
    }
    text.skip_whitespace();
    if text.pos != bytes.len() {
        return Err(text.error(
            text.pos,
            "trailing bytes after the face data are not ASCII whitespace",
        ));
    }
    crate::mesh::finish_file_mesh(raw, single_lod(num_faces as u32))
}

// ---------------------------------------------------------------------------
// Versions 2.00 through 5.00 binary form
// ---------------------------------------------------------------------------

struct Reader<'a> {
    version: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(version: &'a str, bytes: &'a [u8], pos: usize) -> Self {
        Self {
            version,
            bytes,
            pos,
        }
    }

    fn offset(&self) -> usize {
        self.pos
    }

    fn remaining(&self) -> usize {
        self.bytes.len() - self.pos
    }

    fn at_end(&self) -> bool {
        self.pos == self.bytes.len()
    }

    fn take(&mut self, length: usize) -> Result<&'a [u8], LoadError> {
        let end = self
            .pos
            .checked_add(length)
            .filter(|end| *end <= self.bytes.len())
            .ok_or_else(|| {
                decode_at(
                    self.version,
                    self.pos,
                    format!("need {length} bytes but only {} remain", self.remaining()),
                )
            })?;
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, LoadError> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, LoadError> {
        let bytes = self.take(2)?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    fn u32(&mut self) -> Result<u32, LoadError> {
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn f32(&mut self) -> Result<f32, LoadError> {
        let bytes = self.take(4)?;
        Ok(f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn expect_region(&self, count: u64, record_size: u64, what: &str) -> Result<u64, LoadError> {
        let bytes = count.checked_mul(record_size).ok_or_else(|| {
            too_large_at(self.version, self.pos, format!("{what} size overflows"))
        })?;
        if bytes > self.remaining() as u64 {
            return Err(decode_at(
                self.version,
                self.pos,
                format!(
                    "{what} need {bytes} bytes but only {} remain",
                    self.remaining()
                ),
            ));
        }
        Ok(bytes)
    }
}

fn check_header_size(
    reader: &Reader<'_>,
    offset: usize,
    actual: u16,
    expected: u16,
) -> Result<(), LoadError> {
    if actual < expected {
        return Err(decode_at(
            reader.version,
            offset,
            format!("header_size {actual} is shorter than the {expected}-byte header"),
        ));
    }
    if actual > expected {
        return Err(unsupported_at(
            reader.version,
            offset,
            format!("header_size {actual} is a header extension"),
        ));
    }
    Ok(())
}

fn check_element_sizes(
    reader: &Reader<'_>,
    offset: usize,
    vertex_size: u64,
    face_size: u64,
) -> Result<(), LoadError> {
    if vertex_size != 36 && vertex_size != 40 {
        return Err(unsupported_at(
            reader.version,
            offset,
            format!("vertex_size {vertex_size} is not 36 or 40"),
        ));
    }
    if face_size != 12 {
        return Err(unsupported_at(
            reader.version,
            offset + 1,
            format!("face_size {face_size} is not 12"),
        ));
    }
    Ok(())
}

fn read_vertex(
    reader: &mut Reader<'_>,
    vertex_size: u64,
) -> Result<(Vector3, Vector3, Vector2), LoadError> {
    let offset = reader.offset();
    let position = Vector3::new(reader.f32()?, reader.f32()?, reader.f32()?);
    if !finite(position) {
        return Err(decode_at(
            reader.version,
            offset,
            "vertex position is not finite",
        ));
    }
    let normal = Vector3::new(reader.f32()?, reader.f32()?, reader.f32()?);
    let normal = if finite(normal) {
        normal
    } else {
        // A derivable normal is discarded and recomputed from geometry.
        Vector3::ZERO
    };
    let uv_offset = reader.offset();
    let uv = Vector2::new(reader.f32()?, reader.f32()?);
    if !uv.x.is_finite() || !uv.y.is_finite() {
        return Err(decode_at(
            reader.version,
            uv_offset,
            "vertex UV is not finite",
        ));
    }
    // The packed tangent and the optional colour are not part of the shared
    // `Mesh` value; their bytes are validated only by the record size.
    reader.take(4)?;
    if vertex_size == FULL_VERTEX_SIZE {
        reader.take(4)?;
    }
    Ok((position, normal, uv))
}

fn read_faces(
    reader: &mut Reader<'_>,
    num_verts: u64,
    num_faces: u64,
    raw: &mut RawMesh,
) -> Result<(), LoadError> {
    for face in 0..num_faces {
        let offset = reader.offset();
        let indices = [reader.u32()?, reader.u32()?, reader.u32()?];
        for &index in &indices {
            if u64::from(index) >= num_verts {
                return Err(decode_at(
                    reader.version,
                    offset,
                    format!("face {face} index {index} is outside {num_verts} vertices"),
                ));
            }
        }
        raw.push_triangle(indices[0], indices[1], indices[2])?;
    }
    Ok(())
}

fn read_lods(
    reader: &mut Reader<'_>,
    num_offsets: u64,
    num_faces: u64,
) -> Result<Vec<MeshLod>, LoadError> {
    let offset = reader.offset();
    reader.expect_region(num_offsets, 4, "LOD offsets")?;
    let mut offsets = Vec::with_capacity(num_offsets as usize);
    for _ in 0..num_offsets {
        offsets.push(reader.u32()?);
    }
    validate_lods(reader.version, offset, &offsets, num_faces)
}

fn validate_lods(
    version: &str,
    offset: usize,
    offsets: &[u32],
    num_faces: u64,
) -> Result<Vec<MeshLod>, LoadError> {
    if offsets.is_empty() {
        return Ok(single_lod(num_faces as u32));
    }
    if offsets[0] != 0 {
        return Err(decode_at(
            version,
            offset,
            format!("first LOD offset {} is not 0", offsets[0]),
        ));
    }
    if offsets.len() == 1 {
        return Ok(single_lod(num_faces as u32));
    }
    for (index, pair) in offsets.windows(2).enumerate() {
        if pair[0] >= pair[1] {
            return Err(decode_at(
                version,
                offset + index * 4,
                format!(
                    "LOD offsets {} and {} are not strictly increasing",
                    pair[0], pair[1]
                ),
            ));
        }
        if u64::from(pair[1]) > num_faces {
            return Err(decode_at(
                version,
                offset + (index + 1) * 4,
                format!("LOD offset {} exceeds {num_faces} faces", pair[1]),
            ));
        }
    }
    let last = offsets[offsets.len() - 1];
    if u64::from(last) != num_faces {
        return Err(decode_at(
            version,
            offset + (offsets.len() - 1) * 4,
            format!("last LOD offset {last} does not equal {num_faces} faces"),
        ));
    }
    let mut lods = Vec::with_capacity(offsets.len() - 1);
    for pair in offsets.windows(2) {
        lods.push(MeshLod {
            first_triangle: pair[0],
            triangle_count: pair[1] - pair[0],
        });
    }
    Ok(lods)
}

fn decode_v2(bytes: &[u8], body: usize, version: &str) -> Result<Mesh, LoadError> {
    let mut reader = Reader::new(version, bytes, body);
    let header_offset = reader.offset();
    let header_size = reader.u16()?;
    check_header_size(&reader, header_offset, header_size, HEADER_V2)?;
    let vertex_size = u64::from(reader.u8()?);
    let face_size = u64::from(reader.u8()?);
    check_element_sizes(&reader, header_offset + 2, vertex_size, face_size)?;
    let counts_offset = reader.offset();
    let num_verts = u64::from(reader.u32()?);
    let num_faces = u64::from(reader.u32()?);
    check_counts(version, counts_offset, num_verts, num_faces)?;
    let vertex_bytes = reader.expect_region(num_verts, vertex_size, "vertex records")?;
    let face_bytes = reader.expect_region(num_faces, 12, "face records")?;
    if vertex_bytes + face_bytes > reader.remaining() as u64 {
        return Err(decode_at(
            version,
            counts_offset,
            "the declared vertex and face arrays exceed the body",
        ));
    }
    let mut raw = RawMesh::with_capacity(num_verts as usize, num_faces as usize);
    for _ in 0..num_verts {
        let (position, normal, uv) = read_vertex(&mut reader, vertex_size)?;
        raw.push_vertex(position, normal, uv)?;
    }
    read_faces(&mut reader, num_verts, num_faces, &mut raw)?;
    if !reader.at_end() {
        return Err(decode_at(
            version,
            reader.offset(),
            "trailing bytes after the face records",
        ));
    }
    crate::mesh::finish_file_mesh(raw, single_lod(num_faces as u32))
}

fn decode_v3(bytes: &[u8], body: usize, version: &str) -> Result<Mesh, LoadError> {
    let mut reader = Reader::new(version, bytes, body);
    let header_offset = reader.offset();
    let header_size = reader.u16()?;
    check_header_size(&reader, header_offset, header_size, HEADER_V3)?;
    let vertex_size = u64::from(reader.u8()?);
    let face_size = u64::from(reader.u8()?);
    let lod_offset_size = reader.u16()?;
    if lod_offset_size != 4 {
        return Err(unsupported_at(
            version,
            header_offset + 4,
            format!("lod_offset_size {lod_offset_size} is not 4"),
        ));
    }
    check_element_sizes(&reader, header_offset + 2, vertex_size, face_size)?;
    let num_lod_offsets = u64::from(reader.u16()?);
    let counts_offset = reader.offset();
    let num_verts = u64::from(reader.u32()?);
    let num_faces = u64::from(reader.u32()?);
    check_counts(version, counts_offset, num_verts, num_faces)?;
    let vertex_bytes = reader.expect_region(num_verts, vertex_size, "vertex records")?;
    let face_bytes = reader.expect_region(num_faces, 12, "face records")?;
    let lod_bytes = reader.expect_region(num_lod_offsets, 4, "LOD offsets")?;
    if vertex_bytes + face_bytes + lod_bytes > reader.remaining() as u64 {
        return Err(decode_at(
            version,
            counts_offset,
            "the declared arrays exceed the body",
        ));
    }
    let mut raw = RawMesh::with_capacity(num_verts as usize, num_faces as usize);
    for _ in 0..num_verts {
        let (position, normal, uv) = read_vertex(&mut reader, vertex_size)?;
        raw.push_vertex(position, normal, uv)?;
    }
    read_faces(&mut reader, num_verts, num_faces, &mut raw)?;
    let lods = read_lods(&mut reader, num_lod_offsets, num_faces)?;
    if !reader.at_end() {
        return Err(decode_at(
            version,
            reader.offset(),
            "trailing bytes after the LOD offsets",
        ));
    }
    crate::mesh::finish_file_mesh(raw, lods)
}

#[derive(Debug, Clone, Copy)]
struct Subset {
    verts_begin: u32,
    verts_length: u32,
    num_bone_indices: u32,
}

fn decode_v4(bytes: &[u8], body: usize, version: &str, version5: bool) -> Result<Mesh, LoadError> {
    let mut reader = Reader::new(version, bytes, body);
    let header_offset = reader.offset();
    let header_size = reader.u16()?;
    let expected = if version5 { HEADER_V5 } else { HEADER_V4 };
    check_header_size(&reader, header_offset, header_size, expected)?;
    reader.u16()?; // lod_type: generation metadata
    let counts_offset = reader.offset();
    let num_verts = u64::from(reader.u32()?);
    let num_faces = u64::from(reader.u32()?);
    let num_lod_offsets = u64::from(reader.u16()?);
    let num_bones = u64::from(reader.u16()?);
    let bone_names_size = u64::from(reader.u32()?);
    let num_subsets = u64::from(reader.u16()?);
    reader.u8()?; // num_high_quality_lods: ignored
    reader.u8()?; // unused
    let (facs_format, facs_size) = if version5 {
        let format_offset = reader.offset();
        let format = reader.u32()?;
        let size = u64::from(reader.u32()?);
        if format > 1 {
            return Err(unsupported_at(
                version,
                format_offset,
                format!("facs_data_format {format} is not 0 or 1"),
            ));
        }
        (format, size)
    } else {
        (0, 0)
    };
    check_counts(version, counts_offset, num_verts, num_faces)?;
    let vertex_bytes = reader.expect_region(num_verts, FULL_VERTEX_SIZE, "vertex records")?;
    let skinning_bytes = if num_bones > 0 {
        reader.expect_region(num_verts, 8, "skinning records")?
    } else {
        0
    };
    let face_bytes = reader.expect_region(num_faces, 12, "face records")?;
    let lod_bytes = reader.expect_region(num_lod_offsets, 4, "LOD offsets")?;
    let bone_bytes = reader.expect_region(num_bones, 60, "bone records")?;
    let name_bytes = reader.expect_region(bone_names_size, 1, "bone name table")?;
    let subset_bytes = reader.expect_region(num_subsets, 72, "subset records")?;
    let declared = vertex_bytes
        .checked_add(skinning_bytes)
        .and_then(|total| total.checked_add(face_bytes))
        .and_then(|total| total.checked_add(lod_bytes))
        .and_then(|total| total.checked_add(bone_bytes))
        .and_then(|total| total.checked_add(name_bytes))
        .and_then(|total| total.checked_add(subset_bytes))
        .ok_or_else(|| too_large_at(version, counts_offset, "body size overflows"))?;
    if declared > reader.remaining() as u64 {
        return Err(decode_at(
            version,
            counts_offset,
            format!(
                "the declared body needs {declared} bytes but only {} remain",
                reader.remaining()
            ),
        ));
    }
    let mut raw = RawMesh::with_capacity(num_verts as usize, num_faces as usize);
    for _ in 0..num_verts {
        let (position, normal, uv) = read_vertex(&mut reader, FULL_VERTEX_SIZE)?;
        raw.push_vertex(position, normal, uv)?;
    }
    let skinning = if num_bones > 0 {
        let start = reader.offset();
        reader.take((num_verts * 8) as usize)?;
        Some(start)
    } else {
        None
    };
    read_faces(&mut reader, num_verts, num_faces, &mut raw)?;
    let lods = read_lods(&mut reader, num_lod_offsets, num_faces)?;
    let bones_offset = reader.offset();
    let mut parents = Vec::with_capacity(num_bones as usize);
    let mut lod_parents = Vec::with_capacity(num_bones as usize);
    let mut name_indices = Vec::with_capacity(num_bones as usize);
    for bone in 0..num_bones {
        let record_offset = reader.offset();
        let name_index = u64::from(reader.u32()?);
        let parent = reader.u16()?;
        let lod_parent = reader.u16()?;
        reader.f32()?; // culling radius
        for component in 0..9 {
            let value = reader.f32()?;
            if !value.is_finite() {
                return Err(decode_at(
                    version,
                    record_offset + 12 + component * 4,
                    "bone rotation matrix is not finite",
                ));
            }
        }
        for component in 0..3 {
            let value = reader.f32()?;
            if !value.is_finite() {
                return Err(decode_at(
                    version,
                    record_offset + 48 + component * 4,
                    "bone translation is not finite",
                ));
            }
        }
        if name_index >= bone_names_size {
            return Err(decode_at(
                version,
                record_offset,
                format!(
                    "bone {bone} name offset {name_index} is outside the {bone_names_size}-byte name table"
                ),
            ));
        }
        if parent != u16::MAX && u64::from(parent) >= num_bones {
            return Err(decode_at(
                version,
                record_offset + 4,
                format!("bone {bone} parent {parent} is outside {num_bones} bones"),
            ));
        }
        if lod_parent != u16::MAX && u64::from(lod_parent) >= num_bones {
            return Err(decode_at(
                version,
                record_offset + 6,
                format!("bone {bone} LOD parent {lod_parent} is outside {num_bones} bones"),
            ));
        }
        parents.push(parent);
        lod_parents.push(lod_parent);
        name_indices.push(name_index);
    }
    check_bone_cycles(version, bones_offset, &parents, "parent")?;
    check_bone_cycles(version, bones_offset, &lod_parents, "LOD parent")?;
    let names_offset = reader.offset();
    let names = reader.take(bone_names_size as usize)?;
    validate_bone_names(version, names_offset, names, &name_indices)?;
    let mut subsets = Vec::with_capacity(num_subsets as usize);
    for subset in 0..num_subsets {
        let record_offset = reader.offset();
        let faces_begin = reader.u32()?;
        let faces_length = reader.u32()?;
        let verts_begin = reader.u32()?;
        let verts_length = reader.u32()?;
        let num_bone_indices = reader.u32()?;
        if !(1..=26).contains(&num_bone_indices) {
            return Err(decode_at(
                version,
                record_offset + 16,
                format!("subset {subset} has {num_bone_indices} bone indices, expected 1..=26"),
            ));
        }
        let mut bone_indices = [0u16; 26];
        for (slot, entry) in bone_indices.iter_mut().enumerate() {
            let value = reader.u16()?;
            *entry = value;
            if (slot as u32) < num_bone_indices {
                if u64::from(value) >= num_bones {
                    return Err(decode_at(
                        version,
                        record_offset + 20 + slot * 2,
                        format!("subset {subset} bone index {value} is outside {num_bones} bones"),
                    ));
                }
            } else if value != u16::MAX {
                return Err(decode_at(
                    version,
                    record_offset + 20 + slot * 2,
                    format!("subset {subset} unused bone slot {slot} is not 0xFFFF"),
                ));
            }
        }
        if u64::from(faces_begin) + u64::from(faces_length) > num_faces {
            return Err(decode_at(
                version,
                record_offset,
                format!("subset {subset} face range is outside {num_faces} faces"),
            ));
        }
        if u64::from(verts_begin) + u64::from(verts_length) > num_verts {
            return Err(decode_at(
                version,
                record_offset + 8,
                format!("subset {subset} vertex range is outside {num_verts} vertices"),
            ));
        }
        subsets.push(Subset {
            verts_begin,
            verts_length,
            num_bone_indices,
        });
    }
    validate_skinning(version, bytes, skinning, num_verts, &subsets)?;
    if version5 {
        let facs_offset = reader.offset();
        if facs_format == 0 {
            if facs_size != 0 {
                return Err(decode_at(
                    version,
                    facs_offset,
                    format!("facs_data_size {facs_size} is not 0 when the format is 0"),
                ));
            }
            if !reader.at_end() {
                return Err(decode_at(
                    version,
                    reader.offset(),
                    "trailing bytes after the subsets",
                ));
            }
        } else {
            if facs_size != reader.remaining() as u64 {
                return Err(decode_at(
                    version,
                    facs_offset,
                    format!(
                        "facs_data_size {facs_size} does not match the {} remaining bytes",
                        reader.remaining()
                    ),
                ));
            }
            let blob = reader.take(facs_size as usize)?;
            validate_facs(version, facs_offset, blob)?;
        }
    } else if !reader.at_end() {
        return Err(decode_at(
            version,
            reader.offset(),
            "trailing bytes after the subsets",
        ));
    }
    crate::mesh::finish_file_mesh(raw, lods)
}

fn check_bone_cycles(
    version: &str,
    offset: usize,
    parents: &[u16],
    what: &str,
) -> Result<(), LoadError> {
    let mut state = vec![0u8; parents.len()];
    let mut start = 0;
    while start < parents.len() {
        if state[start] == 0 {
            let mut path = Vec::new();
            let mut node = start;
            while node != usize::from(u16::MAX) {
                match state[node] {
                    2 => break,
                    1 => {
                        return Err(decode_at(
                            version,
                            offset,
                            format!("bone {what} links contain a cycle"),
                        ));
                    }
                    _ => {}
                }
                state[node] = 1;
                path.push(node);
                node = usize::from(parents[node]);
            }
            for index in path {
                state[index] = 2;
            }
        }
        start += 1;
    }
    Ok(())
}

fn validate_bone_names(
    version: &str,
    names_offset: usize,
    names: &[u8],
    name_indices: &[u64],
) -> Result<(), LoadError> {
    let mut ranges = Vec::with_capacity(name_indices.len());
    for &index in name_indices {
        let start = usize::try_from(index).map_err(|_| {
            too_large_at(
                version,
                names_offset,
                "bone name offset does not fit in usize",
            )
        })?;
        if start >= names.len() {
            return Err(decode_at(
                version,
                names_offset + start.min(names.len()),
                "bone name offset is outside the name table",
            ));
        }
        let Some(relative) = names[start..].iter().position(|byte| *byte == 0) else {
            return Err(decode_at(
                version,
                names_offset + start,
                "bone name is not NUL-terminated inside the name table",
            ));
        };
        std::str::from_utf8(&names[start..start + relative]).map_err(|_| {
            decode_at(
                version,
                names_offset + start,
                "bone name is not valid UTF-8",
            )
        })?;
        ranges.push((start, start + relative));
    }
    ranges.sort_unstable();
    for pair in ranges.windows(2) {
        let (start, end) = pair[0];
        let next_start = pair[1].0;
        if next_start > start && next_start < end {
            return Err(decode_at(
                version,
                names_offset + next_start,
                "bone name offset does not land on a string start",
            ));
        }
    }
    Ok(())
}

fn validate_skinning(
    version: &str,
    bytes: &[u8],
    skinning: Option<usize>,
    num_verts: u64,
    subsets: &[Subset],
) -> Result<(), LoadError> {
    let Some(start) = skinning else {
        return Ok(());
    };
    let count = num_verts as usize;
    let mut covered = vec![false; count];
    for subset in subsets {
        let begin = subset.verts_begin as usize;
        let end = begin + subset.verts_length as usize;
        if begin >= count || end > count {
            return Err(decode_at(
                version,
                start,
                "subset vertex range is outside the skinning array",
            ));
        }
        for (offset, is_covered) in covered[begin..end].iter_mut().enumerate() {
            let vertex = begin + offset;
            *is_covered = true;
            let record_offset = start + vertex * 8;
            let record = bytes.get(record_offset..record_offset + 8).ok_or_else(|| {
                decode_at(
                    version,
                    record_offset,
                    "skinning record is outside the body",
                )
            })?;
            for (slot, (&index, &weight)) in record[..4].iter().zip(&record[4..]).enumerate() {
                if weight == 0 {
                    continue;
                }
                if usize::from(index) >= 26 {
                    return Err(decode_at(
                        version,
                        record_offset + slot,
                        format!("vertex {vertex} skin index {index} is not below 26"),
                    ));
                }
                if u32::from(index) >= subset.num_bone_indices {
                    return Err(decode_at(
                        version,
                        record_offset + slot,
                        format!(
                            "vertex {vertex} skin index {index} is outside the subset's {} bones",
                            subset.num_bone_indices
                        ),
                    ));
                }
            }
        }
    }
    for (vertex, is_covered) in covered.iter().enumerate() {
        if *is_covered {
            continue;
        }
        let record_offset = start + vertex * 8;
        let Some(record) = bytes.get(record_offset..record_offset + 8) else {
            return Err(decode_at(
                version,
                record_offset,
                "skinning record is outside the body",
            ));
        };
        if record[4..].iter().any(|weight| *weight != 0) {
            return Err(decode_at(
                version,
                record_offset,
                format!("vertex {vertex} has skin weights but is not in any subset"),
            ));
        }
    }
    Ok(())
}

fn validate_facs(version: &str, offset: usize, blob: &[u8]) -> Result<(), LoadError> {
    if blob.len() < 24 {
        return Err(decode_at(
            version,
            offset,
            "FACS block is shorter than its 24-byte header",
        ));
    }
    let read_u32 =
        |at: usize| u32::from_le_bytes([blob[at], blob[at + 1], blob[at + 2], blob[at + 3]]);
    let read_u64 = |at: usize| {
        u64::from_le_bytes([
            blob[at],
            blob[at + 1],
            blob[at + 2],
            blob[at + 3],
            blob[at + 4],
            blob[at + 5],
            blob[at + 6],
            blob[at + 7],
        ])
    };
    let sizes = [
        u64::from(read_u32(0)),
        u64::from(read_u32(4)),
        read_u64(8),
        u64::from(read_u32(16)),
        u64::from(read_u32(20)),
    ];
    let mut total = 24u64;
    for size in sizes {
        total = total
            .checked_add(size)
            .ok_or_else(|| too_large_at(version, offset, "FACS block size overflows"))?;
    }
    if total != blob.len() as u64 {
        return Err(decode_at(
            version,
            offset,
            format!(
                "FACS inner sizes sum to {total} bytes but the block is {} bytes",
                blob.len()
            ),
        ));
    }
    Ok(())
}

fn reject_chunked(bytes: &[u8], body: usize, version: &str) -> Result<Mesh, LoadError> {
    let mut reader = Reader::new(version, bytes, body);
    let mut coremesh = 0u32;
    let mut lod_seen = false;
    let mut skinning_seen = false;
    let mut facs_seen = false;
    let mut hsravis_seen = false;
    while !reader.at_end() {
        let header_offset = reader.offset();
        if reader.remaining() < 16 {
            return Err(decode_at(
                version,
                header_offset,
                "chunk header is truncated",
            ));
        }
        let chunk_type = trim_chunk_type(reader.take(8)?);
        let chunk_version = reader.u32()?;
        let size = u64::from(reader.u32()?);
        let data_offset = reader.offset();
        let end = (data_offset as u64)
            .checked_add(size)
            .ok_or_else(|| too_large_at(version, data_offset, "chunk size overflows"))?;
        if end > bytes.len() as u64 {
            return Err(decode_at(
                version,
                data_offset,
                format!(
                    "chunk extends past EOF: {size} bytes declared, {} remain",
                    reader.remaining()
                ),
            ));
        }
        if chunk_type == b"COREMESH" {
            coremesh += 1;
            if coremesh > 1 {
                return Err(decode_at(
                    version,
                    header_offset,
                    "file has more than one COREMESH chunk",
                ));
            }
            let expected = if version == "6.00" { 1 } else { 2 };
            expect_chunk_version(version, header_offset + 8, chunk_version, expected)?;
        } else if chunk_type == b"LODS" {
            reject_duplicate(version, header_offset, &mut lod_seen, "LODS")?;
            expect_chunk_version(version, header_offset + 8, chunk_version, 1)?;
        } else if chunk_type == b"SKINNING" {
            reject_duplicate(version, header_offset, &mut skinning_seen, "SKINNING")?;
            expect_chunk_version(version, header_offset + 8, chunk_version, 1)?;
        } else if chunk_type == b"FACS" {
            reject_duplicate(version, header_offset, &mut facs_seen, "FACS")?;
            expect_chunk_version(version, header_offset + 8, chunk_version, 1)?;
        } else if chunk_type == b"HSRAVIS" {
            reject_duplicate(version, header_offset, &mut hsravis_seen, "HSRAVIS")?;
        }
        // HSRAVIS is disabled and ignored; unknown types are skipped by size.
        let length = usize::try_from(size)
            .map_err(|_| too_large_at(version, data_offset, "chunk size does not fit in usize"))?;
        reader.take(length)?;
    }
    if coremesh == 0 {
        return Err(decode_at(
            version,
            body,
            "chunked FileMesh has no COREMESH chunk",
        ));
    }
    Err(unsupported_at(
        version,
        body,
        "chunked FileMesh versions are not decoded",
    ))
}

fn trim_chunk_type(bytes: &[u8]) -> &[u8] {
    let mut end = bytes.len();
    while end > 0 && (bytes[end - 1] == 0 || bytes[end - 1] == b' ') {
        end -= 1;
    }
    &bytes[..end]
}

fn expect_chunk_version(
    version: &str,
    offset: usize,
    actual: u32,
    expected: u32,
) -> Result<(), LoadError> {
    if actual != expected {
        return Err(unsupported_at(
            version,
            offset,
            format!("chunk version {actual} is not {expected}"),
        ));
    }
    Ok(())
}

fn reject_duplicate(
    version: &str,
    offset: usize,
    seen: &mut bool,
    name: &str,
) -> Result<(), LoadError> {
    if *seen {
        return Err(decode_at(
            version,
            offset,
            format!("file has more than one {name} chunk"),
        ));
    }
    *seen = true;
    Ok(())
}

fn finite(value: Vector3) -> bool {
    value.x.is_finite() && value.y.is_finite() && value.z.is_finite()
}
