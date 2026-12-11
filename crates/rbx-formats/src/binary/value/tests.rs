//! Specification vectors for every property value encoding.

use std::collections::HashMap;

use rbx_math::{ColorSequenceKeypoint, NumberSequenceKeypoint};
use rbx_variant::{
    AssetContentMap, AssetContentMapEntry, Axes, BrickColor, CFrame, Color3, Color3uint8,
    ColorSequence, Content, CustomPhysicalProperties, EnumValue, Faces, Font, FontStyle,
    NetAssetRef, NumberRange, NumberSequence, Ray, Rect, SecurityCapabilities, SharedString, UDim,
    UDim2, UniqueId, Variant, Vector2, Vector2int16, Vector3, Vector3int16,
};

use super::super::cursor::Cursor;
use super::super::error::BinaryError;
use super::{DecodedValues, decode_asset_content_map, decode_values, encode_values, types};
use crate::PropertyType;

fn hex(text: &str) -> Vec<u8> {
    text.split_whitespace()
        .map(|byte| u8::from_str_radix(byte, 16).expect("test hex byte"))
        .collect()
}

fn empty_pool() -> Vec<SharedString> {
    Vec::new()
}

fn decode(type_id: u8, bytes: &[u8], count: usize, pool: &[SharedString]) -> DecodedValues {
    decode_with_declared(type_id, bytes, count, pool, None)
}

fn decode_with_declared(
    type_id: u8,
    bytes: &[u8],
    count: usize,
    pool: &[SharedString],
    declared: Option<PropertyType>,
) -> DecodedValues {
    let mut cursor = Cursor::new(bytes);
    let decoded = decode_values(type_id, &mut cursor, count, pool, declared).expect("decode");
    if let DecodedValues::Values(_) = decoded {
        assert!(cursor.is_empty(), "decoder left bytes behind");
    }
    decoded
}

fn decoded_values(type_id: u8, bytes: &[u8], count: usize, pool: &[SharedString]) -> Vec<Variant> {
    match decode(type_id, bytes, count, pool) {
        DecodedValues::Values(values) => values,
        DecodedValues::Skip => panic!("expected values, got Skip"),
    }
}

fn encode(type_id: u8, values: &[Variant], pool: &[SharedString]) -> Vec<u8> {
    let index: HashMap<SharedString, u32> = pool
        .iter()
        .cloned()
        .enumerate()
        .map(|(position, string)| (string, position as u32))
        .collect();
    let slots: Vec<Option<&Variant>> = values.iter().map(Some).collect();
    let mut out = Vec::new();
    encode_values(type_id, &slots, &index, &mut out).expect("encode");
    out
}

fn assert_vector(type_id: u8, values: &[Variant], text: &str) {
    assert_vector_with_pool(type_id, values, text, &empty_pool());
}

fn assert_vector_with_pool(type_id: u8, values: &[Variant], text: &str, pool: &[SharedString]) {
    let bytes = hex(text);
    assert_eq!(
        decoded_values(type_id, &bytes, values.len(), pool),
        values,
        "decoding vector {text}"
    );
    assert_eq!(
        encode(type_id, values, pool),
        bytes,
        "encoding vector {text}"
    );
}

#[test]
fn vector_7_2_6_and_7_3_1_strings() {
    assert_vector(
        types::STRING,
        &[
            Variant::String(String::from("hi")),
            Variant::String(String::from("A")),
        ],
        "02 00 00 00 68 69 01 00 00 00 41",
    );
    assert_vector(
        types::STRING,
        &[Variant::String(String::new())],
        "00 00 00 00",
    );
}

#[test]
fn vector_7_3_27_bytecode_uses_the_string_layout() {
    assert_vector(
        types::BYTECODE,
        &[
            Variant::BinaryString(b"hi".to_vec()),
            Variant::BinaryString(b"A".to_vec()),
        ],
        "02 00 00 00 68 69 01 00 00 00 41",
    );
}

#[test]
fn binary_string_properties_keep_non_utf8_bytes() {
    let bytes = [0x02, 0x00, 0x00, 0x00, 0xFF, 0xFE];
    assert_eq!(
        decoded_values(types::STRING, &bytes, 1, &[]),
        [Variant::BinaryString(vec![0xFF, 0xFE])]
    );
}

#[test]
fn vector_7_2_7_and_7_3_2_bool() {
    assert_vector(
        types::BOOL,
        &[
            Variant::Bool(true),
            Variant::Bool(false),
            Variant::Bool(true),
        ],
        "01 00 01",
    );
}

#[test]
fn vector_7_3_3_int32() {
    assert_vector(
        types::INT32,
        &[
            Variant::Int32(0),
            Variant::Int32(-1),
            Variant::Int32(2),
            Variant::Int32(-3),
        ],
        "00 00 00 00 00 00 00 00 00 00 00 00 00 01 04 05",
    );
}

#[test]
fn vector_7_3_4_float32() {
    assert_vector(
        types::FLOAT32,
        &[
            Variant::Float32(0.0),
            Variant::Float32(1.0),
            Variant::Float32(-1.0),
            Variant::Float32(0.5),
        ],
        "00 7F 7F 7E 00 00 00 00 00 00 00 00 00 00 01 00",
    );
}

#[test]
fn float32_signed_zero_and_nan_bits_survive() {
    let values = [
        Variant::Float32(f32::from_bits(0x8000_0000)),
        Variant::Float32(f32::from_bits(0x7FC0_0001)),
        Variant::Float32(f32::from_bits(0xFFC0_0002)),
    ];
    let encoded = encode(types::FLOAT32, &values, &[]);
    let decoded = decoded_values(types::FLOAT32, &encoded, values.len(), &[]);
    for (value, decoded) in values.iter().zip(decoded) {
        match (value, decoded) {
            (Variant::Float32(expected), Variant::Float32(actual)) => {
                assert_eq!(expected.to_bits(), actual.to_bits());
            }
            _ => panic!("expected Float32 values"),
        }
    }

    let zeros = [Variant::Float64(0.0), Variant::Float64(-0.0)];
    let encoded = encode(types::FLOAT64, &zeros, &[]);
    let decoded = decoded_values(types::FLOAT64, &encoded, zeros.len(), &[]);
    for (value, decoded) in zeros.iter().zip(decoded) {
        match (value, decoded) {
            (Variant::Float64(expected), Variant::Float64(actual)) => {
                assert_eq!(expected.to_bits(), actual.to_bits());
            }
            _ => panic!("expected Float64 values"),
        }
    }
}

#[test]
fn vector_7_3_5_float64() {
    assert_vector(
        types::FLOAT64,
        &[Variant::Float64(1.0), Variant::Float64(-2.5)],
        "00 00 00 00 00 00 F0 3F 00 00 00 00 00 00 04 C0",
    );
}

#[test]
fn vector_7_3_6_udim() {
    assert_vector(
        types::UDIM,
        &[
            Variant::UDim(UDim {
                scale: 0.5,
                offset: -1,
            }),
            Variant::UDim(UDim {
                scale: 1.0,
                offset: 2,
            }),
        ],
        "7E 7F 00 00 00 00 00 00 00 00 00 00 00 00 01 04",
    );
}

#[test]
fn vector_7_3_7_udim2() {
    assert_vector(
        types::UDIM2,
        &[Variant::UDim2(UDim2 {
            x: UDim {
                scale: 0.5,
                offset: -1,
            },
            y: UDim {
                scale: 2.0,
                offset: 3,
            },
        })],
        "7E 00 00 00 80 00 00 00 00 00 00 01 00 00 00 06",
    );
    assert_vector(
        types::UDIM2,
        &[
            Variant::UDim2(UDim2 {
                x: UDim {
                    scale: 0.5,
                    offset: -1,
                },
                y: UDim {
                    scale: 2.0,
                    offset: 3,
                },
            }),
            Variant::UDim2(UDim2 {
                x: UDim {
                    scale: 1.0,
                    offset: 2,
                },
                y: UDim {
                    scale: 4.0,
                    offset: 4,
                },
            }),
        ],
        "7E 7F 00 00 00 00 00 00 80 81 00 00 00 00 00 00 \
         00 00 00 00 00 00 01 04 00 00 00 00 00 00 06 08",
    );
}

#[test]
fn vector_7_3_8_ray() {
    assert_vector(
        types::RAY,
        &[Variant::Ray(Ray {
            origin: Vector3::new(1.0, 2.0, 3.0),
            direction: Vector3::new(0.0, 0.0, -1.0),
        })],
        "00 00 80 3F 00 00 00 40 00 00 40 40 00 00 00 00 00 00 00 00 00 00 80 BF",
    );
}

#[test]
fn vector_7_3_9_faces() {
    assert_vector(
        types::FACES,
        &[
            Variant::Faces(Faces {
                right: true,
                ..Faces::default()
            }),
            Variant::Faces(Faces {
                front: true,
                ..Faces::default()
            }),
            Variant::Faces(Faces {
                top: true,
                back: true,
                ..Faces::default()
            }),
        ],
        "01 20 06",
    );
}

#[test]
fn vector_7_3_10_axes() {
    assert_vector(
        types::AXES,
        &[
            Variant::Axes(Axes {
                x: true,
                ..Axes::default()
            }),
            Variant::Axes(Axes {
                x: true,
                z: true,
                ..Axes::default()
            }),
        ],
        "01 05",
    );
}

#[test]
fn vector_7_3_11_brick_color() {
    assert_vector(
        types::BRICK_COLOR,
        &[
            Variant::BrickColor(BrickColor::from_number(1004)),
            Variant::BrickColor(BrickColor::from_number(37)),
        ],
        "00 00 00 00 03 00 EC 25",
    );
}

#[test]
fn vector_7_3_12_color3() {
    assert_vector(
        types::COLOR3,
        &[Variant::Color3(Color3::new(1.0, 0.5, 0.0))],
        "7F 00 00 00 7E 00 00 00 00 00 00 00",
    );
}

#[test]
fn vector_7_3_13_vector2() {
    assert_vector(
        types::VECTOR2,
        &[Variant::Vector2(Vector2::new(1.0, 2.0))],
        "7F 00 00 00 80 00 00 00",
    );
}

#[test]
fn vector_7_3_14_vector3() {
    assert_vector(
        types::VECTOR3,
        &[Variant::Vector3(Vector3::new(1.0, 2.0, 3.0))],
        "7F 00 00 00 80 00 00 00 80 80 00 00",
    );
}

#[test]
fn vector_7_3_15_cframe_special_rotations() {
    let bytes = hex("02 7F 00 00 00 80 00 00 00 80 80 00 00");
    assert_eq!(
        decoded_values(types::CFRAME, &bytes, 1, &[]),
        [Variant::CFrame(CFrame::new(1.0, 2.0, 3.0))]
    );

    let bytes = hex("20 81 00 00 00 81 40 00 00 81 80 00 00");
    let quarter_turn =
        CFrame::from_components(4.0, 5.0, 6.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0, -1.0, 0.0, 0.0);
    assert_eq!(
        decoded_values(types::CFRAME, &bytes, 1, &[]),
        [Variant::CFrame(quarter_turn)]
    );
}

#[test]
fn vector_7_3_15_cframe_full_matrix() {
    let text = "00 D7 B3 5D 3F 00 00 00 BF 00 00 00 00 00 00 00 3F \
                D7 B3 5D 3F 00 00 00 00 00 00 00 00 00 00 00 00 00 \
                00 80 3F 7F 00 00 00 80 00 00 00 80 80 00 00";
    let frame = CFrame::from_components(
        1.0,
        2.0,
        3.0,
        0.866_025_4,
        -0.5,
        0.0,
        0.5,
        0.866_025_4,
        0.0,
        0.0,
        0.0,
        1.0,
    );
    assert_vector(types::CFRAME, &[Variant::CFrame(frame)], text);
}

#[test]
fn cframe_identity_at_origin_round_trips() {
    let frame = CFrame::IDENTITY;
    let encoded = encode(types::CFRAME, &[Variant::CFrame(frame)], &[]);
    // This writer always emits the full-matrix selector.
    assert_eq!(encoded.len(), 1 + 36 + 12);
    assert_eq!(
        decoded_values(types::CFRAME, &encoded, 1, &[]),
        [Variant::CFrame(frame)]
    );
}

#[test]
fn vector_7_3_16_enum() {
    assert_vector(
        types::ENUM,
        &[
            Variant::Enum(EnumValue(1)),
            Variant::Enum(EnumValue(0x0203)),
        ],
        "00 00 00 00 00 02 01 03",
    );
}

#[test]
fn vector_7_3_17_referent() {
    assert_vector(
        types::REFERENT,
        &[
            Variant::Ref(rbx_variant::Ref::new(8)),
            Variant::Ref(rbx_variant::Ref::new(6)),
            Variant::Ref(None),
        ],
        "00 00 00 00 00 00 00 00 00 0E 03 0B",
    );
}

#[test]
fn vector_7_3_18_vector3int16() {
    assert_vector(
        types::VECTOR3INT16,
        &[
            Variant::Vector3int16(Vector3int16::new(1, 2, 3)),
            Variant::Vector3int16(Vector3int16::new(-1, -2, -3)),
        ],
        "01 00 02 00 03 00 FF FF FE FF FD FF",
    );
}

#[test]
fn vector_7_3_19_number_sequence() {
    let sequence = NumberSequence::from_keypoints(vec![
        NumberSequenceKeypoint::new_with_envelope(0.0, 0.5, 0.0).expect("keypoint"),
        NumberSequenceKeypoint::new_with_envelope(1.0, 1.0, 0.25).expect("keypoint"),
    ])
    .expect("sequence");
    assert_vector(
        types::NUMBER_SEQUENCE,
        &[Variant::NumberSequence(sequence)],
        "02 00 00 00 \
         00 00 00 00 00 00 00 3F 00 00 00 00 \
         00 00 80 3F 00 00 80 3F 00 00 80 3E",
    );
}

#[test]
fn vector_7_3_20_color_sequence() {
    let white = Color3::new(1.0, 1.0, 1.0);
    let black = Color3::new(0.0, 0.0, 0.0);
    let sequence = ColorSequence::from_keypoints(vec![
        ColorSequenceKeypoint::new(0.0, white).expect("keypoint"),
        ColorSequenceKeypoint::new(1.0, black).expect("keypoint"),
    ])
    .expect("sequence");
    assert_vector(
        types::COLOR_SEQUENCE,
        &[Variant::ColorSequence(sequence)],
        "02 00 00 00 \
         00 00 00 00 00 00 80 3F 00 00 80 3F 00 00 80 3F 00 00 00 00 \
         00 00 80 3F 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00",
    );
}

#[test]
fn color_sequence_ignores_the_fifth_float() {
    let bytes = hex("02 00 00 00 \
         00 00 00 00 00 00 80 3F 00 00 80 3F 00 00 80 3F 00 00 F6 42 \
         00 00 80 3F 00 00 00 00 00 00 00 00 00 00 00 00 00 00 E0 C0");
    let white = Color3::new(1.0, 1.0, 1.0);
    let black = Color3::new(0.0, 0.0, 0.0);
    let sequence = ColorSequence::from_keypoints(vec![
        ColorSequenceKeypoint::new(0.0, white).expect("keypoint"),
        ColorSequenceKeypoint::new(1.0, black).expect("keypoint"),
    ])
    .expect("sequence");
    assert_eq!(
        decoded_values(types::COLOR_SEQUENCE, &bytes, 1, &[]),
        [Variant::ColorSequence(sequence)]
    );
}

#[test]
fn vector_7_3_21_number_range() {
    assert_vector(
        types::NUMBER_RANGE,
        &[Variant::NumberRange(
            NumberRange::try_new(0.25, 0.75).expect("range"),
        )],
        "00 00 80 3E 00 00 40 3F",
    );
}

#[test]
fn vector_7_3_22_rect() {
    assert_vector(
        types::RECT,
        &[Variant::Rect(Rect::from_corners(1.0, 2.0, 3.0, 4.0))],
        "7F 00 00 00 80 00 00 00 80 80 00 00 81 00 00 00",
    );
}

#[test]
fn vector_7_3_23_physical_properties() {
    assert_vector(
        types::PHYSICAL_PROPERTIES,
        &[Variant::PhysicalProperties(None)],
        "00",
    );
    let custom = CustomPhysicalProperties {
        density: 0.5,
        friction: 0.2,
        elasticity: 0.3,
        friction_weight: 1.0,
        elasticity_weight: 1.0,
        acoustic_absorption: 1.0,
    };
    assert_vector(
        types::PHYSICAL_PROPERTIES,
        &[Variant::PhysicalProperties(Some(custom))],
        "01 00 00 00 3F CD CC 4C 3E 9A 99 99 3E 00 00 80 3F 00 00 80 3F",
    );
    let mut with_acoustic_value = custom;
    with_acoustic_value.acoustic_absorption = 0.25;
    assert_vector(
        types::PHYSICAL_PROPERTIES,
        &[Variant::PhysicalProperties(Some(with_acoustic_value))],
        "03 00 00 00 3F CD CC 4C 3E 9A 99 99 3E 00 00 80 3F 00 00 80 3F 00 00 80 3E",
    );
    // A clear acoustic bit with a custom block means the 1.0 default.
    let without_acoustic = hex("01 00 00 00 3F CD CC 4C 3E 9A 99 99 3E 00 00 80 3F 00 00 80 3F");
    assert_eq!(
        decoded_values(types::PHYSICAL_PROPERTIES, &without_acoustic, 1, &[]),
        [Variant::PhysicalProperties(Some(custom))]
    );
    // Flag 02 has the acoustic bit set but no custom block; it is readable
    // as the default value even though the writer emits 00 for it.
    let no_custom = hex("02");
    assert_eq!(
        decoded_values(types::PHYSICAL_PROPERTIES, &no_custom, 1, &[]),
        [Variant::PhysicalProperties(None)]
    );
}

#[test]
fn vector_7_3_24_color3uint8() {
    assert_vector(
        types::COLOR3UINT8,
        &[
            Variant::Color3uint8(Color3uint8 {
                r: 255,
                g: 128,
                b: 0,
            }),
            Variant::Color3uint8(Color3uint8 { r: 1, g: 2, b: 3 }),
        ],
        "FF 01 80 02 00 03",
    );
}

#[test]
fn vector_7_3_25_int64() {
    assert_vector(
        types::INT64,
        &[
            Variant::Int64(0),
            Variant::Int64(-1),
            Variant::Int64(1 << 40),
        ],
        "00 00 00 00 00 00 00 00 02 00 00 00 00 00 00 00 \
         00 00 00 00 00 00 01 00",
    );
}

#[test]
fn vector_7_3_26_shared_string() {
    let pool = [b"a", b"b", b"c", b"d"].map(|bytes| SharedString::new(bytes.to_vec()));
    assert_vector_with_pool(
        types::SHARED_STRING,
        &[
            Variant::SharedString(pool[0].clone()),
            Variant::SharedString(pool[3].clone()),
        ],
        "00 00 00 00 00 00 00 03",
        &pool,
    );
}

#[test]
fn vector_7_3_28_optional_cframe() {
    let bytes = hex("10 02 02 \
         00 00 00 00 00 00 00 00 \
         00 00 00 00 00 00 00 00 \
         7F 00 00 00 00 00 00 00 \
         02 01 00");
    assert_eq!(
        decoded_values(types::OPTIONAL, &bytes, 2, &[]),
        [
            Variant::OptionalCFrame(Some(CFrame::new(0.0, 0.0, 1.0))),
            Variant::OptionalCFrame(None),
        ]
    );
    let encoded = encode(
        types::OPTIONAL,
        &[
            Variant::OptionalCFrame(Some(CFrame::new(0.0, 0.0, 1.0))),
            Variant::OptionalCFrame(None),
        ],
        &[],
    );
    assert_eq!(
        decoded_values(types::OPTIONAL, &encoded, 2, &[]),
        [
            Variant::OptionalCFrame(Some(CFrame::new(0.0, 0.0, 1.0))),
            Variant::OptionalCFrame(None),
        ]
    );
}

#[test]
fn vector_7_3_29_unique_id() {
    assert_vector(
        types::UNIQUE_ID,
        &[Variant::UniqueId(UniqueId {
            index: 5,
            time: 100,
            random: 42,
        })],
        "00 00 00 05 00 00 00 64 00 00 00 00 00 00 00 54",
    );
}

#[test]
fn vector_7_3_30_font() {
    assert_vector(
        types::FONT,
        &[Variant::Font(Font {
            family: String::from("font"),
            weight: 700,
            style: FontStyle::Italic,
            cached_face_id: None,
        })],
        "04 00 00 00 66 6F 6E 74 BC 02 01 00 00 00 00",
    );
}

#[test]
fn vector_7_3_31_security_capabilities() {
    assert_vector(
        types::SECURITY_CAPABILITIES,
        &[Variant::SecurityCapabilities(SecurityCapabilities(5))],
        "00 00 00 00 00 00 00 0A",
    );
}

#[test]
fn vector_7_3_32_content() {
    assert_vector(
        types::CONTENT,
        &[
            Variant::Content(Content::Uri(String::from("rbxassetid://1"))),
            Variant::Content(Content::None),
        ],
        "00 00 00 00 00 00 02 00 \
         01 00 00 00 \
         0E 00 00 00 72 62 78 61 73 73 65 74 69 64 3A 2F 2F 31 \
         00 00 00 00 \
         00 00 00 00",
    );
    assert_vector(
        types::CONTENT,
        &[Variant::Content(Content::Object(
            rbx_variant::Ref::new(4).expect("ref"),
        ))],
        "00 00 00 04 00 00 00 00 01 00 00 00 00 00 00 06 00 00 00 00",
    );
}

#[test]
fn vector_7_3_33_asset_content_map() {
    let empty = Variant::AssetContentMap(AssetContentMap::default());
    assert_vector(
        types::ASSET_CONTENT_MAP,
        std::slice::from_ref(&empty),
        "02 00 00 00 00 00 00 00 00",
    );
    assert_eq!(
        decoded_values(
            types::ASSET_CONTENT_MAP,
            &hex("02 00 00 00 00 00 00 00 00"),
            1,
            &[]
        ),
        [empty]
    );

    let one = AssetContentMap {
        bundle_asset_id: None,
        entries: vec![AssetContentMapEntry {
            key: String::from("k"),
            data: b"v".to_vec(),
        }],
    };
    assert_vector(
        types::ASSET_CONTENT_MAP,
        &[Variant::AssetContentMap(one.clone())],
        "02 01 00 00 00 00 00 00 00 01 00 00 00 6B 01 00 00 00 76",
    );
    assert_eq!(one.get("k"), Some(b"v".as_slice()));
    assert_eq!(
        decoded_values(
            types::ASSET_CONTENT_MAP,
            &hex("02 01 00 00 00 00 00 00 00 01 00 00 00 6B 01 00 00 00 76"),
            1,
            &[]
        ),
        [Variant::AssetContentMap(one)]
    );

    let bundle = AssetContentMap {
        bundle_asset_id: Some(String::from("123")),
        entries: Vec::new(),
    };
    assert_vector(
        types::ASSET_CONTENT_MAP,
        &[Variant::AssetContentMap(bundle.clone())],
        "01 03 00 00 00 31 32 33",
    );
    assert_eq!(
        decoded_values(
            types::ASSET_CONTENT_MAP,
            &hex("01 03 00 00 00 31 32 33"),
            1,
            &[]
        ),
        [Variant::AssetContentMap(bundle)]
    );

    // Duplicate keys keep the first value.
    let duplicate = hex("02 02 00 00 00 00 00 00 00 \
         01 00 00 00 6B 01 00 00 00 61 \
         01 00 00 00 6B 01 00 00 00 62");
    assert_eq!(
        decoded_values(types::ASSET_CONTENT_MAP, &duplicate, 1, &[]),
        [Variant::AssetContentMap(AssetContentMap {
            bundle_asset_id: None,
            entries: vec![AssetContentMapEntry {
                key: String::from("k"),
                data: b"a".to_vec(),
            }],
        })]
    );

    // Flags `02` alone is the empty map; flag `03` carries both forms.
    let both = hex("03 03 00 00 00 32 34 36 01 00 00 00 00 00 00 00 \
         01 00 00 00 6B 01 00 00 00 76");
    assert_eq!(
        decoded_values(types::ASSET_CONTENT_MAP, &both, 1, &[]),
        [Variant::AssetContentMap(AssetContentMap {
            bundle_asset_id: Some(String::from("246")),
            entries: vec![AssetContentMapEntry {
                key: String::from("k"),
                data: b"v".to_vec(),
            }],
        })]
    );

    let negative = hex("02 FF FF FF FF FF FF FF FF");
    let mut cursor = Cursor::new(&negative);
    assert!(matches!(
        decode_asset_content_map(&mut cursor),
        Err(BinaryError::InvalidProperty(
            "AssetContentMap has a negative entry count"
        ))
    ));
}

#[test]
fn vector_7_3_26_net_asset_ref_uses_the_shared_string_pool() {
    let pool = [SharedString::new(b"key".to_vec())];
    let value = Variant::NetAssetRef(NetAssetRef(pool[0].clone()));
    let bytes = encode(types::SHARED_STRING, std::slice::from_ref(&value), &pool);
    assert_eq!(bytes, hex("00 00 00 00"));
    assert_eq!(
        decoded_values(types::SHARED_STRING, &bytes, 1, &pool),
        [Variant::SharedString(pool[0].clone())]
    );
    assert_eq!(
        match decode_with_declared(
            types::SHARED_STRING,
            &bytes,
            1,
            &pool,
            Some(PropertyType::NetAssetRef),
        ) {
            DecodedValues::Values(values) => values,
            DecodedValues::Skip => panic!("expected values"),
        },
        [value]
    );
    assert!(matches!(
        encode_values(
            types::SHARED_STRING,
            &[Some(&Variant::Int32(1))],
            &HashMap::new(),
            &mut Vec::new(),
        ),
        Err(BinaryError::InvalidProperty(_))
    ));
}

#[test]
fn vector_7_3_34_legacy_vector2int16() {
    assert_vector(
        types::VECTOR2INT16,
        &[
            Variant::Vector2int16(Vector2int16::new(1, 2)),
            Variant::Vector2int16(Vector2int16::new(-1, -2)),
        ],
        "01 00 02 00 FF FF FE FF",
    );
}

#[test]
fn quaternion_cframe_is_skipped() {
    assert!(matches!(
        decode(types::CFRAME_QUAT, &[0xAA; 32], 1, &[]),
        DecodedValues::Skip
    ));
}

#[test]
fn optional_with_another_inner_type_is_skipped() {
    assert!(matches!(
        decode(types::OPTIONAL, &[types::INT32, 0, 0, 0, 0], 1, &[]),
        DecodedValues::Skip
    ));
}

#[test]
fn malformed_values_are_typed_errors() {
    // Unknown CFrame selector.
    let mut cursor = Cursor::new(&[0x01]);
    assert!(matches!(
        decode_values(types::CFRAME, &mut cursor, 1, &[], None),
        Err(BinaryError::InvalidProperty(
            "CFrame has an unknown rotation selector"
        ))
    ));

    // Wrong optional presence type: inner CFrame, one valid frame, then a
    // presence block whose type byte is not Bool.
    let bytes = hex("10 02 7F 00 00 00 00 00 00 00 00 00 00 00 01");
    let mut cursor = Cursor::new(&bytes);
    assert!(matches!(
        decode_values(types::OPTIONAL, &mut cursor, 1, &[], None),
        Err(BinaryError::InvalidProperty(
            "optional value does not use a Bool presence array"
        ))
    ));

    // Truncated Int32 stream.
    let mut cursor = Cursor::new(&[0u8; 3]);
    assert!(matches!(
        decode_values(types::INT32, &mut cursor, 1, &[], None),
        Err(BinaryError::UnexpectedEof)
    ));

    // BrickColor numbers are stored in more bits than the variant keeps.
    let mut cursor = Cursor::new(&[0x00, 0x01, 0x00, 0x00]);
    assert!(matches!(
        decode_values(types::BRICK_COLOR, &mut cursor, 1, &[], None),
        Err(BinaryError::InvalidProperty(
            "BrickColor number is out of range"
        ))
    ));

    // Too many keypoints for the math type.
    let count = 21u32.to_le_bytes();
    let mut cursor = Cursor::new(&count);
    assert!(matches!(
        decode_values(types::NUMBER_SEQUENCE, &mut cursor, 1, &[], None),
        Err(BinaryError::InvalidProperty(
            "NumberSequence has too many keypoints"
        ))
    ));

    // Shared string index without an SSTR pool.
    let mut cursor = Cursor::new(&[0x00, 0x00, 0x00, 0x00]);
    assert!(matches!(
        decode_values(types::SHARED_STRING, &mut cursor, 1, &[], None),
        Err(BinaryError::InvalidProperty(
            "shared string index is out of range"
        ))
    ));
}

#[test]
fn zero_values_consume_no_bytes() {
    assert_eq!(
        decoded_values(types::VECTOR3, &[], 0, &[]),
        Vec::<Variant>::new()
    );
    assert_eq!(
        decoded_values(types::STRING, &[], 0, &[]),
        Vec::<Variant>::new()
    );
}
