//! Format-level tests: the vectors in `docs/spec/formats-xml.md`, malformed input and round trips.

use std::collections::BTreeMap;

use rbx_variant::{
    AssetContentMap, AssetContentMapEntry, BrickColor, Color3, Color3uint8, Content, ContentId,
    CustomPhysicalProperties, EnumValue, FontStyle, NetAssetRef, ProtectedString, SharedString,
    Variant, Vector2, Vector2int16, Vector3, Vector3int16,
};

use super::{
    PropertyType, PropertyTypes, XmlReadOptions, XmlReader, read, read_with_diagnostics, write,
};
use crate::{Item, Tree};

struct KnownTypes;

static KNOWN_TYPES: KnownTypes = KnownTypes;

impl PropertyTypes for KnownTypes {
    fn knows_class(&self, class: &str) -> bool {
        matches!(class, "Folder" | "Part" | "NumberValue" | "Script")
    }

    fn property_type(&self, class: &str, property: &str) -> Option<PropertyType> {
        match (class, property) {
            ("Folder", "Name")
            | ("Part", "Name")
            | ("NumberValue", "Name")
            | ("Script", "Name") => Some(PropertyType::String),
            ("Part", "Anchored") => Some(PropertyType::Bool),
            ("Part", "BrickColor") => Some(PropertyType::BrickColor),
            ("Part", "Material") | ("Part", "Shape") => Some(PropertyType::Enum),
            ("Part", "SourceAssetId") => Some(PropertyType::Int64),
            ("Part", "Transparency") => Some(PropertyType::Float32),
            ("NumberValue", "Value") => Some(PropertyType::Float64),
            ("Script", "Source") => Some(PropertyType::ProtectedString),
            _ => None,
        }
    }
}

fn read_known(xml: &str) -> Tree {
    XmlReader::new()
        .with_property_types(&KNOWN_TYPES)
        .read(xml)
        .unwrap()
}

fn item_by_name<'tree>(tree: &'tree Tree, name: &str) -> &'tree Item {
    tree.items
        .values()
        .find(|item| item.properties.get("Name") == Some(&Variant::String(name.to_owned())))
        .unwrap_or_else(|| panic!("no item named {name:?}"))
}

fn property<'tree>(item: &'tree Item, name: &str) -> &'tree Variant {
    item.properties
        .get(name)
        .unwrap_or_else(|| panic!("missing property {name:?}"))
}

fn document(body: &str) -> String {
    format!("<roblox version=\"4\">{body}</roblox>")
}

fn property_document(properties: &str) -> String {
    document(&format!(
        "<Item class=\"FormatProbe\" referent=\"RBX1\"><Properties>{properties}</Properties></Item>"
    ))
}

fn assert_fatal(xml: &str) {
    assert!(
        read(xml).is_err(),
        "expected the document to be rejected: {xml}"
    );
}

fn assert_fatal_properties(properties: &str) {
    let xml = property_document(properties);
    assert!(
        read(&xml).is_err(),
        "expected property content to be rejected: {properties}"
    );
}

const V1: &str = r#"<roblox version="4">
	<Meta name="ExplicitAutoJoints">true</Meta>
	<Item class="Folder" referent="RBX0000000000000000000000000000000A">
		<Properties>
			<string name="Name">Root</string>
		</Properties>
		<Item class="Part" referent="RBX0000000000000000000000000000000B">
			<Properties>
				<string name="Name">Brick</string>
				<bool name="Anchored">true</bool>
				<int name="BrickColor">194</int>
				<token name="Material">256</token>
				<token name="Shape">1</token>
				<int64 name="SourceAssetId">-1</int64>
				<float name="Transparency">0.5</float>
			</Properties>
		</Item>
	</Item>
	<Item class="NumberValue" referent="RBX0000000000000000000000000000000C">
		<Properties>
			<string name="Name">Answer</string>
			<double name="Value">-1.25e2</double>
		</Properties>
	</Item>
</roblox>"#;

const V2: &str = r#"<roblox version="4">
	<Item class="FormatProbe" referent="RBX2A">
		<Properties>
			<Vector2 name="V2"><X>1.5</X><Y>-2</Y></Vector2>
			<Vector3 name="V3"><X>INF</X><Y>-INF</Y><Z>NAN</Z></Vector3>
			<Vector2int16 name="V2i"><X>-32768</X><Y>32767</Y></Vector2int16>
			<Vector3int16 name="V3i"><X>1</X><Y>-2</Y><Z>3</Z></Vector3int16>
			<Color3 name="C3"><R>0.25</R><G>0.5</G><B>0.75</B></Color3>
			<Color3 name="C3Packed">16711680</Color3>
			<Color3uint8 name="C3u8">4281344016</Color3uint8>
			<UDim name="U"><S>0.5</S><O>-100</O></UDim>
			<UDim2 name="U2"><XS>0.5</XS><XO>-100</XO><YS>0.25</YS><YO>50</YO></UDim2>
			<Rect2D name="R"><min><X>1</X><Y>2</Y></min><max><X>3</X><Y>4</Y></max></Rect2D>
			<Ray name="Ray"><origin><X>1</X><Y>2</Y><Z>3</Z></origin><direction><X>0</X><Y>0</Y><Z>-1</Z></direction></Ray>
			<Axes name="A"><axes>5</axes></Axes>
			<Faces name="F"><faces>42</faces></Faces>
			<BrickColor name="B">194</BrickColor>
		</Properties>
	</Item>
</roblox>"#;

const V3: &str = r#"<roblox version="4">
	<Item class="FormatProbe" referent="RBX3A">
		<Properties>
			<CoordinateFrame name="Value">
				<X>1</X><Y>2</Y><Z>3</Z>
				<R00>1</R00><R01>0</R01><R02>0</R02>
				<R10>0</R10><R11>0</R11><R12>-1</R12>
				<R20>0</R20><R21>1</R21><R22>0</R22>
			</CoordinateFrame>
			<OptionalCoordinateFrame name="Empty"></OptionalCoordinateFrame>
			<OptionalCoordinateFrame name="Set">
				<CFrame>
					<X>-1</X><Y>-2</Y><Z>-3</Z>
					<R00>1</R00><R01>0</R01><R02>0</R02>
					<R10>0</R10><R11>1</R11><R12>0</R12>
					<R20>0</R20><R21>0</R21><R22>1</R22>
				</CFrame>
			</OptionalCoordinateFrame>
		</Properties>
	</Item>
</roblox>"#;

const V4: &str = r#"<roblox version="4">
	<Item class="FormatProbe" referent="RBX4A">
		<Properties>
			<string name="Name">Probe</string>
			<Content name="LegacyImage"><url>rbxasset://textures/face.png</url></Content>
			<Content name="EmptyLegacy"><null></null></Content>
			<Content name="TextureContent"><uri>rbxassetid://1234</uri></Content>
			<Content name="ObjectContent"><Ref>RBX4B</Ref></Content>
			<Ref name="Target">RBX4B</Ref>
			<Ref name="EmptyRef">null</Ref>
			<BinaryString name="Blob">AAEC/w==</BinaryString>
			<SharedString name="Shared">a2V5LTE=</SharedString>
			<NetAssetRef name="Net">a2V5LTE=</NetAssetRef>
		</Properties>
	</Item>
	<Item class="Script" referent="RBX4B">
		<Properties>
			<string name="Name">Hello</string>
			<ProtectedString name="Source"><![CDATA[print("hi")]]></ProtectedString>
		</Properties>
	</Item>
	<SharedStrings>
		<SharedString md5="a2V5LTE=">aGVsbG8=</SharedString>
	</SharedStrings>
</roblox>"#;

const V5: &str = r#"<roblox version="4">
	<Item class="FormatProbe" referent="RBX5A">
		<Properties>
			<NumberRange name="Range">5 10</NumberRange>
			<NumberSequence name="Numbers">0 1 0 0.5 2 0.25 1 3 0</NumberSequence>
			<ColorSequence name="Colors">0 1 0 0 0 1 0 0 1 0</ColorSequence>
			<Font name="Font">
				<Family><url>rbxasset://fonts/families/Arial.json</url></Family>
				<Weight>700</Weight>
				<Style>Italic</Style>
				<CachedFaceId><url>rbxasset://fonts/Arial-BoldItalic.ttf</url></CachedFaceId>
			</Font>
			<PhysicalProperties name="Physics">
				<CustomPhysics>true</CustomPhysics>
				<Density>1</Density>
				<Friction>2</Friction>
				<Elasticity>0.5</Elasticity>
				<FrictionWeight>0.25</FrictionWeight>
				<ElasticityWeight>1.5</ElasticityWeight>
			</PhysicalProperties>
			<UniqueId name="Uid">00112233445566778899aabbccddeeff</UniqueId>
			<SecurityCapabilities name="Caps">0</SecurityCapabilities>
			<AssetContentMap name="AssetMap">[{"key":"a","data":"AAEC"},{"key":"b","data":""}]</AssetContentMap>
		</Properties>
	</Item>
</roblox>"#;

const V6: &str = r#"<roblox version="4">
	<Item class="FormatProbe" referent="RBX6A">
		<Properties>
			<string name="Name">  A &amp; B &lt;C&gt; &#x1F600;  </string>
			<ProtectedString name="Source">line1
line2 &#9; tab</ProtectedString>
			<BinaryString name="Blob">
				AAEC
				/w==
			</BinaryString>
			<string name="Empty"></string>
		</Properties>
	</Item>
</roblox>"#;

const V7: &str = r#"<roblox version="4">
	<Item class="FormatProbe" referent="RBX7A">
		<Properties>
			<FutureType name="Mystery">opaque</FutureType>
			<BinaryString name="Blob"/>
			<string name="Name">Probe</string>
		</Properties>
	</Item>
</roblox>"#;

#[test]
fn v1_nesting_metadata_and_descriptor_typing() {
    let tree = read_known(V1);
    assert_eq!(
        tree.metadata.get("ExplicitAutoJoints").map(String::as_str),
        Some("true")
    );
    assert_eq!(tree.roots.len(), 2);
    let folder = &tree.items[&tree.roots[0]];
    let number_value = &tree.items[&tree.roots[1]];
    assert_eq!(folder.class, "Folder");
    assert_eq!(number_value.class, "NumberValue");
    assert_eq!(
        property(folder, "Name"),
        &Variant::String("Root".to_owned())
    );
    assert_eq!(folder.children.len(), 1);
    let part = &tree.items[&folder.children[0]];
    assert_eq!(part.class, "Part");
    assert_eq!(part.parent, Some(folder.referent));
    assert_eq!(property(part, "Name"), &Variant::String("Brick".to_owned()));
    assert_eq!(property(part, "Anchored"), &Variant::Bool(true));
    assert_eq!(
        property(part, "BrickColor"),
        &Variant::BrickColor(BrickColor::from_number(194))
    );
    assert_eq!(property(part, "Material"), &Variant::Enum(EnumValue(256)));
    assert_eq!(property(part, "Shape"), &Variant::Enum(EnumValue(1)));
    assert_eq!(property(part, "SourceAssetId"), &Variant::Int64(-1));
    assert_eq!(property(part, "Transparency"), &Variant::Float32(0.5));
    assert_eq!(property(number_value, "Value"), &Variant::Float64(-125.0));
}

#[test]
fn v1_without_descriptors_decodes_by_tag() {
    let tree = read(V1).unwrap();
    let part = item_by_name(&tree, "Brick");
    // Without the descriptor the tag `int` can only mean an Int32.
    assert_eq!(property(part, "BrickColor"), &Variant::Int32(194));
}

#[test]
fn descriptors_override_tags_and_unknown_properties_are_skipped() {
    let xml = document(
        r#"<Item class="Part" referent="RBX1"><Properties>
            <string name="Name">P</string>
            <string name="Transparency">0.5</string>
            <int name="NotARealProperty">7</int>
        </Properties></Item>"#,
    );
    let (tree, diagnostics) = XmlReader::new()
        .with_property_types(&KNOWN_TYPES)
        .read_with_diagnostics(&xml)
        .unwrap();
    let part = tree.items.values().next().unwrap();
    assert_eq!(property(part, "Transparency"), &Variant::Float32(0.5));
    assert!(!part.properties.contains_key("NotARealProperty"));
    assert!(
        diagnostics
            .iter()
            .any(|entry| entry.message.contains("NotARealProperty")),
        "diagnostics: {diagnostics:?}"
    );

    let mismatched = document(
        r#"<Item class="Part" referent="RBX1"><Properties>
            <string name="Transparency">wide</string>
        </Properties></Item>"#,
    );
    assert!(
        XmlReader::new()
            .with_property_types(&KNOWN_TYPES)
            .read(mismatched)
            .is_err()
    );
}

#[test]
fn v2_geometric_and_packed_values() {
    let tree = read(V2).unwrap();
    let probe = tree.items.values().next().unwrap();
    assert_eq!(
        property(probe, "V2"),
        &Variant::Vector2(Vector2::new(1.5, -2.0))
    );
    match property(probe, "V3") {
        Variant::Vector3(value) => {
            assert_eq!(value.x, f32::INFINITY);
            assert_eq!(value.y, f32::NEG_INFINITY);
            assert!(value.z.is_nan());
        }
        other => panic!("expected Vector3, got {other:?}"),
    }
    assert_eq!(
        property(probe, "V2i"),
        &Variant::Vector2int16(Vector2int16::new(-32768, 32767))
    );
    assert_eq!(
        property(probe, "V3i"),
        &Variant::Vector3int16(Vector3int16::new(1, -2, 3))
    );
    assert_eq!(
        property(probe, "C3"),
        &Variant::Color3(Color3::new(0.25, 0.5, 0.75))
    );
    assert_eq!(
        property(probe, "C3Packed"),
        &Variant::Color3(Color3::new(1.0, 0.0, 0.0))
    );
    assert_eq!(
        property(probe, "C3u8"),
        &Variant::Color3uint8(Color3uint8 {
            r: 48,
            g: 32,
            b: 16
        })
    );
    assert_eq!(
        property(probe, "U"),
        &Variant::UDim(rbx_variant::UDim {
            scale: 0.5,
            offset: -100
        })
    );
    assert_eq!(
        property(probe, "U2"),
        &Variant::UDim2(rbx_variant::UDim2::new(0.5, -100.0, 0.25, 50.0))
    );
    match property(probe, "R") {
        Variant::Rect(value) => {
            assert_eq!(value.min(), Vector2::new(1.0, 2.0));
            assert_eq!(value.max(), Vector2::new(3.0, 4.0));
        }
        other => panic!("expected Rect, got {other:?}"),
    }
    match property(probe, "Ray") {
        Variant::Ray(value) => {
            assert_eq!(value.origin, Vector3::new(1.0, 2.0, 3.0));
            assert_eq!(value.direction, Vector3::new(0.0, 0.0, -1.0));
        }
        other => panic!("expected Ray, got {other:?}"),
    }
    match property(probe, "A") {
        Variant::Axes(value) => {
            assert!(value.x);
            assert!(!value.y);
            assert!(value.z);
        }
        other => panic!("expected Axes, got {other:?}"),
    }
    match property(probe, "F") {
        Variant::Faces(value) => {
            assert!(!value.right);
            assert!(value.top);
            assert!(!value.back);
            assert!(value.left);
            assert!(!value.bottom);
            assert!(value.front);
        }
        other => panic!("expected Faces, got {other:?}"),
    }
    assert_eq!(
        property(probe, "B"),
        &Variant::BrickColor(BrickColor::from_number(194))
    );
}

#[test]
fn v3_cframe_and_optional_cframe() {
    let tree = read(V3).unwrap();
    let probe = tree.items.values().next().unwrap();
    let Variant::CFrame(value) = property(probe, "Value") else {
        panic!("expected CFrame");
    };
    assert_eq!(
        value.get_components(),
        [1.0, 2.0, 3.0, 1.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 1.0, 0.0]
    );
    assert_eq!(value.right_vector(), Vector3::new(1.0, 0.0, 0.0));
    assert_eq!(value.up_vector(), Vector3::new(0.0, 0.0, 1.0));
    assert_eq!(value.look_vector(), Vector3::new(0.0, 1.0, 0.0));
    assert_eq!(property(probe, "Empty"), &Variant::OptionalCFrame(None));
    let Variant::OptionalCFrame(Some(value)) = property(probe, "Set") else {
        panic!("expected OptionalCFrame");
    };
    assert_eq!(
        value.get_components(),
        [
            -1.0, -2.0, -3.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0
        ]
    );
}

#[test]
fn v4_references_content_shared_strings_and_binary() {
    let tree = read(V4).unwrap();
    let probe = item_by_name(&tree, "Probe");
    let hello = item_by_name(&tree, "Hello");
    assert_eq!(
        property(probe, "LegacyImage"),
        &Variant::ContentId(ContentId("rbxasset://textures/face.png".to_owned()))
    );
    assert_eq!(
        property(probe, "EmptyLegacy"),
        &Variant::ContentId(ContentId(String::new()))
    );
    assert_eq!(
        property(probe, "TextureContent"),
        &Variant::Content(Content::Uri("rbxassetid://1234".to_owned()))
    );
    assert_eq!(
        property(probe, "ObjectContent"),
        &Variant::Content(Content::Object(hello.referent))
    );
    assert_eq!(
        property(probe, "Target"),
        &Variant::Ref(Some(hello.referent))
    );
    assert_eq!(property(probe, "EmptyRef"), &Variant::Ref(None));
    assert_eq!(
        property(probe, "Blob"),
        &Variant::BinaryString(vec![0, 1, 2, 0xFF])
    );
    assert_eq!(
        property(probe, "Shared"),
        &Variant::SharedString(SharedString::new(b"hello".to_vec()))
    );
    assert_eq!(
        property(probe, "Net"),
        &Variant::NetAssetRef(NetAssetRef(SharedString::new(b"hello".to_vec())))
    );
    assert_eq!(
        property(hello, "Source"),
        &Variant::ProtectedString(ProtectedString("print(\"hi\")".to_owned()))
    );
}

#[test]
fn v5_sequences_font_physics_unique_id_capabilities_and_asset_map() {
    let tree = read(V5).unwrap();
    let probe = tree.items.values().next().unwrap();
    match property(probe, "Range") {
        Variant::NumberRange(value) => {
            assert_eq!(value.min(), 5.0);
            assert_eq!(value.max(), 10.0);
        }
        other => panic!("expected NumberRange, got {other:?}"),
    }
    let Variant::NumberSequence(numbers) = property(probe, "Numbers") else {
        panic!("expected NumberSequence");
    };
    assert_eq!(numbers.keypoints().len(), 3);
    assert_eq!(numbers.keypoints()[0].time(), 0.0);
    assert_eq!(numbers.keypoints()[0].value(), 1.0);
    assert_eq!(numbers.keypoints()[1].time(), 0.5);
    assert_eq!(numbers.keypoints()[1].value(), 2.0);
    assert_eq!(numbers.keypoints()[1].envelope(), 0.25);
    assert_eq!(numbers.keypoints()[2].time(), 1.0);
    assert_eq!(numbers.keypoints()[2].value(), 3.0);
    let Variant::ColorSequence(colors) = property(probe, "Colors") else {
        panic!("expected ColorSequence");
    };
    assert_eq!(colors.keypoints().len(), 2);
    assert_eq!(colors.keypoints()[0].time(), 0.0);
    assert_eq!(colors.keypoints()[0].value(), Color3::new(1.0, 0.0, 0.0));
    assert_eq!(colors.keypoints()[1].time(), 1.0);
    assert_eq!(colors.keypoints()[1].value(), Color3::new(0.0, 0.0, 1.0));
    let Variant::Font(font) = property(probe, "Font") else {
        panic!("expected Font");
    };
    assert_eq!(font.family, "rbxasset://fonts/families/Arial.json");
    assert_eq!(font.weight, 700);
    assert_eq!(font.style, FontStyle::Italic);
    assert_eq!(
        font.cached_face_id.as_deref(),
        Some("rbxasset://fonts/Arial-BoldItalic.ttf")
    );
    let Variant::PhysicalProperties(Some(physics)) = property(probe, "Physics") else {
        panic!("expected custom PhysicalProperties");
    };
    assert_eq!(physics.density, 1.0);
    assert_eq!(physics.friction, 2.0);
    assert_eq!(physics.elasticity, 0.5);
    assert_eq!(physics.friction_weight, 0.25);
    assert_eq!(physics.elasticity_weight, 1.5);
    assert_eq!(physics.acoustic_absorption, 1.0);
    let Variant::UniqueId(unique_id) = property(probe, "Uid") else {
        panic!("expected UniqueId");
    };
    assert_eq!(
        unique_id.random,
        i64::from_be_bytes([0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77])
    );
    assert_eq!(unique_id.time, u32::from_be_bytes([0x88, 0x99, 0xAA, 0xBB]));
    assert_eq!(
        unique_id.index,
        u32::from_be_bytes([0xCC, 0xDD, 0xEE, 0xFF])
    );
    assert_eq!(
        property(probe, "Caps"),
        &Variant::SecurityCapabilities(rbx_variant::SecurityCapabilities(0))
    );
    let Variant::AssetContentMap(map) = property(probe, "AssetMap") else {
        panic!("expected AssetContentMap");
    };
    assert!(map.bundle_asset_id.is_none());
    assert_eq!(map.entries.len(), 2);
    assert_eq!(map.get("a"), Some(&[0, 1, 2][..]));
    assert_eq!(map.get("b"), Some(&[][..]));
}

#[test]
fn v6_escaping_whitespace_and_wrapped_base64() {
    let tree = read(V6).unwrap();
    let probe = tree.items.values().next().unwrap();
    assert_eq!(
        property(probe, "Name"),
        &Variant::String("  A & B <C> 😀  ".to_owned())
    );
    assert_eq!(
        property(probe, "Source"),
        &Variant::ProtectedString(ProtectedString("line1\nline2 \t tab".to_owned()))
    );
    assert_eq!(
        property(probe, "Blob"),
        &Variant::BinaryString(vec![0, 1, 2, 0xFF])
    );
    assert_eq!(property(probe, "Empty"), &Variant::String(String::new()));
}

#[test]
fn v7_forward_compatible_skipping_and_self_closing_tags() {
    let (tree, diagnostics) = read_with_diagnostics(V7).unwrap();
    let probe = tree.items.values().next().unwrap();
    assert_eq!(
        property(probe, "Name"),
        &Variant::String("Probe".to_owned())
    );
    assert_eq!(property(probe, "Blob"), &Variant::BinaryString(Vec::new()));
    assert!(!probe.properties.contains_key("Mystery"));
    assert!(
        diagnostics
            .iter()
            .any(|entry| entry.message.contains("FutureType") && entry.message.contains("Mystery")),
        "diagnostics: {diagnostics:?}"
    );
}

#[test]
fn empty_document_and_bom_and_declaration_are_accepted() {
    let tree = XmlReader::new()
        .read(b"\xEF\xBB\xBF<?xml version=\"1.0\" encoding=\"UTF-8\"?><roblox version=\"4\"></roblox>")
        .unwrap();
    assert!(tree.roots.is_empty());
    assert!(tree.items.is_empty());
    let tree = read("<roblox version=\"4\"/>").unwrap();
    assert!(tree.roots.is_empty());
}

#[test]
fn namespace_prefixes_are_ignored() {
    let xml = r#"<rbx:roblox xmlns:rbx="urn:test" version="4">
        <rbx:Item class="FormatProbe" referent="RBX1">
            <rbx:Properties>
                <rbx:string name="Name">Prefixed</rbx:string>
            </rbx:Properties>
        </rbx:Item>
    </rbx:roblox>"#;
    let tree = read(xml).unwrap();
    let probe = tree.items.values().next().unwrap();
    assert_eq!(
        property(probe, "Name"),
        &Variant::String("Prefixed".to_owned())
    );
}

#[test]
fn read_limits_are_enforced() {
    let nested = document(
        "<Item class=\"FormatProbe\" referent=\"RBX1\">\
         <Item class=\"FormatProbe\" referent=\"RBX2\">\
         <Item class=\"FormatProbe\" referent=\"RBX3\"></Item>\
         </Item></Item>",
    );
    let options = XmlReadOptions {
        max_depth: 2,
        ..XmlReadOptions::default()
    };
    assert!(
        XmlReader::new()
            .with_options(options)
            .read(&nested)
            .is_err()
    );

    let options = XmlReadOptions {
        max_elements: 1,
        ..XmlReadOptions::default()
    };
    assert!(
        XmlReader::new()
            .with_options(options)
            .read(&nested)
            .is_err()
    );
}

#[test]
fn non_utf8_input_is_rejected() {
    assert!(read(b"<roblox version=\"4\">\xFF</roblox>").is_err());
}

#[test]
fn malformed_input_table() {
    assert_fatal("<roblox version=\"3\"></roblox>");
    assert_fatal("<roblox></roblox>");
    assert_fatal("<NotRoblox version=\"4\"></NotRoblox>");
    assert_fatal(&document(
        "<Item class=\"Part\" referent=\"RBX1\"><Properties></Properties></Item>\
         <Item class=\"Part\" referent=\"RBX1\"><Properties></Properties></Item>",
    ));
    assert_fatal(&document(
        "<Item class=\"Part\" referent=\"null\"><Properties></Properties></Item>",
    ));
    assert_fatal_properties("<Ref name=\"X\">RBXmissing</Ref>");
    assert_fatal_properties("<BinaryString name=\"X\">%%%</BinaryString>");
    assert_fatal_properties("<SharedString name=\"X\">missing</SharedString>");
    assert_fatal_properties("<Content name=\"X\"><bogus/></Content>");
    assert_fatal_properties(
        "<OptionalCoordinateFrame name=\"X\"><CFrame>\
         <X>0</X><Y>0</Y><Z>0</Z>\
         <R00>1</R00><R01>0</R01><R02>0</R02>\
         <R10>0</R10><R11>1</R11><R12>0</R12>\
         <R20>0</R20><R21>0</R21><R22>1</R22>\
         </CFrame><CFrame></CFrame></OptionalCoordinateFrame>",
    );
    assert_fatal_properties("<int name=\"X\">1</int><int name=\"X\">2</int>");
    assert_fatal_properties("<Vector2 name=\"V\"><X>1</X></Vector2>");
    assert_fatal_properties("<int name=\"I\">2147483648</int>");
    assert_fatal_properties("<Vector2int16 name=\"V\"><X>40000</X><Y>0</Y></Vector2int16>");
    assert_fatal_properties("<Axes name=\"A\"><axes>8</axes></Axes>");
    assert_fatal_properties("<UniqueId name=\"U\">00</UniqueId>");
    assert_fatal(&document(
        "<Item class=\"Part\" referent=\"RBX1\"><Properties>\
         <Item class=\"Part\"/></Properties></Item>",
    ));
    assert_fatal(&document(
        "<Item class=\"Part\" referent=\"RBX1\"><Properties></Properties>\
         <Properties></Properties></Item>",
    ));
    assert_fatal_properties("<NumberSequence name=\"N\">0 1 0 1 2</NumberSequence>");
    assert_fatal_properties("<ColorSequence name=\"C\">0 1 0 0 0 1 0</ColorSequence>");
    assert_fatal_properties("<Font name=\"F\"><Weight>400</Weight><Style>Normal</Style></Font>");
    assert_fatal(&document(
        "<SharedStrings></SharedStrings><SharedStrings></SharedStrings>",
    ));
    assert_fatal(&document(
        "<Meta name=\"same\">1</Meta><Meta name=\"same\">2</Meta>",
    ));
    assert_fatal(&document("<Item referent=\"RBX1\"></Item>"));
    assert_fatal(&document(
        "<SharedStrings><SharedString md5=\"\">AA==</SharedString></SharedStrings>",
    ));
    assert_fatal(&document(
        "<SharedStrings><SharedString md5=\"k\">AA==</SharedString>\
         <SharedString md5=\"k\">AA==</SharedString></SharedStrings>",
    ));
    assert_fatal(&document(
        "<SharedStrings><SharedString md5=\"k\">%%%</SharedString></SharedStrings>",
    ));
    assert_fatal("<!DOCTYPE roblox><roblox version=\"4\"></roblox>");
    assert_fatal("<roblox version=\"4\"></roblox><roblox version=\"4\"></roblox>");
    assert_fatal("<roblox version=\"4\" version=\"4\"></roblox>");
    assert_fatal("<roblox version=\"4\">\u{1}</roblox>");
    assert_fatal_properties("<Content name=\"X\"><uri>a</uri><uri>b</uri></Content>");
    assert_fatal_properties(
        "<OptionalCoordinateFrame name=\"X\"><Bogus></Bogus></OptionalCoordinateFrame>",
    );
    assert_fatal_properties("<Content name=\"X\"></Content>");
    assert_fatal(&document("<Future>&bogus;</Future>"));
    assert_fatal(&document("<Future>&#x0;</Future>"));
}

#[test]
fn tolerated_input_table() {
    let tree = read(document(
        "<Item class=\"Part\" referent=\"RBX1\"><Properties></Properties></Item>",
    ))
    .unwrap();
    assert_eq!(tree.roots.len(), 1);
    assert!(tree.items[&tree.roots[0]].properties.is_empty());

    let tree = read(document(
        "<Item class=\"Part\"><Properties></Properties></Item>",
    ))
    .unwrap();
    assert_eq!(tree.roots.len(), 1);

    let (tree, diagnostics) =
        read_with_diagnostics(document("<Item class=\"Part\" referent=\"RBX1\"></Item>")).unwrap();
    assert!(tree.items[&tree.roots[0]].properties.is_empty());
    assert!(
        diagnostics
            .iter()
            .any(|entry| entry.message.contains("Properties")),
        "diagnostics: {diagnostics:?}"
    );

    let (tree, diagnostics) =
        read_with_diagnostics(property_document("<Future name=\"X\">whatever</Future>")).unwrap();
    assert!(!tree.items[&tree.roots[0]].properties.contains_key("X"));
    assert!(
        diagnostics
            .iter()
            .any(|entry| entry.message.contains("Future")),
        "diagnostics: {diagnostics:?}"
    );

    let (tree, diagnostics) =
        read_with_diagnostics(property_document("<Ref name=\"Parent\">RBX1</Ref>")).unwrap();
    assert!(!tree.items[&tree.roots[0]].properties.contains_key("Parent"));
    assert!(
        diagnostics
            .iter()
            .any(|entry| entry.message.contains("Parent")),
        "diagnostics: {diagnostics:?}"
    );
}

#[test]
fn additional_accepted_property_shapes() {
    let xml = property_document(
        r#"<Color3uint8 name="C"><R>1</R><G>2</G><B>255</B></Color3uint8>
        <Content name="Binary"><binary>AAAA</binary></Content>
        <Content name="Hash"><hash>deadbeef</hash></Content>
        <ContentId name="LegacyBinary"><binary>junk</binary></ContentId>
        <Ref name="EmptyRef"></Ref>"#,
    );
    let (tree, diagnostics) = read_with_diagnostics(&xml).unwrap();
    let probe = tree.items.values().next().unwrap();
    assert_eq!(
        property(probe, "C"),
        &Variant::Color3uint8(Color3uint8 { r: 1, g: 2, b: 255 })
    );
    assert_eq!(
        property(probe, "Binary"),
        &Variant::ContentId(ContentId(String::new()))
    );
    assert_eq!(
        property(probe, "Hash"),
        &Variant::ContentId(ContentId(String::new()))
    );
    assert_eq!(
        property(probe, "LegacyBinary"),
        &Variant::ContentId(ContentId(String::new()))
    );
    assert_eq!(property(probe, "EmptyRef"), &Variant::Ref(None));
    assert!(
        diagnostics
            .iter()
            .any(|entry| entry.message.contains("empty reference")),
        "diagnostics: {diagnostics:?}"
    );
}

#[test]
fn unknown_attributes_are_ignored() {
    let tree = read(document(
        "<Item class=\"Part\" referent=\"RBX1\" mystery=\"x\">\
         <Properties><int name=\"X\" other=\"y\">1</int></Properties></Item>",
    ))
    .unwrap();
    assert_eq!(
        tree.items[&tree.roots[0]].properties.get("X"),
        Some(&Variant::Int32(1))
    );
}

#[test]
fn sibling_order_is_not_significant() {
    let xml = document(
        r#"<SharedStrings><SharedString md5="k">aGVsbG8=</SharedString></SharedStrings>
        <Item class="FormatProbe" referent="RBX1">
            <Item class="FormatProbe" referent="RBX2">
                <Properties><string name="Name">Child</string></Properties>
            </Item>
            <Properties>
                <string name="Name">Parent</string>
                <SharedString name="Shared">k</SharedString>
            </Properties>
        </Item>"#,
    );
    let tree = read(&xml).unwrap();
    assert_eq!(tree.roots.len(), 1);
    let parent = &tree.items[&tree.roots[0]];
    assert_eq!(
        property(parent, "Name"),
        &Variant::String("Parent".to_owned())
    );
    assert_eq!(
        property(parent, "Shared"),
        &Variant::SharedString(SharedString::new(b"hello".to_vec()))
    );
    assert_eq!(parent.children.len(), 1);
    let child = &tree.items[&parent.children[0]];
    assert_eq!(child.parent, Some(parent.referent));
}

#[test]
fn physical_properties_without_custom_physics_ignore_numbers() {
    let xml = property_document(
        r#"<PhysicalProperties name="P">
            <CustomPhysics>false</CustomPhysics>
            <Density>not a number</Density>
        </PhysicalProperties>"#,
    );
    let tree = read(&xml).unwrap();
    let probe = tree.items.values().next().unwrap();
    assert_eq!(property(probe, "P"), &Variant::PhysicalProperties(None));
}

#[test]
fn font_cached_face_is_optional() {
    let xml = property_document(
        r#"<Font name="F">
            <Family><uri>rbxasset://fonts/families/Arial.json</uri></Family>
            <Weight>400</Weight>
            <Style>Normal</Style>
        </Font>"#,
    );
    let tree = read(&xml).unwrap();
    let probe = tree.items.values().next().unwrap();
    let Variant::Font(font) = property(probe, "F") else {
        panic!("expected Font");
    };
    assert_eq!(font.family, "rbxasset://fonts/families/Arial.json");
    assert_eq!(font.weight, 400);
    assert_eq!(font.style, FontStyle::Normal);
    assert_eq!(font.cached_face_id, None);
}

#[test]
fn writer_uses_canonical_tags() {
    let mut bytes = Vec::new();
    write(&read(V2).unwrap(), &mut bytes).unwrap();
    let written = String::from_utf8(bytes).unwrap();
    assert!(written.contains("<Rect2D name=\"R\">"));
    assert!(written.contains("<Color3uint8 name=\"C3u8\">4281344016</Color3uint8>"));

    let mut bytes = Vec::new();
    write(&read(V3).unwrap(), &mut bytes).unwrap();
    let written = String::from_utf8(bytes).unwrap();
    assert!(written.contains("<CoordinateFrame name=\"Value\">"));
    assert!(written.contains("<OptionalCoordinateFrame name=\"Empty\">"));
    assert!(!written.contains("<CFrame name=\"Value\""));

    let mut bytes = Vec::new();
    write(&read_known(V1), &mut bytes).unwrap();
    let written = String::from_utf8(bytes).unwrap();
    assert!(written.contains("<int name=\"BrickColor\">194</int>"));
    assert!(written.contains("<token name=\"Material\">256</token>"));
    assert!(!written.contains("<BrickColor"));
}

#[test]
fn rounds_trip_every_vector() {
    round_trip_with(V1, Some(&KNOWN_TYPES));
    round_trip_v2();
    round_trip_with(V3, None);
    round_trip_with(V4, Some(&KNOWN_TYPES));
    round_trip_with(V5, None);
    round_trip_with(V6, None);
    round_trip_with(V7, None);
}

fn round_trip_v2() {
    let tree = read(V2).unwrap();
    let mut bytes = Vec::new();
    write(&tree, &mut bytes).unwrap();
    let written = std::str::from_utf8(&bytes).unwrap();
    let reread = read(written).unwrap();
    let left = tree.items.values().next().unwrap();
    let right = reread.items.values().next().unwrap();
    assert_eq!(left.properties.len(), right.properties.len());
    for (name, left_value) in &left.properties {
        if name == "B" {
            // Canonical output writes BrickColor under the `int` tag; without a descriptor a
            // fallback reader can only read it back as Int32. This is the documented wire form.
            assert_eq!(right.properties.get(name), Some(&Variant::Int32(194)));
            continue;
        }
        assert!(
            same_variant(left_value, &right.properties[name]),
            "property {name:?}: {left_value:?} != {:?}",
            right.properties[name]
        );
    }
}

fn round_trip_with(xml: &str, property_types: Option<&dyn PropertyTypes>) {
    let read_one = |input: &str| match property_types {
        Some(property_types) => XmlReader::new()
            .with_property_types(property_types)
            .read(input),
        None => XmlReader::new().read(input),
    };
    let tree = read_one(xml).unwrap();
    let mut bytes = Vec::new();
    write(&tree, &mut bytes).unwrap();
    let written = std::str::from_utf8(&bytes).unwrap();
    assert!(
        written.starts_with("<roblox"),
        "writer must start with <roblox: {written}"
    );
    assert!(written.ends_with('\n'), "writer must end with a newline");
    assert!(
        !written.contains("/>"),
        "writer must not emit self-closing tags"
    );
    let reread = read_one(written).unwrap();
    assert_tree_eq(&tree, &reread);
}

fn assert_tree_eq(left: &Tree, right: &Tree) {
    assert_eq!(left.roots, right.roots);
    assert_eq!(left.metadata, right.metadata);
    assert_eq!(left.items.len(), right.items.len());
    for (reference, left_item) in &left.items {
        let right_item = right
            .items
            .get(reference)
            .unwrap_or_else(|| panic!("missing item {}", reference.get()));
        assert_eq!(left_item.class, right_item.class);
        assert_eq!(left_item.children, right_item.children);
        assert_eq!(left_item.parent, right_item.parent);
        assert_eq!(left_item.properties.len(), right_item.properties.len());
        for (name, left_value) in &left_item.properties {
            let right_value = right_item
                .properties
                .get(name)
                .unwrap_or_else(|| panic!("missing property {name:?}"));
            assert!(
                same_variant(left_value, right_value),
                "property {name:?}: {left_value:?} != {right_value:?}"
            );
        }
    }
}

fn same_variant(left: &Variant, right: &Variant) -> bool {
    match (left, right) {
        (Variant::Float32(left), Variant::Float32(right)) => {
            (left.is_nan() && right.is_nan()) || left == right
        }
        (Variant::Float64(left), Variant::Float64(right)) => {
            (left.is_nan() && right.is_nan()) || left == right
        }
        (Variant::Vector2(left), Variant::Vector2(right)) => {
            same_f32(left.x, right.x) && same_f32(left.y, right.y)
        }
        (Variant::Vector3(left), Variant::Vector3(right)) => {
            same_f32(left.x, right.x) && same_f32(left.y, right.y) && same_f32(left.z, right.z)
        }
        (Variant::Color3(left), Variant::Color3(right)) => {
            same_f32(left.r, right.r) && same_f32(left.g, right.g) && same_f32(left.b, right.b)
        }
        (Variant::CFrame(left), Variant::CFrame(right)) => left
            .get_components()
            .into_iter()
            .zip(right.get_components())
            .all(|(left, right)| same_f32(left, right)),
        _ => left == right,
    }
}

fn same_f32(left: f32, right: f32) -> bool {
    (left.is_nan() && right.is_nan()) || left == right
}

#[test]
fn deterministic_output_sorts_metadata_and_properties() {
    let mut tree = Tree::default();
    let reference = rbx_variant::Ref::new(7).unwrap();
    let mut properties = BTreeMap::new();
    properties.insert("Name".to_owned(), Variant::String("Probe".to_owned()));
    properties.insert("Zed".to_owned(), Variant::Int32(2));
    properties.insert("Alpha".to_owned(), Variant::Int32(1));
    tree.items.insert(
        reference,
        Item {
            referent: reference,
            class: "FormatProbe".to_owned(),
            properties,
            children: Vec::new(),
            parent: None,
        },
    );
    tree.roots.push(reference);
    tree.metadata.insert("b".to_owned(), "2".to_owned());
    tree.metadata.insert("a".to_owned(), "1".to_owned());
    let mut bytes = Vec::new();
    write(&tree, &mut bytes).unwrap();
    let written = String::from_utf8(bytes).unwrap();
    let alpha = written.find("name=\"Alpha\"").unwrap();
    let zed = written.find("name=\"Zed\"").unwrap();
    assert!(alpha < zed);
    let meta_a = written.find("<Meta name=\"a\">").unwrap();
    let meta_b = written.find("<Meta name=\"b\">").unwrap();
    assert!(meta_a < meta_b);
}

#[test]
fn writer_rejects_inconsistent_trees_and_unsupported_values() {
    let mut tree = Tree::default();
    let missing = rbx_variant::Ref::new(1).unwrap();
    tree.roots.push(missing);
    let mut bytes = Vec::new();
    assert!(write(&tree, &mut bytes).is_err());

    let reference = rbx_variant::Ref::new(2).unwrap();
    let mut properties = BTreeMap::new();
    properties.insert(
        "Bad".to_owned(),
        Variant::String("control \u{1} character".to_owned()),
    );
    tree.items.insert(
        reference,
        Item {
            referent: reference,
            class: "FormatProbe".to_owned(),
            properties,
            children: Vec::new(),
            parent: None,
        },
    );
    tree.roots = vec![reference];
    bytes.clear();
    assert!(write(&tree, &mut bytes).is_err());
}

#[test]
fn carriage_returns_and_cdata_terminators_round_trip() {
    let reference = rbx_variant::Ref::new(1).unwrap();
    let mut properties = BTreeMap::new();
    properties.insert("Name".to_owned(), Variant::String("a\rb".to_owned()));
    properties.insert(
        "Source".to_owned(),
        Variant::ProtectedString(ProtectedString("x]]>y\r\nz".to_owned())),
    );
    let mut tree = Tree::default();
    tree.items.insert(
        reference,
        Item {
            referent: reference,
            class: "Script".to_owned(),
            properties,
            children: Vec::new(),
            parent: None,
        },
    );
    tree.roots.push(reference);
    let mut bytes = Vec::new();
    write(&tree, &mut bytes).unwrap();
    let written = String::from_utf8(bytes).unwrap();
    assert!(written.contains("a&#13;b"));
    let reread = read(&written).unwrap();
    let item = reread.items.values().next().unwrap();
    assert_eq!(property(item, "Name"), &Variant::String("a\rb".to_owned()));
    assert_eq!(
        property(item, "Source"),
        &Variant::ProtectedString(ProtectedString("x]]>y\r\nz".to_owned()))
    );
}

#[test]
fn acoustic_absorption_round_trips_when_it_differs_from_the_default() {
    let reference = rbx_variant::Ref::new(1).unwrap();
    let mut properties = BTreeMap::new();
    properties.insert("Name".to_owned(), Variant::String("Probe".to_owned()));
    properties.insert(
        "Physics".to_owned(),
        Variant::PhysicalProperties(Some(CustomPhysicalProperties {
            density: 1.0,
            friction: 2.0,
            elasticity: 0.5,
            friction_weight: 0.25,
            elasticity_weight: 1.5,
            acoustic_absorption: 0.25,
        })),
    );
    let mut tree = Tree::default();
    tree.items.insert(
        reference,
        Item {
            referent: reference,
            class: "FormatProbe".to_owned(),
            properties,
            children: Vec::new(),
            parent: None,
        },
    );
    tree.roots.push(reference);
    let mut bytes = Vec::new();
    write(&tree, &mut bytes).unwrap();
    let written = String::from_utf8(bytes).unwrap();
    assert!(written.contains("<AcousticAbsorption>0.25</AcousticAbsorption>"));
    let reread = read(&written).unwrap();
    assert_eq!(
        property(reread.items.values().next().unwrap(), "Physics"),
        tree.items[&reference].properties.get("Physics").unwrap()
    );
}

#[test]
fn writer_refuses_values_the_xml_form_cannot_carry() {
    let reference = rbx_variant::Ref::new(1).unwrap();
    let mut bundle = AssetContentMap {
        bundle_asset_id: Some("123".to_owned()),
        entries: vec![AssetContentMapEntry {
            key: "a".to_owned(),
            data: vec![0],
        }],
    };
    let mut properties = BTreeMap::new();
    properties.insert("Name".to_owned(), Variant::String("Probe".to_owned()));
    properties.insert("Map".to_owned(), Variant::AssetContentMap(bundle.clone()));
    let mut tree = Tree::default();
    tree.items.insert(
        reference,
        Item {
            referent: reference,
            class: "FormatProbe".to_owned(),
            properties,
            children: Vec::new(),
            parent: None,
        },
    );
    tree.roots.push(reference);
    let mut bytes = Vec::new();
    assert!(matches!(
        write(&tree, &mut bytes),
        Err(crate::xml::XmlError::UnsupportedValue { .. })
    ));

    bundle.bundle_asset_id = None;
    tree.items
        .get_mut(&reference)
        .unwrap()
        .properties
        .insert("Map".to_owned(), Variant::AssetContentMap(bundle));
    bytes.clear();
    write(&tree, &mut bytes).unwrap();
    let reread = read(&bytes).unwrap();
    assert_eq!(
        property(reread.items.values().next().unwrap(), "Map"),
        tree.items[&reference].properties.get("Map").unwrap()
    );
}

#[test]
fn writer_emits_shared_strings_once() {
    let shared = Variant::SharedString(SharedString::new(b"same".to_vec()));
    let mut tree = Tree::default();
    for (index, name) in ["A", "B"].into_iter().enumerate() {
        let reference = rbx_variant::Ref::new(index as u64 + 1).unwrap();
        let mut properties = BTreeMap::new();
        properties.insert("Name".to_owned(), Variant::String(name.to_owned()));
        properties.insert("Blob".to_owned(), shared.clone());
        tree.items.insert(
            reference,
            Item {
                referent: reference,
                class: "FormatProbe".to_owned(),
                properties,
                children: Vec::new(),
                parent: None,
            },
        );
        tree.roots.push(reference);
    }
    let mut bytes = Vec::new();
    write(&tree, &mut bytes).unwrap();
    let written = String::from_utf8(bytes).unwrap();
    assert_eq!(written.matches("<SharedString md5=").count(), 1);
    assert_eq!(written.matches(">c2FtZQ==<").count(), 1);
    assert_eq!(written.matches(">ss0<").count(), 2);
}
