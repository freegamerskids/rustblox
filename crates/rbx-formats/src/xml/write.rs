//! Version 4 XML writer.

use std::collections::{HashMap, HashSet};
use std::io::Write;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use quick_xml::Writer;
use quick_xml::events::{BytesCData, BytesEnd, BytesStart, BytesText, Event};
use rbx_variant::{
    AssetContentMap, CFrame, ColorSequence, Content, ContentId, FontStyle, NumberRange,
    NumberSequence, UDim, UDim2, UniqueId, Vector2, Vector3,
};

use super::{XmlError, is_xml_character};
use crate::{Item, Tree};
use rbx_variant::Ref;

/// Deepest item nesting the writer accepts.
const MAX_WRITE_DEPTH: usize = 1024;

/// Writes one document.
pub(crate) fn write_document(tree: &Tree, output: &mut impl Write) -> Result<(), XmlError> {
    let exported = collect_exported(tree)?;
    let mut shared = SharedStrings::default();
    let mut writer = Writer::new_with_indent(output, b'\t', 1);

    start(&mut writer, "roblox", &[("version", "4")])?;
    for (name, value) in &tree.metadata {
        validate_xml(name, "Meta name")?;
        validate_xml(value, "Meta value")?;
        start(&mut writer, "Meta", &[("name", name)])?;
        text(&mut writer, value)?;
        end(&mut writer, "Meta")?;
    }
    for value in ["null", "nil"] {
        start(&mut writer, "External", &[])?;
        text(&mut writer, value)?;
        end(&mut writer, "External")?;
    }
    for reference in &tree.roots {
        write_item(&mut writer, tree, &exported, &mut shared, *reference, 0)?;
    }
    write_shared_strings(&mut writer, &shared)?;
    end(&mut writer, "roblox")?;

    writer.get_mut().write_all(b"\n")?;
    writer.get_mut().flush()?;
    Ok(())
}

fn collect_exported(tree: &Tree) -> Result<HashSet<Ref>, XmlError> {
    let mut exported = HashSet::new();
    let mut stack: Vec<Ref> = tree.roots.iter().rev().copied().collect();
    while let Some(reference) = stack.pop() {
        let item = tree
            .items
            .get(&reference)
            .ok_or_else(|| XmlError::InvalidTree {
                message: format!("root or child reference {} names no item", reference.get()),
            })?;
        if !exported.insert(reference) {
            return Err(XmlError::InvalidTree {
                message: format!("item {} is reachable more than once", reference.get()),
            });
        }
        stack.extend(item.children.iter().rev().copied());
    }
    Ok(exported)
}

fn write_item<'tree, W: Write>(
    writer: &mut Writer<W>,
    tree: &'tree Tree,
    exported: &HashSet<Ref>,
    shared: &mut SharedStrings<'tree>,
    reference: Ref,
    depth: usize,
) -> Result<(), XmlError> {
    if depth > MAX_WRITE_DEPTH {
        return Err(XmlError::InvalidTree {
            message: format!("item nesting is deeper than {MAX_WRITE_DEPTH}"),
        });
    }
    let item: &'tree Item = tree
        .items
        .get(&reference)
        .ok_or_else(|| XmlError::InvalidTree {
            message: format!("root or child reference {} names no item", reference.get()),
        })?;
    validate_xml(&item.class, "Item class")?;
    let referent = referent_for(reference);
    start(
        writer,
        "Item",
        &[("class", &item.class), ("referent", &referent)],
    )?;
    start(writer, "Properties", &[])?;
    for (name, value) in &item.properties {
        if name == "Parent" {
            continue;
        }
        validate_xml(name, "property name")?;
        write_property(writer, shared, exported, name, value)?;
    }
    end(writer, "Properties")?;
    for child in &item.children {
        write_item(writer, tree, exported, shared, *child, depth + 1)?;
    }
    end(writer, "Item")
}

fn write_property<'tree, W: Write>(
    writer: &mut Writer<W>,
    shared: &mut SharedStrings<'tree>,
    exported: &HashSet<Ref>,
    name: &str,
    value: &'tree rbx_variant::Variant,
) -> Result<(), XmlError> {
    use rbx_variant::Variant;
    // `Tags` is declared as a `SharedString` property by reflection, but the
    // XML wire form is the opaque NUL-delimited blob, not a shared-string key.
    if name == "Tags"
        && let Variant::SharedString(bytes) = value
    {
        return write_leaf(
            writer,
            "BinaryString",
            name,
            &STANDARD.encode(bytes.as_bytes()),
        );
    }
    match value {
        Variant::Bool(value) => {
            write_leaf(writer, "bool", name, if *value { "true" } else { "false" })
        }
        Variant::Int32(value) => write_leaf(writer, "int", name, &value.to_string()),
        Variant::Int64(value) => write_leaf(writer, "int64", name, &value.to_string()),
        Variant::Float32(value) => write_leaf(writer, "float", name, &format_f32(*value)),
        Variant::Float64(value) => write_leaf(writer, "double", name, &format_f64(*value)),
        Variant::String(value) => {
            validate_xml(value, name)?;
            write_leaf(writer, "string", name, value)
        }
        Variant::ProtectedString(value) => {
            validate_xml(&value.0, name)?;
            start(writer, "ProtectedString", &[("name", name)])?;
            protected_text(writer, &value.0)?;
            end(writer, "ProtectedString")
        }
        Variant::BinaryString(value) => {
            write_leaf(writer, "BinaryString", name, &STANDARD.encode(value))
        }
        Variant::SharedString(value) => {
            let index = shared.intern(value.as_bytes());
            let key = shared_key(index);
            write_leaf(writer, "SharedString", name, &key)
        }
        Variant::NetAssetRef(value) => {
            let index = shared.intern(value.0.as_bytes());
            let key = shared_key(index);
            write_leaf(writer, "NetAssetRef", name, &key)
        }
        Variant::AssetContentMap(value) => write_asset_content_map(writer, name, value),
        Variant::Ref(target) => {
            let referent = match target {
                Some(target) if exported.contains(target) => referent_for(*target),
                _ => "null".to_owned(),
            };
            write_leaf(writer, "Ref", name, &referent)
        }
        Variant::Content(value) => write_content(writer, name, value, exported),
        Variant::ContentId(value) => write_content_id(writer, name, value),
        Variant::Axes(value) => {
            let bits = i32::from(value.x) | (i32::from(value.y) << 1) | (i32::from(value.z) << 2);
            start(writer, "Axes", &[("name", name)])?;
            write_leaf_component(writer, "axes", &bits.to_string())?;
            end(writer, "Axes")
        }
        Variant::Faces(value) => {
            let bits = i32::from(value.right)
                | (i32::from(value.top) << 1)
                | (i32::from(value.back) << 2)
                | (i32::from(value.left) << 3)
                | (i32::from(value.bottom) << 4)
                | (i32::from(value.front) << 5);
            start(writer, "Faces", &[("name", name)])?;
            write_leaf_component(writer, "faces", &bits.to_string())?;
            end(writer, "Faces")
        }
        Variant::BrickColor(value) => write_leaf(writer, "int", name, &value.number.to_string()),
        Variant::CFrame(value) => {
            start(writer, "CoordinateFrame", &[("name", name)])?;
            write_cframe_components(writer, *value)?;
            end(writer, "CoordinateFrame")
        }
        Variant::OptionalCFrame(value) => {
            start(writer, "OptionalCoordinateFrame", &[("name", name)])?;
            if let Some(value) = value {
                start(writer, "CFrame", &[])?;
                write_cframe_components(writer, *value)?;
                end(writer, "CFrame")?;
            }
            end(writer, "OptionalCoordinateFrame")
        }
        Variant::Color3(value) => {
            start(writer, "Color3", &[("name", name)])?;
            write_leaf_component(writer, "R", &format_f32(value.r))?;
            write_leaf_component(writer, "G", &format_f32(value.g))?;
            write_leaf_component(writer, "B", &format_f32(value.b))?;
            end(writer, "Color3")
        }
        Variant::Color3uint8(value) => {
            let packed = 0xFF00_0000_u32
                | (u32::from(value.r) << 16)
                | (u32::from(value.g) << 8)
                | u32::from(value.b);
            write_leaf(writer, "Color3uint8", name, &packed.to_string())
        }
        Variant::ColorSequence(value) => write_color_sequence(writer, name, value),
        Variant::NumberSequence(value) => write_number_sequence(writer, name, value),
        Variant::NumberRange(value) => write_number_range(writer, name, *value),
        Variant::Enum(value) => write_leaf(writer, "token", name, &value.0.to_string()),
        Variant::Font(value) => write_font(writer, name, value),
        Variant::PhysicalProperties(value) => write_physical_properties(writer, name, *value),
        Variant::Ray(value) => {
            start(writer, "Ray", &[("name", name)])?;
            write_vector3_element(writer, "origin", value.origin)?;
            write_vector3_element(writer, "direction", value.direction)?;
            end(writer, "Ray")
        }
        Variant::Rect(value) => {
            start(writer, "Rect2D", &[("name", name)])?;
            write_vector2_element(writer, "min", value.min())?;
            write_vector2_element(writer, "max", value.max())?;
            end(writer, "Rect2D")
        }
        Variant::Region3(_) | Variant::Region3int16(_) => Err(XmlError::UnsupportedValue {
            property: name.to_owned(),
            detail: "the XML format has no documented encoding for this type".to_owned(),
        }),
        Variant::UDim(value) => write_udim(writer, name, *value),
        Variant::UDim2(value) => write_udim2(writer, name, *value),
        Variant::UniqueId(value) => write_leaf(writer, "UniqueId", name, &unique_id_text(*value)),
        Variant::Vector2(value) => {
            start(writer, "Vector2", &[("name", name)])?;
            write_vector2_components(writer, *value)?;
            end(writer, "Vector2")
        }
        Variant::Vector2int16(value) => {
            start(writer, "Vector2int16", &[("name", name)])?;
            write_leaf_component(writer, "X", &value.x.to_string())?;
            write_leaf_component(writer, "Y", &value.y.to_string())?;
            end(writer, "Vector2int16")
        }
        Variant::Vector3(value) => {
            start(writer, "Vector3", &[("name", name)])?;
            write_vector3_components(writer, *value)?;
            end(writer, "Vector3")
        }
        Variant::Vector3int16(value) => {
            start(writer, "Vector3int16", &[("name", name)])?;
            write_leaf_component(writer, "X", &value.x.to_string())?;
            write_leaf_component(writer, "Y", &value.y.to_string())?;
            write_leaf_component(writer, "Z", &value.z.to_string())?;
            end(writer, "Vector3int16")
        }
        Variant::SecurityCapabilities(value) => {
            write_leaf(writer, "SecurityCapabilities", name, &value.0.to_string())
        }
        Variant::Tags(_) => Err(XmlError::UnsupportedValue {
            property: name.to_owned(),
            detail: "collection-service tags are a binary string blob in XML".to_owned(),
        }),
        Variant::Attributes(_) => Err(XmlError::UnsupportedValue {
            property: name.to_owned(),
            detail: "attributes are an opaque binary blob in XML".to_owned(),
        }),
        _ => Err(XmlError::UnsupportedValue {
            property: name.to_owned(),
            detail: "this value type has no XML encoding".to_owned(),
        }),
    }
}

fn write_content<W: Write>(
    writer: &mut Writer<W>,
    name: &str,
    value: &Content,
    exported: &HashSet<Ref>,
) -> Result<(), XmlError> {
    start(writer, "Content", &[("name", name)])?;
    match value {
        Content::None => empty_element(writer, "null")?,
        Content::Uri(uri) => {
            validate_xml(uri, name)?;
            start(writer, "uri", &[])?;
            text(writer, uri)?;
            end(writer, "uri")?;
        }
        Content::Object(target) => {
            if exported.contains(target) {
                let referent = referent_for(*target);
                start(writer, "Ref", &[])?;
                text(writer, &referent)?;
                end(writer, "Ref")?;
            } else {
                empty_element(writer, "null")?;
            }
        }
    }
    end(writer, "Content")
}

fn write_content_id<W: Write>(
    writer: &mut Writer<W>,
    name: &str,
    value: &ContentId,
) -> Result<(), XmlError> {
    start(writer, "ContentId", &[("name", name)])?;
    if value.0.is_empty() {
        empty_element(writer, "null")?;
    } else {
        validate_xml(&value.0, name)?;
        start(writer, "url", &[])?;
        text(writer, &value.0)?;
        end(writer, "url")?;
    }
    end(writer, "ContentId")
}

fn write_font<W: Write>(
    writer: &mut Writer<W>,
    name: &str,
    value: &rbx_variant::Font,
) -> Result<(), XmlError> {
    start(writer, "Font", &[("name", name)])?;
    start(writer, "Family", &[])?;
    if value.family.is_empty() {
        empty_element(writer, "null")?;
    } else {
        validate_xml(&value.family, name)?;
        start(writer, "url", &[])?;
        text(writer, &value.family)?;
        end(writer, "url")?;
    }
    end(writer, "Family")?;
    write_leaf_component(writer, "Weight", &value.weight.to_string())?;
    write_leaf_component(
        writer,
        "Style",
        match value.style {
            FontStyle::Normal => "Normal",
            FontStyle::Italic => "Italic",
        },
    )?;
    if let Some(cached) = &value.cached_face_id {
        validate_xml(cached, name)?;
        start(writer, "CachedFaceId", &[])?;
        start(writer, "url", &[])?;
        text(writer, cached)?;
        end(writer, "url")?;
        end(writer, "CachedFaceId")?;
    }
    end(writer, "Font")
}

fn write_physical_properties<W: Write>(
    writer: &mut Writer<W>,
    name: &str,
    value: Option<rbx_variant::CustomPhysicalProperties>,
) -> Result<(), XmlError> {
    start(writer, "PhysicalProperties", &[("name", name)])?;
    match value {
        None => write_leaf_component(writer, "CustomPhysics", "false")?,
        Some(value) => {
            write_leaf_component(writer, "CustomPhysics", "true")?;
            write_leaf_component(writer, "Density", &format_f32(value.density))?;
            write_leaf_component(writer, "Friction", &format_f32(value.friction))?;
            write_leaf_component(writer, "Elasticity", &format_f32(value.elasticity))?;
            write_leaf_component(writer, "FrictionWeight", &format_f32(value.friction_weight))?;
            write_leaf_component(
                writer,
                "ElasticityWeight",
                &format_f32(value.elasticity_weight),
            )?;
            // The field is optional; an omitted value reads as 1.0, so only
            // a non-default value needs a child.
            if value.acoustic_absorption != 1.0 {
                write_leaf_component(
                    writer,
                    "AcousticAbsorption",
                    &format_f32(value.acoustic_absorption),
                )?;
            }
        }
    }
    end(writer, "PhysicalProperties")
}

fn write_udim<W: Write>(writer: &mut Writer<W>, name: &str, value: UDim) -> Result<(), XmlError> {
    start(writer, "UDim", &[("name", name)])?;
    write_leaf_component(writer, "S", &format_f32(value.scale))?;
    write_leaf_component(writer, "O", &value.offset.to_string())?;
    end(writer, "UDim")
}

fn write_udim2<W: Write>(writer: &mut Writer<W>, name: &str, value: UDim2) -> Result<(), XmlError> {
    start(writer, "UDim2", &[("name", name)])?;
    write_leaf_component(writer, "XS", &format_f32(value.x.scale))?;
    write_leaf_component(writer, "XO", &value.x.offset.to_string())?;
    write_leaf_component(writer, "YS", &format_f32(value.y.scale))?;
    write_leaf_component(writer, "YO", &value.y.offset.to_string())?;
    end(writer, "UDim2")
}

fn write_number_range<W: Write>(
    writer: &mut Writer<W>,
    name: &str,
    value: NumberRange,
) -> Result<(), XmlError> {
    let text = format!("{} {}", format_f32(value.min()), format_f32(value.max()));
    write_leaf(writer, "NumberRange", name, &text)
}

fn write_number_sequence<W: Write>(
    writer: &mut Writer<W>,
    name: &str,
    value: &NumberSequence,
) -> Result<(), XmlError> {
    let mut text = String::new();
    for (index, keypoint) in value.keypoints().iter().enumerate() {
        if index != 0 {
            text.push(' ');
        }
        text.push_str(&format_f32(keypoint.time()));
        text.push(' ');
        text.push_str(&format_f32(keypoint.value()));
        text.push(' ');
        text.push_str(&format_f32(keypoint.envelope()));
    }
    write_leaf(writer, "NumberSequence", name, &text)
}

fn write_color_sequence<W: Write>(
    writer: &mut Writer<W>,
    name: &str,
    value: &ColorSequence,
) -> Result<(), XmlError> {
    let mut text = String::new();
    for (index, keypoint) in value.keypoints().iter().enumerate() {
        if index != 0 {
            text.push(' ');
        }
        text.push_str(&format_f32(keypoint.time()));
        text.push(' ');
        text.push_str(&format_f32(keypoint.value().r));
        text.push(' ');
        text.push_str(&format_f32(keypoint.value().g));
        text.push(' ');
        text.push_str(&format_f32(keypoint.value().b));
        text.push_str(" 0");
    }
    write_leaf(writer, "ColorSequence", name, &text)
}

fn write_asset_content_map<W: Write>(
    writer: &mut Writer<W>,
    name: &str,
    map: &AssetContentMap,
) -> Result<(), XmlError> {
    if map.bundle_asset_id.is_some() {
        return Err(XmlError::UnsupportedValue {
            property: name.to_owned(),
            detail: "the XML form cannot represent a bundle asset id".to_owned(),
        });
    }
    let mut entries = Vec::with_capacity(map.entries.len());
    for entry in &map.entries {
        let mut object = serde_json::Map::new();
        object.insert(
            "key".to_owned(),
            serde_json::Value::String(entry.key.clone()),
        );
        object.insert(
            "data".to_owned(),
            serde_json::Value::String(STANDARD.encode(&entry.data)),
        );
        entries.push(serde_json::Value::Object(object));
    }
    let text = serde_json::to_string(&serde_json::Value::Array(entries)).map_err(|error| {
        XmlError::UnsupportedValue {
            property: name.to_owned(),
            detail: error.to_string(),
        }
    })?;
    write_leaf(writer, "AssetContentMap", name, &text)
}

fn write_vector2_element<W: Write>(
    writer: &mut Writer<W>,
    tag: &str,
    value: Vector2,
) -> Result<(), XmlError> {
    start(writer, tag, &[])?;
    write_vector2_components(writer, value)?;
    end(writer, tag)
}

fn write_vector3_element<W: Write>(
    writer: &mut Writer<W>,
    tag: &str,
    value: Vector3,
) -> Result<(), XmlError> {
    start(writer, tag, &[])?;
    write_vector3_components(writer, value)?;
    end(writer, tag)
}

fn write_vector2_components<W: Write>(
    writer: &mut Writer<W>,
    value: Vector2,
) -> Result<(), XmlError> {
    write_leaf_component(writer, "X", &format_f32(value.x))?;
    write_leaf_component(writer, "Y", &format_f32(value.y))
}

fn write_vector3_components<W: Write>(
    writer: &mut Writer<W>,
    value: Vector3,
) -> Result<(), XmlError> {
    write_leaf_component(writer, "X", &format_f32(value.x))?;
    write_leaf_component(writer, "Y", &format_f32(value.y))?;
    write_leaf_component(writer, "Z", &format_f32(value.z))
}

fn write_cframe_components<W: Write>(
    writer: &mut Writer<W>,
    value: CFrame,
) -> Result<(), XmlError> {
    const NAMES: [&str; 12] = [
        "X", "Y", "Z", "R00", "R01", "R02", "R10", "R11", "R12", "R20", "R21", "R22",
    ];
    for (name, component) in NAMES.into_iter().zip(value.get_components()) {
        write_leaf_component(writer, name, &format_f32(component))?;
    }
    Ok(())
}

fn write_leaf<W: Write>(
    writer: &mut Writer<W>,
    tag: &str,
    name: &str,
    value: &str,
) -> Result<(), XmlError> {
    start(writer, tag, &[("name", name)])?;
    text(writer, value)?;
    end(writer, tag)
}

fn write_leaf_component<W: Write>(
    writer: &mut Writer<W>,
    tag: &str,
    value: &str,
) -> Result<(), XmlError> {
    start(writer, tag, &[])?;
    text(writer, value)?;
    end(writer, tag)
}

fn empty_element<W: Write>(writer: &mut Writer<W>, tag: &str) -> Result<(), XmlError> {
    start(writer, tag, &[])?;
    text(writer, "")?;
    end(writer, tag)
}

fn start<W: Write>(
    writer: &mut Writer<W>,
    name: &str,
    attributes: &[(&str, &str)],
) -> Result<(), XmlError> {
    let mut element = BytesStart::new(name);
    for (key, value) in attributes {
        validate_xml(value, key)?;
        let escaped = escape_attribute(value);
        element.push_attribute((*key, escaped.as_ref()));
    }
    writer.write_event(Event::Start(element))?;
    Ok(())
}

fn end<W: Write>(writer: &mut Writer<W>, name: &str) -> Result<(), XmlError> {
    writer.write_event(Event::End(BytesEnd::new(name)))?;
    Ok(())
}

fn text<W: Write>(writer: &mut Writer<W>, value: &str) -> Result<(), XmlError> {
    validate_xml(value, "text")?;
    writer.write_event(Event::Text(BytesText::new(value)))?;
    Ok(())
}

fn protected_text<W: Write>(writer: &mut Writer<W>, value: &str) -> Result<(), XmlError> {
    if value.contains('\r') || value.contains("]]>") {
        writer.write_event(Event::Text(BytesText::new(value)))?;
    } else {
        writer.write_event(Event::CData(BytesCData::new(value)))?;
    }
    Ok(())
}

fn write_shared_strings<W: Write>(
    writer: &mut Writer<W>,
    shared: &SharedStrings<'_>,
) -> Result<(), XmlError> {
    if shared.values.is_empty() {
        return Ok(());
    }
    start(writer, "SharedStrings", &[])?;
    for (index, value) in shared.values.iter().enumerate() {
        let key = shared_key(index);
        start(writer, "SharedString", &[("md5", &key)])?;
        text(writer, &STANDARD.encode(value))?;
        end(writer, "SharedString")?;
    }
    end(writer, "SharedStrings")
}

fn shared_key(index: usize) -> String {
    format!("ss{index}")
}

fn referent_for(reference: Ref) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut referent = String::with_capacity(35);
    referent.push_str("RBX");
    for byte in reference.get().to_be_bytes() {
        referent.push(HEX[usize::from(byte >> 4)] as char);
        referent.push(HEX[usize::from(byte & 0x0F)] as char);
    }
    referent
}

fn unique_id_text(value: UniqueId) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut bytes = [0_u8; 16];
    bytes[0..8].copy_from_slice(&value.random.to_be_bytes());
    bytes[8..12].copy_from_slice(&value.time.to_be_bytes());
    bytes[12..16].copy_from_slice(&value.index.to_be_bytes());
    let mut text = String::with_capacity(32);
    for byte in bytes {
        text.push(HEX[usize::from(byte >> 4)] as char);
        text.push(HEX[usize::from(byte & 0x0F)] as char);
    }
    text
}

fn format_f32(value: f32) -> String {
    if value.is_nan() {
        "NAN".to_owned()
    } else if value == f32::INFINITY {
        "INF".to_owned()
    } else if value == f32::NEG_INFINITY {
        "-INF".to_owned()
    } else {
        value.to_string()
    }
}

fn format_f64(value: f64) -> String {
    if value.is_nan() {
        "NAN".to_owned()
    } else if value == f64::INFINITY {
        "INF".to_owned()
    } else if value == f64::NEG_INFINITY {
        "-INF".to_owned()
    } else {
        value.to_string()
    }
}

fn validate_xml(value: &str, context: &str) -> Result<(), XmlError> {
    if let Some(character) = value
        .chars()
        .find(|character| !is_xml_character(*character))
    {
        return Err(XmlError::UnrepresentableCharacter {
            context: context.to_owned(),
            character,
        });
    }
    Ok(())
}

fn escape_attribute(value: &str) -> std::borrow::Cow<'_, str> {
    if !value.bytes().any(|byte| {
        matches!(
            byte,
            b'&' | b'<' | b'>' | b'"' | b'\'' | b'\r' | b'\n' | b'\t'
        )
    }) {
        return std::borrow::Cow::Borrowed(value);
    }
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            '\r' => escaped.push_str("&#13;"),
            '\n' => escaped.push_str("&#10;"),
            '\t' => escaped.push_str("&#9;"),
            other => escaped.push(other),
        }
    }
    std::borrow::Cow::Owned(escaped)
}

#[derive(Default)]
struct SharedStrings<'tree> {
    values: Vec<&'tree [u8]>,
    index: HashMap<&'tree [u8], usize>,
}

impl<'tree> SharedStrings<'tree> {
    fn intern(&mut self, value: &'tree [u8]) -> usize {
        if let Some(index) = self.index.get(value) {
            return *index;
        }
        let index = self.values.len();
        self.values.push(value);
        self.index.insert(value, index);
        index
    }
}
