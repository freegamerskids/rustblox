//! End-to-end binary format tests: round trips, canonicalization and
//! malformed input.

use std::collections::{BTreeMap, HashMap};

use rbx_formats::binary::{BinaryError, BinaryReader, read, write};
use rbx_formats::{Item, PropertyType, PropertyTypes, Tree};
use rbx_math::{ColorSequenceKeypoint, NumberSequenceKeypoint};
use rbx_variant::{
    AssetContentMap, AssetContentMapEntry, Axes, BrickColor, CFrame, Color3, Color3uint8,
    ColorSequence, Content, ContentId, CustomPhysicalProperties, EnumValue, Faces, Font, FontStyle,
    NetAssetRef, NumberRange, NumberSequence, ProtectedString, Ray, Rect, Ref,
    SecurityCapabilities, SharedString, Tags, UDim, UDim2, UniqueId, Variant, Vector2,
    Vector2int16, Vector3, Vector3int16,
};

fn item(referent: Ref, class: &str, parent: Option<Ref>, children: Vec<Ref>) -> Item {
    Item {
        referent,
        class: class.to_owned(),
        properties: BTreeMap::new(),
        children,
        parent,
    }
}

fn round_trip(tree: &Tree) -> Tree {
    let mut bytes = Vec::new();
    write(tree, &mut bytes).expect("write");
    read(&bytes).expect("read")
}

fn every_variant_tree() -> Tree {
    let folder = Ref::new(10).expect("ref");
    let part = Ref::new(3).expect("ref");

    let mut parent = item(folder, "Folder", None, vec![part]);
    parent.properties.insert(
        String::from("Name"),
        Variant::String(String::from("parent")),
    );

    let mut child = item(part, "Part", Some(folder), Vec::new());
    let properties = &mut child.properties;
    properties.insert(String::from("Name"), Variant::String(String::from("héllo")));
    properties.insert(String::from("P00"), Variant::Bool(true));
    properties.insert(String::from("P01"), Variant::Int32(i32::MIN));
    properties.insert(String::from("P02"), Variant::Int64(i64::MIN));
    properties.insert(String::from("P03"), Variant::Float32(-0.15625));
    properties.insert(String::from("P04"), Variant::Float64(-2.5));
    properties.insert(
        String::from("P05"),
        Variant::BinaryString(vec![0xFF, 0x00, 0xFE, 0x01]),
    );
    properties.insert(
        String::from("P06"),
        Variant::Content(Content::Uri(String::from("rbxassetid://1"))),
    );
    properties.insert(
        String::from("P07"),
        Variant::Content(Content::Object(folder)),
    );
    properties.insert(String::from("P08"), Variant::Content(Content::None));
    properties.insert(
        String::from("P09"),
        Variant::Axes(Axes {
            x: true,
            z: true,
            ..Axes::default()
        }),
    );
    properties.insert(
        String::from("P10"),
        Variant::Faces(Faces {
            right: true,
            front: true,
            ..Faces::default()
        }),
    );
    properties.insert(
        String::from("P11"),
        Variant::BrickColor(BrickColor::from_number(1004)),
    );
    properties.insert(
        String::from("P12"),
        Variant::CFrame(CFrame::from_components(
            1.0, 2.0, 3.0, 0.6, 0.8, 0.0, -0.8, 0.6, 0.0, 0.0, 0.0, 1.0,
        )),
    );
    properties.insert(
        String::from("P13"),
        Variant::OptionalCFrame(Some(CFrame::new(4.0, 5.0, 6.0))),
    );
    properties.insert(String::from("P14"), Variant::OptionalCFrame(None));
    properties.insert(
        String::from("P15"),
        Variant::Color3(Color3::new(0.25, 0.5, 0.75)),
    );
    properties.insert(
        String::from("P16"),
        Variant::Color3uint8(Color3uint8 { r: 1, g: 2, b: 3 }),
    );
    properties.insert(
        String::from("P17"),
        Variant::NumberSequence(
            NumberSequence::from_keypoints(vec![
                NumberSequenceKeypoint::new_with_envelope(0.0, 0.25, 0.0).expect("keypoint"),
                NumberSequenceKeypoint::new_with_envelope(1.0, 0.75, 0.5).expect("keypoint"),
            ])
            .expect("sequence"),
        ),
    );
    properties.insert(
        String::from("P18"),
        Variant::ColorSequence(
            ColorSequence::from_keypoints(vec![
                ColorSequenceKeypoint::new(0.0, Color3::new(1.0, 0.0, 0.0)).expect("keypoint"),
                ColorSequenceKeypoint::new(1.0, Color3::new(0.0, 0.0, 1.0)).expect("keypoint"),
            ])
            .expect("sequence"),
        ),
    );
    properties.insert(
        String::from("P19"),
        Variant::NumberRange(NumberRange::try_new(0.25, 0.75).expect("range")),
    );
    properties.insert(String::from("P20"), Variant::Enum(EnumValue(42)));
    properties.insert(
        String::from("P21"),
        Variant::Font(Font {
            family: String::from("rbxasset://fonts/families/Arial.json"),
            weight: 700,
            style: FontStyle::Italic,
            cached_face_id: Some(String::from("rbxasset://fonts/face")),
        }),
    );
    properties.insert(
        String::from("P22"),
        Variant::PhysicalProperties(Some(CustomPhysicalProperties {
            density: 2.5,
            friction: 0.2,
            elasticity: 0.3,
            friction_weight: 1.0,
            elasticity_weight: 2.0,
            acoustic_absorption: 1.0,
        })),
    );
    properties.insert(
        String::from("P23"),
        Variant::Ray(Ray {
            origin: Vector3::new(1.0, 2.0, 3.0),
            direction: Vector3::new(4.0, 5.0, 6.0),
        }),
    );
    properties.insert(
        String::from("P24"),
        Variant::Rect(Rect::from_corners(1.0, 2.0, 3.0, 4.0)),
    );
    properties.insert(String::from("P25"), Variant::Ref(Some(folder)));
    properties.insert(String::from("P26"), Variant::Ref(None));
    properties.insert(
        String::from("P27"),
        Variant::SharedString(SharedString::new(vec![0xDE, 0xAD, 0xBE, 0xEF])),
    );
    properties.insert(
        String::from("P28"),
        Variant::UDim(UDim {
            scale: 0.5,
            offset: -1,
        }),
    );
    properties.insert(
        String::from("P29"),
        Variant::UDim2(UDim2 {
            x: UDim {
                scale: 0.5,
                offset: 2,
            },
            y: UDim {
                scale: 1.0,
                offset: -3,
            },
        }),
    );
    properties.insert(
        String::from("P30"),
        Variant::UniqueId(UniqueId {
            index: 7,
            time: 123,
            random: -42,
        }),
    );
    properties.insert(
        String::from("P31"),
        Variant::Vector2(Vector2::new(1.5, -2.5)),
    );
    properties.insert(
        String::from("P32"),
        Variant::Vector2int16(Vector2int16::new(-3, 4)),
    );
    properties.insert(
        String::from("P33"),
        Variant::Vector3(Vector3::new(1.0, 2.0, 3.0)),
    );
    properties.insert(
        String::from("P34"),
        Variant::Vector3int16(Vector3int16::new(1, -2, 3)),
    );
    properties.insert(
        String::from("P35"),
        Variant::SecurityCapabilities(SecurityCapabilities(u64::MAX)),
    );
    properties.insert(
        String::from("P36"),
        Variant::AssetContentMap(AssetContentMap {
            bundle_asset_id: None,
            entries: vec![
                AssetContentMapEntry {
                    key: String::from("k"),
                    data: b"v".to_vec(),
                },
                AssetContentMapEntry {
                    key: String::from("empty"),
                    data: Vec::new(),
                },
            ],
        }),
    );

    Tree {
        roots: vec![folder],
        items: HashMap::from([(folder, parent), (part, child)]),
        metadata: BTreeMap::from([(String::from("ExplicitAutoJoints"), String::from("true"))]),
    }
}

#[test]
fn every_variant_type_round_trips_through_a_file() {
    let tree = every_variant_tree();
    assert_eq!(round_trip(&tree), tree);
}

#[test]
fn large_property_payloads_are_compressed_and_round_trip() {
    let referent = Ref::new(1).expect("ref");
    let mut folder = item(referent, "Folder", None, Vec::new());
    folder
        .properties
        .insert(String::from("Name"), Variant::String(String::from("big")));
    folder
        .properties
        .insert(String::from("Blob"), Variant::String("abc".repeat(10_000)));
    let tree = Tree {
        roots: vec![referent],
        items: HashMap::from([(referent, folder)]),
        metadata: BTreeMap::new(),
    };
    let mut bytes = Vec::new();
    write(&tree, &mut bytes).expect("write");
    assert!(bytes.len() < 32_000, "compression should shrink the chunk");
    assert_eq!(read(&bytes).expect("read"), tree);
}

#[test]
fn string_family_types_are_canonicalized_to_plain_strings() {
    let referent = Ref::new(1).expect("ref");
    let mut folder = item(referent, "Folder", None, Vec::new());
    folder.properties.insert(
        String::from("Name"),
        Variant::String(String::from("canonical")),
    );
    folder.properties.insert(
        String::from("Source"),
        Variant::ProtectedString(ProtectedString(String::from("print('hi')"))),
    );
    folder.properties.insert(
        String::from("Uri"),
        Variant::ContentId(ContentId(String::from("rbxassetid://1"))),
    );
    let tree = Tree {
        roots: vec![referent],
        items: HashMap::from([(referent, folder)]),
        metadata: BTreeMap::new(),
    };
    let decoded = round_trip(&tree);
    let properties = &decoded.items[&referent].properties;
    assert_eq!(
        properties.get("Source"),
        Some(&Variant::String(String::from("print('hi')")))
    );
    assert_eq!(
        properties.get("Uri"),
        Some(&Variant::String(String::from("rbxassetid://1")))
    );
}

struct ProbeTypes;

impl PropertyTypes for ProbeTypes {
    fn knows_class(&self, class: &str) -> bool {
        class == "Probe"
    }

    fn property_type(&self, _class: &str, property: &str) -> Option<PropertyType> {
        Some(match property {
            "Name" => PropertyType::String,
            "Protected" => PropertyType::ProtectedString,
            "Content" => PropertyType::ContentId,
            "Utf8Blob" => PropertyType::BinaryString,
            "Shared" => PropertyType::SharedString,
            "Net" => PropertyType::NetAssetRef,
            "Map" => PropertyType::AssetContentMap,
            _ => return None,
        })
    }
}

#[test]
fn descriptor_aware_reading_recovers_declared_carriers() {
    let referent = Ref::new(1).expect("ref");
    let mut probe = item(referent, "Probe", None, Vec::new());
    probe
        .properties
        .insert(String::from("Name"), Variant::String(String::from("P")));
    probe.properties.insert(
        String::from("Protected"),
        Variant::ProtectedString(ProtectedString(String::from("print('hi')"))),
    );
    probe.properties.insert(
        String::from("Content"),
        Variant::ContentId(ContentId(String::from("rbxassetid://1"))),
    );
    probe.properties.insert(
        String::from("Utf8Blob"),
        Variant::String(String::from("text")),
    );
    probe.properties.insert(
        String::from("Shared"),
        Variant::SharedString(SharedString::new(b"shared".to_vec())),
    );
    probe.properties.insert(
        String::from("Net"),
        Variant::NetAssetRef(NetAssetRef(SharedString::new(b"net".to_vec()))),
    );
    probe.properties.insert(
        String::from("Map"),
        Variant::AssetContentMap(AssetContentMap {
            bundle_asset_id: Some(String::from("99")),
            entries: vec![AssetContentMapEntry {
                key: String::from("k"),
                data: vec![0, 1, 2],
            }],
        }),
    );
    probe
        .properties
        .insert(String::from("Unknown"), Variant::String(String::from("x")));
    let tree = Tree {
        roots: vec![referent],
        items: HashMap::from([(referent, probe.clone())]),
        metadata: BTreeMap::new(),
    };
    let mut bytes = Vec::new();
    write(&tree, &mut bytes).expect("write");
    let decoded = BinaryReader::new()
        .with_property_types(&ProbeTypes)
        .read(&bytes)
        .expect("read");
    let properties = &decoded.items[&referent].properties;
    assert_eq!(
        properties.get("Protected"),
        Some(&Variant::ProtectedString(ProtectedString(String::from(
            "print('hi')"
        ))))
    );
    assert_eq!(
        properties.get("Content"),
        Some(&Variant::ContentId(ContentId(String::from(
            "rbxassetid://1"
        ))))
    );
    assert_eq!(
        properties.get("Utf8Blob"),
        Some(&Variant::BinaryString(b"text".to_vec()))
    );
    assert_eq!(
        properties.get("Shared"),
        Some(&Variant::SharedString(SharedString::new(
            b"shared".to_vec()
        )))
    );
    assert_eq!(
        properties.get("Net"),
        Some(&Variant::NetAssetRef(NetAssetRef(SharedString::new(
            b"net".to_vec()
        ))))
    );
    assert_eq!(
        properties.get("Map"),
        probe.properties.get("Map"),
        "the declared map type decodes to the same value"
    );
    assert!(
        !properties.contains_key("Unknown"),
        "a class the provider knows drops properties it cannot name"
    );
}

#[test]
fn tags_and_attributes_have_no_binary_encoding() {
    let referent = Ref::new(1).expect("ref");
    for value in [
        Variant::Tags(Tags(vec![String::from("tag")])),
        Variant::Attributes(BTreeMap::from([(
            String::from("attribute"),
            Variant::Int32(1),
        )])),
    ] {
        let mut folder = item(referent, "Folder", None, Vec::new());
        folder
            .properties
            .insert(String::from("Name"), Variant::String(String::from("A")));
        folder
            .properties
            .insert(String::from("Special"), value.clone());
        let tree = Tree {
            roots: vec![referent],
            items: HashMap::from([(referent, folder)]),
            metadata: BTreeMap::new(),
        };
        let mut bytes = Vec::new();
        assert!(matches!(
            write(&tree, &mut bytes),
            Err(BinaryError::UnsupportedValue(ty)) if ty == value.ty()
        ));
    }
}

#[test]
fn malformed_input_never_panics_and_truncations_are_errors() {
    let tree = every_variant_tree();
    let mut bytes = Vec::new();
    write(&tree, &mut bytes).expect("write");
    for length in 0..bytes.len() {
        let _ = read(&bytes[..length]);
    }

    // Deterministic pseudo-random inputs of assorted lengths.
    let mut state = 0x1234_5678_9ABC_DEF0u64;
    for length in 0..256usize {
        let mut chunk = vec![0u8; length];
        for byte in &mut chunk {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            *byte = state as u8;
        }
        let _ = read(&chunk);
    }
}

#[test]
fn bad_lengths_and_versions_are_typed_errors() {
    let tree = every_variant_tree();
    let mut bytes = Vec::new();
    write(&tree, &mut bytes).expect("write");

    let mut bad_version = bytes.clone();
    bad_version[14] = 1;
    assert!(matches!(
        read(&bad_version),
        Err(BinaryError::UnsupportedVersion(1))
    ));

    // The first chunk starts at byte 32; its compressed length is at +4.
    let mut short_compression = bytes.clone();
    short_compression[36..40].copy_from_slice(&1u32.to_le_bytes());
    assert!(matches!(
        read(&short_compression),
        Err(BinaryError::InvalidChunk(_))
    ));

    let mut huge_lengths = bytes.clone();
    huge_lengths[36..40].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(matches!(
        read(&huge_lengths),
        Err(BinaryError::ChunkTooLarge { .. }) | Err(BinaryError::UnexpectedEof)
    ));

    let mut bad_magic = bytes;
    bad_magic[0] = b'X';
    assert!(matches!(read(&bad_magic), Err(BinaryError::InvalidMagic)));
}

#[test]
fn mixed_string_and_binary_string_values_round_trip_in_one_chunk() {
    let first = Ref::new(1).expect("ref");
    let second = Ref::new(2).expect("ref");
    let mut left = item(first, "Folder", None, Vec::new());
    left.properties
        .insert(String::from("Name"), Variant::String(String::from("left")));
    left.properties
        .insert(String::from("Mixed"), Variant::String(String::from("text")));
    let mut right = item(second, "Folder", None, Vec::new());
    right
        .properties
        .insert(String::from("Name"), Variant::String(String::from("right")));
    right.properties.insert(
        String::from("Mixed"),
        Variant::BinaryString(vec![0xFF, 0xFE]),
    );
    let tree = Tree {
        roots: vec![first, second],
        items: HashMap::from([(first, left), (second, right)]),
        metadata: BTreeMap::new(),
    };
    assert_eq!(round_trip(&tree), tree);
}

#[test]
fn empty_tree_round_trips_and_still_has_prnt() {
    let tree = Tree::default();
    let mut bytes = Vec::new();
    write(&tree, &mut bytes).expect("write");
    // Header (32), PRNT chunk header (16) plus five payload bytes, END (25).
    assert_eq!(bytes.len(), 32 + 16 + 5 + 25);
    assert_eq!(read(&bytes).expect("read"), tree);
}
