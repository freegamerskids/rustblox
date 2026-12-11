//! FileMesh container spec vectors from `docs/spec/mesh-format.md` section 9.
//!
//! Every file is synthetic and built from the documented byte layout; no
//! Roblox asset bytes are used.

use rbx_assets::{LoadErrorKind, Mesh, decode_mesh_bytes};
use rbx_math::{Vector2, Vector3};

fn approx(actual: Vector3, expected: Vector3) -> bool {
    (actual.x - expected.x).abs() < 1e-5
        && (actual.y - expected.y).abs() < 1e-5
        && (actual.z - expected.z).abs() < 1e-5
}

fn approx_uv(actual: Vector2, expected: Vector2) -> bool {
    (actual.x - expected.x).abs() < 1e-5 && (actual.y - expected.y).abs() < 1e-5
}

fn hex(text: &str) -> Vec<u8> {
    text.split_whitespace()
        .map(|byte| u8::from_str_radix(byte, 16).expect("hex byte"))
        .collect()
}

fn push_u16(bytes: &mut Vec<u8>, value: u16) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(bytes: &mut Vec<u8>, value: u32) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

fn push_f32(bytes: &mut Vec<u8>, value: f32) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

fn vertex36(position: Vector3, normal: Vector3, uv: Vector2, tangent: [u8; 4]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(36);
    for value in [position.x, position.y, position.z] {
        push_f32(&mut bytes, value);
    }
    for value in [normal.x, normal.y, normal.z] {
        push_f32(&mut bytes, value);
    }
    push_f32(&mut bytes, uv.x);
    push_f32(&mut bytes, uv.y);
    bytes.extend_from_slice(&tangent);
    bytes
}

fn vertex40(
    position: Vector3,
    normal: Vector3,
    uv: Vector2,
    tangent: [u8; 4],
    colour: [u8; 4],
) -> Vec<u8> {
    let mut bytes = vertex36(position, normal, uv, tangent);
    bytes.extend_from_slice(&colour);
    bytes
}

fn push_face(bytes: &mut Vec<u8>, face: [u32; 3]) {
    for index in face {
        push_u32(bytes, index);
    }
}

const CANONICAL_TANGENT: [u8; 4] = [0x7F, 0x7F, 0x00, 0xFE];

/// The complete 78-byte version 1.00 file from spec section 9.1.
fn version_1_00_file() -> Vec<u8> {
    let bytes = hex("76 65 72 73 69 6f 6e 20 31 2e 30 30 0a 31 0a 5b
         30 2c 30 2c 30 5d 5b 30 2c 30 2c 31 5d 5b 30 2c
         30 2c 30 5d 5b 31 2c 30 2c 30 5d 5b 30 2c 30 2c
         31 5d 5b 31 2c 30 2c 30 5d 5b 30 2c 31 2c 30 5d
         5b 30 2c 30 2c 31 5d 5b 30 2c 31 2c 30 5d");
    assert_eq!(bytes.len(), 78);
    bytes
}

/// The same text body with `version 1.01` and no position halving.
fn version_1_01_file() -> Vec<u8> {
    let mut bytes = version_1_00_file();
    bytes[11] = b'1';
    bytes
}

fn with_crlf(mut bytes: Vec<u8>) -> Vec<u8> {
    assert_eq!(bytes[12], b'\n');
    bytes.insert(12, b'\r');
    bytes
}

/// The complete 157-byte version 3.00 file from spec section 9.3.
fn version_3_00_file() -> Vec<u8> {
    let bytes = hex("76 65 72 73 69 6f 6e 20 33 2e 30 30 0a 10 00 24
         0c 04 00 02 00 03 00 00 00 01 00 00 00 00 00 00
         00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
         00 00 00 80 3f 00 00 00 00 00 00 00 00 7f 7f 00
         fe 00 00 80 3f 00 00 00 00 00 00 00 00 00 00 00
         00 00 00 00 00 00 00 80 3f 00 00 80 3f 00 00 00
         00 7f 7f 00 fe 00 00 00 00 00 00 80 3f 00 00 00
         00 00 00 00 00 00 00 00 00 00 00 80 3f 00 00 00
         00 00 00 80 3f 7f 7f 00 fe 00 00 00 00 01 00 00
         00 02 00 00 00 00 00 00 00 01 00 00 00");
    assert_eq!(bytes.len(), 157);
    bytes
}

fn version_2_file(vertices: usize, faces: usize) -> Vec<u8> {
    let mut bytes = b"version 2.00\n".to_vec();
    push_u16(&mut bytes, 12);
    bytes.push(36);
    bytes.push(12);
    push_u32(&mut bytes, vertices as u32);
    push_u32(&mut bytes, faces as u32);
    bytes
}

fn version_3_header(vertices: usize, faces: usize, lod_offsets: usize) -> Vec<u8> {
    let mut bytes = b"version 3.00\n".to_vec();
    push_u16(&mut bytes, 16);
    bytes.push(36);
    bytes.push(12);
    push_u16(&mut bytes, 4);
    push_u16(&mut bytes, lod_offsets as u16);
    push_u32(&mut bytes, vertices as u32);
    push_u32(&mut bytes, faces as u32);
    bytes
}

fn version_4_header(
    version: &str,
    vertices: usize,
    faces: usize,
    lod_offsets: usize,
    bones: usize,
    name_bytes: usize,
    subsets: usize,
) -> Vec<u8> {
    let mut bytes = format!("version {version}\n").into_bytes();
    push_u16(&mut bytes, 24);
    push_u16(&mut bytes, 0); // lod_type
    push_u32(&mut bytes, vertices as u32);
    push_u32(&mut bytes, faces as u32);
    push_u16(&mut bytes, lod_offsets as u16);
    push_u16(&mut bytes, bones as u16);
    push_u32(&mut bytes, name_bytes as u32);
    push_u16(&mut bytes, subsets as u16);
    bytes.push(0); // num_high_quality_lods
    bytes.push(0); // unused
    bytes
}

fn version_5_header(
    vertices: usize,
    faces: usize,
    lod_offsets: usize,
    facs_format: u32,
    facs_size: u32,
) -> Vec<u8> {
    let mut bytes = version_4_header("5.00", vertices, faces, lod_offsets, 0, 0, 0);
    bytes[13..15].copy_from_slice(&32u16.to_le_bytes());
    push_u32(&mut bytes, facs_format);
    push_u32(&mut bytes, facs_size);
    bytes
}

fn triangle_vertices() -> [(Vector3, Vector3, Vector2); 3] {
    [
        (
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(0.0, 0.0, 1.0),
            Vector2::new(0.0, 0.0),
        ),
        (
            Vector3::new(1.0, 0.0, 0.0),
            Vector3::new(0.0, 0.0, 1.0),
            Vector2::new(1.0, 0.0),
        ),
        (
            Vector3::new(0.0, 1.0, 0.0),
            Vector3::new(0.0, 0.0, 1.0),
            Vector2::new(0.0, 1.0),
        ),
    ]
}

fn append_vertices36(bytes: &mut Vec<u8>, count: usize) {
    for vertex in triangle_vertices().into_iter().take(count) {
        bytes.extend_from_slice(&vertex36(vertex.0, vertex.1, vertex.2, CANONICAL_TANGENT));
    }
}

fn append_vertices40(bytes: &mut Vec<u8>, count: usize) {
    for vertex in triangle_vertices().into_iter().take(count) {
        bytes.extend_from_slice(&vertex40(
            vertex.0,
            vertex.1,
            vertex.2,
            CANONICAL_TANGENT,
            [255, 255, 255, 255],
        ));
    }
}

fn source_position(mesh: &Mesh, index: usize) -> Vector3 {
    let unit = mesh.unit_position(index).expect("vertex");
    let center = mesh.center();
    let extent = mesh.extent();
    Vector3::new(
        center.x + unit.x * extent.x,
        center.y + unit.y * extent.y,
        center.z + unit.z * extent.z,
    )
}

#[test]
fn version_1_00_spec_vector() {
    let mesh = decode_mesh_bytes(&version_1_00_file()).expect("version 1.00");
    assert_eq!(mesh.vertex_count(), 3);
    assert_eq!(mesh.triangle_count(), 1);
    assert_eq!(mesh.indices(), &[0, 1, 2]);
    assert_eq!(
        mesh.lods(),
        &[rbx_assets::MeshLod {
            first_triangle: 0,
            triangle_count: 1,
        }]
    );
    let bounds = mesh.bounds();
    assert!(approx(bounds.min, Vector3::new(0.0, 0.0, 0.0)));
    assert!(approx(bounds.max, Vector3::new(0.5, 0.5, 0.0)));
    assert!(approx(mesh.center(), Vector3::new(0.25, 0.25, 0.0)));
    assert!(approx(mesh.extent(), Vector3::new(0.5, 0.5, 0.0)));
    let expected_positions = [
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(0.5, 0.0, 0.0),
        Vector3::new(0.0, 0.5, 0.0),
    ];
    for (index, expected) in expected_positions.iter().enumerate() {
        assert!(approx(source_position(&mesh, index), *expected));
    }
    let expected_unit = [
        Vector3::new(-0.5, -0.5, 0.0),
        Vector3::new(0.5, -0.5, 0.0),
        Vector3::new(-0.5, 0.5, 0.0),
    ];
    for (index, expected) in expected_unit.iter().enumerate() {
        assert!(approx(mesh.unit_position(index).unwrap(), *expected));
        assert!(approx(
            mesh.part_local_position(index, Vector3::new(1.0, 1.0, 1.0))
                .unwrap(),
            *expected
        ));
    }
    for (index, expected) in [
        Vector2::new(0.0, 1.0),
        Vector2::new(1.0, 1.0),
        Vector2::new(0.0, 0.0),
    ]
    .iter()
    .enumerate()
    {
        assert!(approx_uv(mesh.uvs()[index], *expected));
    }
    for index in 0..3 {
        assert!(approx(
            mesh.normal(index).unwrap(),
            Vector3::new(0.0, 0.0, 1.0)
        ));
    }
    assert!(approx(
        mesh.special_local_position(0, Vector3::new(2.0, 1.0, 1.0))
            .unwrap(),
        Vector3::new(-0.5, -0.25, 0.0)
    ));
    assert!(approx(
        mesh.special_local_position(1, Vector3::new(2.0, 1.0, 1.0))
            .unwrap(),
        Vector3::new(0.5, -0.25, 0.0)
    ));
}

#[test]
fn version_1_00_accepts_crlf_and_version_1_01_does_not_halve() {
    let lf = decode_mesh_bytes(&version_1_00_file()).unwrap();
    let crlf = decode_mesh_bytes(&with_crlf(version_1_00_file())).unwrap();
    assert_eq!(lf.bounds(), crlf.bounds());
    assert_eq!(lf.positions(), crlf.positions());

    let mesh = decode_mesh_bytes(&version_1_01_file()).expect("version 1.01");
    assert!(approx(mesh.bounds().max, Vector3::new(1.0, 1.0, 0.0)));
    assert!(approx(mesh.extent(), Vector3::new(1.0, 1.0, 0.0)));
    assert!(approx(mesh.center(), Vector3::new(0.5, 0.5, 0.0)));
    assert!(approx(
        mesh.unit_position(0).unwrap(),
        Vector3::new(-0.5, -0.5, 0.0)
    ));
    // The UV flip is shared with 1.00.
    assert!(approx_uv(mesh.uvs()[0], Vector2::new(0.0, 1.0)));

    let crlf_header = with_crlf(version_1_01_file());
    assert_eq!(&crlf_header[..14], b"version 1.01\r\n");
    let decoded = decode_mesh_bytes(&crlf_header).expect("1.01 CRLF");
    assert!(approx(decoded.extent(), Vector3::new(1.0, 1.0, 0.0)));
}

#[test]
fn version_1_01_header_prefix_is_recognised() {
    for header in [b"version 1.01\n".as_slice(), b"version 1.01\r\n".as_slice()] {
        let error = decode_mesh_bytes(header).expect_err("header only");
        assert_eq!(error.kind(), LoadErrorKind::Decode);
        assert!(error.detail().contains("version 1.01"));
        assert!(error.detail().contains("offset"));
    }
}

#[test]
fn version_2_00_header_prefix_and_body() {
    let mut bytes = version_2_file(3, 1);
    assert_eq!(
        &bytes[..],
        &hex("76 65 72 73 69 6f 6e 20 32 2e 30 30 0a 0c 00 24 0c 03 00 00 00 01 00 00 00")[..]
    );
    append_vertices36(&mut bytes, 3);
    push_face(&mut bytes, [0, 1, 2]);
    let mesh = decode_mesh_bytes(&bytes).expect("version 2.00");
    assert!(approx(mesh.bounds().min, Vector3::new(0.0, 0.0, 0.0)));
    assert!(approx(mesh.bounds().max, Vector3::new(1.0, 1.0, 0.0)));
    assert!(approx(mesh.extent(), Vector3::new(1.0, 1.0, 0.0)));
    assert!(approx_uv(mesh.uvs()[1], Vector2::new(1.0, 0.0)));
    assert_eq!(mesh.lods().len(), 1);
    assert_eq!(mesh.triangle_count(), 1);
}

#[test]
fn version_3_00_spec_vector() {
    let mesh = decode_mesh_bytes(&version_3_00_file()).expect("version 3.00");
    assert_eq!(mesh.vertex_count(), 3);
    assert_eq!(mesh.triangle_count(), 1);
    assert_eq!(mesh.indices(), &[0, 1, 2]);
    let bounds = mesh.bounds();
    assert!(approx(bounds.min, Vector3::new(0.0, 0.0, 0.0)));
    assert!(approx(bounds.max, Vector3::new(1.0, 1.0, 0.0)));
    assert!(approx(mesh.center(), Vector3::new(0.5, 0.5, 0.0)));
    assert!(approx(mesh.extent(), Vector3::new(1.0, 1.0, 0.0)));
    for (index, expected) in [
        Vector2::new(0.0, 0.0),
        Vector2::new(1.0, 0.0),
        Vector2::new(0.0, 1.0),
    ]
    .iter()
    .enumerate()
    {
        assert!(approx_uv(mesh.uvs()[index], *expected));
    }
    for index in 0..3 {
        assert!(approx(
            mesh.normal(index).unwrap(),
            Vector3::new(0.0, 0.0, 1.0)
        ));
    }
    for (index, expected) in [
        Vector3::new(-1.0, -1.0, 0.0),
        Vector3::new(1.0, -1.0, 0.0),
        Vector3::new(-1.0, 1.0, 0.0),
    ]
    .iter()
    .enumerate()
    {
        assert!(approx(
            mesh.part_local_position(index, Vector3::new(2.0, 2.0, 1.0))
                .unwrap(),
            *expected
        ));
    }
    for (index, expected) in [
        Vector3::new(-0.5, -1.0, 0.0),
        Vector3::new(0.5, -1.0, 0.0),
        Vector3::new(-0.5, 1.0, 0.0),
    ]
    .iter()
    .enumerate()
    {
        assert!(approx(
            mesh.special_local_position(index, Vector3::new(1.0, 2.0, 1.0))
                .unwrap(),
            *expected
        ));
    }
    assert_eq!(mesh.lods().len(), 1);
    assert_eq!(mesh.lods()[0].first_triangle, 0);
    assert_eq!(mesh.lods()[0].triangle_count, 1);
}

#[test]
fn version_3_00_lod_boundaries_select_face_ranges() {
    let vertices = triangle_vertices();
    let mut bytes = version_3_header(4, 2, 3);
    for (position, normal, uv) in vertices.into_iter().chain([(
        Vector3::new(0.0, 0.0, 1.0),
        Vector3::new(0.0, 0.0, 1.0),
        Vector2::new(0.5, 0.5),
    )]) {
        bytes.extend_from_slice(&vertex36(position, normal, uv, CANONICAL_TANGENT));
    }
    push_face(&mut bytes, [0, 1, 2]);
    push_face(&mut bytes, [0, 2, 3]);
    for offset in [0u32, 1, 2] {
        push_u32(&mut bytes, offset);
    }
    let mesh = decode_mesh_bytes(&bytes).expect("v3 two LODs");
    assert_eq!(
        mesh.lods(),
        &[
            rbx_assets::MeshLod {
                first_triangle: 0,
                triangle_count: 1,
            },
            rbx_assets::MeshLod {
                first_triangle: 1,
                triangle_count: 1,
            },
        ]
    );
}

#[test]
fn version_4_00_header_prefix_and_body() {
    let mut bytes = version_4_header("4.00", 3, 1, 2, 0, 0, 0);
    assert_eq!(
        &bytes[..],
        &hex(
            "76 65 72 73 69 6f 6e 20 34 2e 30 30 0a 18 00 00 00 03 00 00 00 01 00 00 00
             02 00 00 00 00 00 00 00 00 00 00 00"
        )[..]
    );
    append_vertices40(&mut bytes, 3);
    push_face(&mut bytes, [0, 1, 2]);
    push_u32(&mut bytes, 0);
    push_u32(&mut bytes, 1);
    let mesh = decode_mesh_bytes(&bytes).expect("version 4.00");
    assert!(approx(mesh.bounds().max, Vector3::new(1.0, 1.0, 0.0)));
    assert_eq!(mesh.lods().len(), 1);
    assert_eq!(mesh.lods()[0].triangle_count, 1);
}

#[test]
fn version_5_00_header_prefix_and_body() {
    let mut bytes = version_5_header(3, 1, 2, 0, 0);
    assert_eq!(
        &bytes[..],
        &hex(
            "76 65 72 73 69 6f 6e 20 35 2e 30 30 0a 20 00 00 00 03 00 00 00 01 00 00 00
             02 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00"
        )[..]
    );
    append_vertices40(&mut bytes, 3);
    push_face(&mut bytes, [0, 1, 2]);
    push_u32(&mut bytes, 0);
    push_u32(&mut bytes, 1);
    let mesh = decode_mesh_bytes(&bytes).expect("version 5.00");
    assert!(approx(mesh.extent(), Vector3::new(1.0, 1.0, 0.0)));
    assert_eq!(mesh.lods().len(), 1);

    // A v5 file may carry a FACS blob after the subsets; framing is skipped.
    let mut with_facs = version_5_header(3, 1, 2, 1, 24);
    append_vertices40(&mut with_facs, 3);
    push_face(&mut with_facs, [0, 1, 2]);
    push_u32(&mut with_facs, 0);
    push_u32(&mut with_facs, 1);
    with_facs.extend_from_slice(&[0u8; 24]);
    let decoded = decode_mesh_bytes(&with_facs).expect("v5 FACS blob");
    assert_eq!(decoded.triangle_count(), 1);
}

#[test]
fn version_4_and_5_lods_partition_the_shared_faces() {
    for version5 in [false, true] {
        let mut bytes = if version5 {
            version_5_header(4, 2, 3, 0, 0)
        } else {
            version_4_header("4.00", 4, 2, 3, 0, 0, 0)
        };
        append_vertices40(&mut bytes, 3);
        bytes.extend_from_slice(&vertex40(
            Vector3::new(0.0, 0.0, 1.0),
            Vector3::new(0.0, 0.0, 1.0),
            Vector2::new(0.5, 0.5),
            CANONICAL_TANGENT,
            [255, 255, 255, 255],
        ));
        push_face(&mut bytes, [0, 1, 2]);
        push_face(&mut bytes, [0, 2, 3]);
        for offset in [0u32, 1, 2] {
            push_u32(&mut bytes, offset);
        }
        let mesh = decode_mesh_bytes(&bytes).expect("two LODs");
        assert_eq!(mesh.lods().len(), 2);
        assert_eq!(mesh.lods()[0].triangle_count, 1);
        assert_eq!(mesh.lods()[1].first_triangle, 1);
        assert_eq!(mesh.lods()[1].triangle_count, 1);
    }
}

#[test]
fn invalid_lod_lists_are_decode_errors() {
    for offsets in [vec![1u32, 2], vec![0u32, 0], vec![0u32, 3], vec![0u32, 1]] {
        let mut bytes = version_3_header(3, 2, offsets.len());
        append_vertices36(&mut bytes, 3);
        push_face(&mut bytes, [0, 1, 2]);
        push_face(&mut bytes, [0, 1, 2]);
        for offset in offsets {
            push_u32(&mut bytes, offset);
        }
        let error = decode_mesh_bytes(&bytes).expect_err("bad LOD list");
        assert_eq!(error.kind(), LoadErrorKind::Decode);
        assert!(error.detail().contains("version 3.00"));
        assert!(error.detail().contains("offset"));
    }
}

#[test]
fn spec_negative_vectors() {
    // A count of two with one face of data.
    let mut short = b"version 1.00\n2\n".to_vec();
    short.extend_from_slice(&version_1_00_file()[15..]);
    let error = decode_mesh_bytes(&short).expect_err("short v1");
    assert_eq!(error.kind(), LoadErrorKind::Decode);

    // The v3 header truncated right after num_faces.
    let error = decode_mesh_bytes(&version_3_00_file()[..29]).expect_err("short v3 header");
    assert_eq!(error.kind(), LoadErrorKind::Decode);
    assert!(error.detail().contains("version 3.00"));

    // An out-of-range face index.
    let mut bad_index = version_3_00_file();
    bad_index[0x89] = 3;
    let error = decode_mesh_bytes(&bad_index).expect_err("index outside vertices");
    assert_eq!(error.kind(), LoadErrorKind::Decode);
    assert!(error.detail().contains("index 3"));
    assert!(error.detail().contains("offset 0x0089"));

    // A vertex count that overflows the limit before allocation.
    let mut huge = version_3_00_file();
    huge[0x15..0x19].copy_from_slice(&u32::MAX.to_le_bytes());
    let error = decode_mesh_bytes(&huge).expect_err("huge count");
    assert!(matches!(
        error.kind(),
        LoadErrorKind::TooLarge | LoadErrorKind::Decode
    ));

    // An unknown version is unsupported and names the version.
    let error = decode_mesh_bytes(b"version 8.00\n").expect_err("version 8");
    assert_eq!(error.kind(), LoadErrorKind::UnsupportedFormat);
    assert!(error.detail().contains("version 8.00"));

    // A version line without a terminator.
    let error = decode_mesh_bytes(b"version 1.00").expect_err("no terminator");
    assert_eq!(error.kind(), LoadErrorKind::Decode);

    // A version line with a malformed shape.
    let error = decode_mesh_bytes(b"version x.00\n").expect_err("bad version shape");
    assert_eq!(error.kind(), LoadErrorKind::Decode);

    // A v6 chunk whose size runs past EOF.
    let mut v6 = b"version 6.00\n".to_vec();
    v6.extend_from_slice(b"COREMESH");
    push_u32(&mut v6, 1);
    push_u32(&mut v6, u32::MAX);
    v6.extend_from_slice(&[0; 8]);
    let error = decode_mesh_bytes(&v6).expect_err("v6 chunk overrun");
    assert_eq!(error.kind(), LoadErrorKind::Decode);
    assert!(error.detail().contains("version 6.00"));
    assert!(error.detail().contains("past EOF"));

    // A v7 COREMESH v2 chunk needs a Draco decoder that is not available.
    let mut v7 = b"version 7.00\n".to_vec();
    v7.extend_from_slice(b"COREMESH");
    push_u32(&mut v7, 2);
    push_u32(&mut v7, 4);
    v7.extend_from_slice(&[0, 0, 0, 0]);
    let error = decode_mesh_bytes(&v7).expect_err("v7 Draco");
    assert_eq!(error.kind(), LoadErrorKind::UnsupportedFormat);
    assert!(error.detail().contains("version 7.00"));
}

#[test]
fn malformed_binary_fields_are_typed() {
    // A v2 body that is not exactly the declared arrays.
    let mut trailing = version_2_file(3, 1);
    append_vertices36(&mut trailing, 3);
    push_face(&mut trailing, [0, 1, 2]);
    trailing.push(0);
    let error = decode_mesh_bytes(&trailing).expect_err("trailing byte");
    assert_eq!(error.kind(), LoadErrorKind::Decode);

    // An unknown v3 vertex size is a layout extension.
    let mut vertex_size = version_3_00_file();
    vertex_size[0x0f] = 37;
    let error = decode_mesh_bytes(&vertex_size).expect_err("vertex size");
    assert_eq!(error.kind(), LoadErrorKind::UnsupportedFormat);
    assert!(error.detail().contains("version 3.00"));

    // An unknown v3 face size is a layout extension.
    let mut face_size = version_3_00_file();
    face_size[0x10] = 8;
    let error = decode_mesh_bytes(&face_size).expect_err("face size");
    assert_eq!(error.kind(), LoadErrorKind::UnsupportedFormat);

    // A non-finite position is malformed.
    let mut nan_position = version_3_00_file();
    nan_position[0x1d..0x21].copy_from_slice(&f32::NAN.to_le_bytes());
    let error = decode_mesh_bytes(&nan_position).expect_err("NaN position");
    assert_eq!(error.kind(), LoadErrorKind::Decode);
    assert!(error.detail().contains("position is not finite"));

    // A non-finite normal is derivable and recomputed, not rejected.
    let mut nan_normal = version_3_00_file();
    nan_normal[0x29..0x2d].copy_from_slice(&f32::INFINITY.to_le_bytes());
    let mesh = decode_mesh_bytes(&nan_normal).expect("normal fallback");
    assert!(approx(mesh.normal(0).unwrap(), Vector3::new(0.0, 0.0, 1.0)));

    // A non-finite UV is malformed.
    let mut bad_uv = version_3_00_file();
    bad_uv[0x35..0x39].copy_from_slice(&f32::NAN.to_le_bytes());
    let error = decode_mesh_bytes(&bad_uv).expect_err("NaN UV");
    assert_eq!(error.kind(), LoadErrorKind::Decode);

    // A 36-byte v4 vertex record is not self-describing; the fixed 40-byte
    // form is required.
    let mut short_vertices = version_4_header("4.00", 3, 1, 0, 0, 0, 0);
    append_vertices36(&mut short_vertices, 3);
    push_face(&mut short_vertices, [0, 1, 2]);
    assert!(decode_mesh_bytes(&short_vertices).is_err());
}

#[test]
fn version_1_malformed_text_is_rejected() {
    for text in [
        b"version 1.00\n-1\n".as_slice(),
        b"version 1.00\nx\n".as_slice(),
        b"version 1.00\n1\n[0,0,0][0,0,1][0,0,0]".as_slice(),
        b"version 1.00\n1\n[0,0,0][0,0,1][0,0][1,0,0]\n".as_slice(),
        b"version 1.00\n1\n[0,0,0][0,0,1][0,0,0][1,0,0][0,0,1][1,0,0][0,1,0][0,0,1][0,1,0]x"
            .as_slice(),
    ] {
        let error = decode_mesh_bytes(text).expect_err("malformed v1");
        assert_eq!(error.kind(), LoadErrorKind::Decode);
        assert!(error.detail().contains("version 1.00"));
    }
}

#[test]
fn version_1_accepts_leading_plus_and_exponent_components() {
    let text =
        b"version 1.01\n1\n[+0,0,0][0,0,1][0,0,0][1e0,0,0][0,0,1][1,0,0][0,1.0,0][0,0,1][0,1,0]";
    let mesh = decode_mesh_bytes(text).expect("numeric grammar");
    assert!(approx(mesh.bounds().max, Vector3::new(1.0, 1.0, 0.0)));
    assert_eq!(mesh.triangle_count(), 1);
}

#[test]
fn truncation_sweep_never_panics() {
    let files = [
        version_1_00_file(),
        with_crlf(version_1_00_file()),
        version_1_01_file(),
        version_3_00_file(),
    ];
    for file in files {
        for length in 0..file.len() {
            let truncated = &file[..length];
            let result = decode_mesh_bytes(truncated);
            assert!(
                result.is_err(),
                "prefix of {length} bytes decoded as a complete mesh"
            );
        }
        assert!(decode_mesh_bytes(&file).is_ok());
    }
}

#[test]
fn truncation_sweep_covers_versions_2_4_and_5() {
    let mut v2 = version_2_file(3, 1);
    append_vertices36(&mut v2, 3);
    push_face(&mut v2, [0, 1, 2]);

    let mut v4 = version_4_header("4.00", 3, 1, 2, 0, 0, 0);
    append_vertices40(&mut v4, 3);
    push_face(&mut v4, [0, 1, 2]);
    push_u32(&mut v4, 0);
    push_u32(&mut v4, 1);

    let mut v5 = version_5_header(3, 1, 2, 0, 0);
    append_vertices40(&mut v5, 3);
    push_face(&mut v5, [0, 1, 2]);
    push_u32(&mut v5, 0);
    push_u32(&mut v5, 1);

    for file in [v2, v4, v5] {
        for length in 0..file.len() {
            let result = decode_mesh_bytes(&file[..length]);
            assert!(
                result.is_err(),
                "prefix of {length} bytes decoded as a complete mesh"
            );
        }
        assert!(decode_mesh_bytes(&file).is_ok());
    }
}
