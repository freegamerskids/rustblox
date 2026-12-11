//! Encoding of a `PROP` chunk's value section.

use std::collections::HashMap;

use rbx_variant::{
    AssetContentMap, Axes, BrickColor, CFrame, Color3, Color3uint8, ColorSequence, Content,
    EnumValue, Faces, Font, FontStyle, NumberRange, NumberSequence, Ray, Rect,
    SecurityCapabilities, SharedString, UDim, UDim2, UniqueId, Variant, Vector2, Vector2int16,
    Vector3, Vector3int16,
};

use super::super::error::BinaryError;
use super::super::transform::{
    write_f32_stream, write_interleaved, write_referents, write_u32_stream, write_u64_stream,
    zigzag_i32, zigzag_i64,
};
use super::{binary_referent, string_of, types};

/// Encodes `slots.len()` values of type `type_id`.
///
/// A `None` slot is a value the instance does not carry; the writer
/// substitutes the type's zero value, which is what the format requires for a
/// class-wide property.
pub(crate) fn encode_values(
    type_id: u8,
    slots: &[Option<&Variant>],
    shared_strings: &HashMap<SharedString, u32>,
    out: &mut Vec<u8>,
) -> Result<(), BinaryError> {
    match type_id {
        types::STRING => {
            for slot in slots {
                let bytes = match slot {
                    None => &[][..],
                    Some(Variant::BinaryString(bytes)) => bytes.as_slice(),
                    Some(value) => string_of(value)
                        .ok_or(BinaryError::InvalidProperty("expected a string value"))?
                        .as_bytes(),
                };
                write_len_prefixed(out, bytes);
            }
        }
        types::BYTECODE => {
            for slot in slots {
                let bytes = match slot {
                    None => &[][..],
                    Some(Variant::BinaryString(bytes)) => bytes.as_slice(),
                    Some(_) => {
                        return Err(BinaryError::InvalidProperty(
                            "expected a BinaryString value",
                        ));
                    }
                };
                write_len_prefixed(out, bytes);
            }
        }
        types::BOOL => {
            for slot in slots {
                out.push(u8::from(bool_at(*slot)?));
            }
        }
        types::INT32 => {
            let values = collect(slots, int32_at)?;
            write_i32_stream(out, &values);
        }
        types::FLOAT32 => {
            let values = collect(slots, f32_at)?;
            write_f32_stream(out, &values);
        }
        types::FLOAT64 => {
            for slot in slots {
                out.extend_from_slice(&f64_at(*slot)?.to_le_bytes());
            }
        }
        types::UDIM => {
            let values = collect(slots, udim_at)?;
            write_f32_stream(
                out,
                &values.iter().map(|value| value.scale).collect::<Vec<_>>(),
            );
            write_i32_stream(
                out,
                &values.iter().map(|value| value.offset).collect::<Vec<_>>(),
            );
        }
        types::UDIM2 => {
            let values = collect(slots, udim2_at)?;
            write_f32_stream(
                out,
                &values.iter().map(|value| value.x.scale).collect::<Vec<_>>(),
            );
            write_f32_stream(
                out,
                &values.iter().map(|value| value.y.scale).collect::<Vec<_>>(),
            );
            write_i32_stream(
                out,
                &values
                    .iter()
                    .map(|value| value.x.offset)
                    .collect::<Vec<_>>(),
            );
            write_i32_stream(
                out,
                &values
                    .iter()
                    .map(|value| value.y.offset)
                    .collect::<Vec<_>>(),
            );
        }
        types::RAY => {
            let values = collect(slots, ray_at)?;
            for ray in values {
                for component in [
                    ray.origin.x,
                    ray.origin.y,
                    ray.origin.z,
                    ray.direction.x,
                    ray.direction.y,
                    ray.direction.z,
                ] {
                    out.extend_from_slice(&component.to_le_bytes());
                }
            }
        }
        types::FACES => {
            for slot in slots {
                out.push(faces_byte(faces_at(*slot)?));
            }
        }
        types::AXES => {
            for slot in slots {
                out.push(axes_byte(axes_at(*slot)?));
            }
        }
        types::BRICK_COLOR => {
            let values = collect(slots, brick_color_at)?;
            let numbers: Vec<u32> = values.iter().map(|color| u32::from(color.number)).collect();
            write_u32_stream(out, &numbers);
        }
        types::COLOR3 => {
            let values = collect(slots, color3_at)?;
            write_f32_stream(out, &values.iter().map(|value| value.r).collect::<Vec<_>>());
            write_f32_stream(out, &values.iter().map(|value| value.g).collect::<Vec<_>>());
            write_f32_stream(out, &values.iter().map(|value| value.b).collect::<Vec<_>>());
        }
        types::VECTOR2 => {
            let values = collect(slots, vector2_at)?;
            write_f32_stream(out, &values.iter().map(|value| value.x).collect::<Vec<_>>());
            write_f32_stream(out, &values.iter().map(|value| value.y).collect::<Vec<_>>());
        }
        types::VECTOR3 => {
            let values = collect(slots, vector3_at)?;
            write_f32_stream(out, &values.iter().map(|value| value.x).collect::<Vec<_>>());
            write_f32_stream(out, &values.iter().map(|value| value.y).collect::<Vec<_>>());
            write_f32_stream(out, &values.iter().map(|value| value.z).collect::<Vec<_>>());
        }
        types::VECTOR2INT16 => {
            for slot in slots {
                let value = vector2int16_at(*slot)?;
                out.extend_from_slice(&value.x.to_le_bytes());
                out.extend_from_slice(&value.y.to_le_bytes());
            }
        }
        types::CFRAME => {
            let values = collect(slots, cframe_at)?;
            write_cframes(out, &values);
        }
        types::ENUM => {
            let values = collect(slots, enum_at)?;
            let raw: Vec<u32> = values.iter().map(|value| value.0).collect();
            write_u32_stream(out, &raw);
        }
        types::REFERENT => {
            let values = collect(slots, ref_at)?;
            let raw: Vec<i32> = values
                .into_iter()
                .map(binary_referent)
                .collect::<Result<_, _>>()?;
            write_referents(out, &raw);
        }
        types::VECTOR3INT16 => {
            for slot in slots {
                let value = vector3int16_at(*slot)?;
                out.extend_from_slice(&value.x.to_le_bytes());
                out.extend_from_slice(&value.y.to_le_bytes());
                out.extend_from_slice(&value.z.to_le_bytes());
            }
        }
        types::NUMBER_SEQUENCE => {
            let default = NumberSequence::constant(0.0);
            for slot in slots {
                let sequence = match slot {
                    None => &default,
                    Some(Variant::NumberSequence(sequence)) => sequence,
                    Some(_) => {
                        return Err(BinaryError::InvalidProperty(
                            "expected a NumberSequence value",
                        ));
                    }
                };
                out.extend_from_slice(&(sequence.keypoints().len() as u32).to_le_bytes());
                for keypoint in sequence.keypoints() {
                    out.extend_from_slice(&keypoint.time().to_le_bytes());
                    out.extend_from_slice(&keypoint.value().to_le_bytes());
                    out.extend_from_slice(&keypoint.envelope().to_le_bytes());
                }
            }
        }
        types::COLOR_SEQUENCE => {
            let default = ColorSequence::constant(Color3::new(0.0, 0.0, 0.0))
                .map_err(|_| BinaryError::InvalidProperty("invalid default ColorSequence"))?;
            for slot in slots {
                let sequence = match slot {
                    None => &default,
                    Some(Variant::ColorSequence(sequence)) => sequence,
                    Some(_) => {
                        return Err(BinaryError::InvalidProperty(
                            "expected a ColorSequence value",
                        ));
                    }
                };
                out.extend_from_slice(&(sequence.keypoints().len() as u32).to_le_bytes());
                for keypoint in sequence.keypoints() {
                    let color = keypoint.value();
                    out.extend_from_slice(&keypoint.time().to_le_bytes());
                    out.extend_from_slice(&color.r.to_le_bytes());
                    out.extend_from_slice(&color.g.to_le_bytes());
                    out.extend_from_slice(&color.b.to_le_bytes());
                    out.extend_from_slice(&0.0f32.to_le_bytes());
                }
            }
        }
        types::NUMBER_RANGE => {
            let default = NumberRange::new(0.0);
            for slot in slots {
                let range = match slot {
                    None => &default,
                    Some(Variant::NumberRange(range)) => range,
                    Some(_) => {
                        return Err(BinaryError::InvalidProperty("expected a NumberRange value"));
                    }
                };
                out.extend_from_slice(&range.min().to_le_bytes());
                out.extend_from_slice(&range.max().to_le_bytes());
            }
        }
        types::RECT => {
            let values = collect(slots, rect_at)?;
            write_f32_stream(
                out,
                &values.iter().map(|value| value.min().x).collect::<Vec<_>>(),
            );
            write_f32_stream(
                out,
                &values.iter().map(|value| value.min().y).collect::<Vec<_>>(),
            );
            write_f32_stream(
                out,
                &values.iter().map(|value| value.max().x).collect::<Vec<_>>(),
            );
            write_f32_stream(
                out,
                &values.iter().map(|value| value.max().y).collect::<Vec<_>>(),
            );
        }
        types::PHYSICAL_PROPERTIES => {
            for slot in slots {
                match slot {
                    None | Some(Variant::PhysicalProperties(None)) => out.push(0),
                    Some(Variant::PhysicalProperties(Some(properties))) => {
                        // Bit 1 marks the optional acoustic absorption. It is
                        // only present when the value differs from the 1.0
                        // default that a clear bit means.
                        let has_acoustic = properties.acoustic_absorption != 1.0;
                        out.push(if has_acoustic { 0x03 } else { 0x01 });
                        for component in [
                            properties.density,
                            properties.friction,
                            properties.elasticity,
                            properties.friction_weight,
                            properties.elasticity_weight,
                        ] {
                            out.extend_from_slice(&component.to_le_bytes());
                        }
                        if has_acoustic {
                            out.extend_from_slice(&properties.acoustic_absorption.to_le_bytes());
                        }
                    }
                    Some(_) => {
                        return Err(BinaryError::InvalidProperty(
                            "expected a PhysicalProperties value",
                        ));
                    }
                }
            }
        }
        types::COLOR3UINT8 => {
            let values = collect(slots, color3uint8_at)?;
            for value in &values {
                out.push(value.r);
            }
            for value in &values {
                out.push(value.g);
            }
            for value in &values {
                out.push(value.b);
            }
        }
        types::INT64 => {
            let values = collect(slots, int64_at)?;
            write_i64_stream(out, &values);
        }
        types::SHARED_STRING => {
            let empty = SharedString::new(Vec::new());
            let indices: Vec<u32> = slots
                .iter()
                .map(|slot| {
                    let string = match slot {
                        None => &empty,
                        Some(Variant::SharedString(string)) => string,
                        Some(Variant::NetAssetRef(string)) => &string.0,
                        Some(_) => {
                            return Err(BinaryError::InvalidProperty(
                                "expected a SharedString or NetAssetRef value",
                            ));
                        }
                    };
                    shared_strings
                        .get(string)
                        .copied()
                        .ok_or(BinaryError::InvalidProperty(
                            "shared string is absent from the SSTR pool",
                        ))
                })
                .collect::<Result<_, _>>()?;
            write_u32_stream(out, &indices);
        }
        types::OPTIONAL => {
            let mut frames = Vec::new();
            let mut presence = Vec::new();
            for slot in slots {
                match slot {
                    None | Some(Variant::OptionalCFrame(None)) => {
                        frames.push(CFrame::IDENTITY);
                        presence.push(0);
                    }
                    Some(Variant::OptionalCFrame(Some(frame))) => {
                        frames.push(*frame);
                        presence.push(1);
                    }
                    Some(_) => {
                        return Err(BinaryError::InvalidProperty(
                            "expected an OptionalCFrame value",
                        ));
                    }
                }
            }
            out.push(types::CFRAME);
            write_cframes(out, &frames);
            out.push(types::BOOL);
            out.extend_from_slice(&presence);
        }
        types::UNIQUE_ID => {
            let values = collect(slots, unique_id_at)?;
            let mut records = Vec::with_capacity(values.len());
            for id in &values {
                let mut record = [0u8; 16];
                record[0..4].copy_from_slice(&id.index.to_be_bytes());
                record[4..8].copy_from_slice(&id.time.to_be_bytes());
                record[8..16].copy_from_slice(&zigzag_i64(id.random).to_be_bytes());
                records.push(record);
            }
            write_interleaved(out, records.len(), 16, |value, column| {
                records[value][column]
            });
        }
        types::FONT => {
            let default = Font::default();
            for slot in slots {
                let font = match slot {
                    None => &default,
                    Some(Variant::Font(font)) => font,
                    Some(_) => {
                        return Err(BinaryError::InvalidProperty("expected a Font value"));
                    }
                };
                write_len_prefixed(out, font.family.as_bytes());
                out.extend_from_slice(&font.weight.to_le_bytes());
                out.push(match font.style {
                    FontStyle::Normal => 0,
                    FontStyle::Italic => 1,
                });
                write_len_prefixed(out, font.cached_face_id.as_deref().unwrap_or("").as_bytes());
            }
        }
        types::SECURITY_CAPABILITIES => {
            let values = collect(slots, security_capabilities_at)?;
            let raw: Vec<u64> = values
                .iter()
                .map(|capabilities| zigzag_i64(capabilities.0 as i64))
                .collect();
            write_u64_stream(out, &raw);
        }
        types::CONTENT => {
            let default = Content::None;
            let mut source_types = Vec::with_capacity(slots.len());
            let mut uris: Vec<&str> = Vec::new();
            let mut object_referents: Vec<i32> = Vec::new();
            for slot in slots {
                let content = match slot {
                    None => &default,
                    Some(Variant::Content(content)) => content,
                    Some(_) => {
                        return Err(BinaryError::InvalidProperty("expected a Content value"));
                    }
                };
                match content {
                    Content::None => source_types.push(0),
                    Content::Uri(uri) => {
                        source_types.push(1);
                        uris.push(uri);
                    }
                    Content::Object(referent) => {
                        source_types.push(2);
                        object_referents.push(binary_referent(Some(*referent))?);
                    }
                }
            }
            write_i32_stream(out, &source_types);
            out.extend_from_slice(&(uris.len() as u32).to_le_bytes());
            for uri in uris {
                write_len_prefixed(out, uri.as_bytes());
            }
            out.extend_from_slice(&(object_referents.len() as u32).to_le_bytes());
            write_referents(out, &object_referents);
            out.extend_from_slice(&0u32.to_le_bytes());
        }
        types::ASSET_CONTENT_MAP => {
            let default = AssetContentMap::default();
            for slot in slots {
                let map = match slot {
                    None => &default,
                    Some(Variant::AssetContentMap(map)) => map,
                    Some(_) => {
                        return Err(BinaryError::InvalidProperty(
                            "expected an AssetContentMap value",
                        ));
                    }
                };
                encode_asset_content_map(out, map)?;
            }
        }
        types::CFRAME_QUAT => {
            return Err(BinaryError::InvalidProperty(
                "this property type has no tree representation",
            ));
        }
        _ => {
            return Err(BinaryError::InvalidProperty(
                "unknown property type cannot be written",
            ));
        }
    }
    Ok(())
}

fn encode_asset_content_map(out: &mut Vec<u8>, map: &AssetContentMap) -> Result<(), BinaryError> {
    let has_bundle = map.bundle_asset_id.is_some();
    // An empty map is flags `02` followed by a zero count. A bundle id is
    // written alone when there are no inline entries; both flags are legal
    // when the value carries both forms of content.
    let has_entries = !map.entries.is_empty() || !has_bundle;
    let mut flags = 0u8;
    if has_bundle {
        flags |= 0x01;
    }
    if has_entries {
        flags |= 0x02;
    }
    out.push(flags);
    if let Some(bundle) = &map.bundle_asset_id {
        write_len_prefixed(out, bundle.as_bytes());
    }
    if has_entries {
        let count = i64::try_from(map.entries.len())
            .map_err(|_| BinaryError::InvalidProperty("too many AssetContentMap entries"))?;
        out.extend_from_slice(&count.to_le_bytes());
        for entry in &map.entries {
            write_len_prefixed(out, entry.key.as_bytes());
            write_len_prefixed(out, &entry.data);
        }
    }
    Ok(())
}

fn write_len_prefixed(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(bytes);
}

fn write_i32_stream(out: &mut Vec<u8>, values: &[i32]) {
    let transformed: Vec<u32> = values.iter().copied().map(zigzag_i32).collect();
    write_u32_stream(out, &transformed);
}

fn write_i64_stream(out: &mut Vec<u8>, values: &[i64]) {
    let transformed: Vec<u64> = values.iter().copied().map(zigzag_i64).collect();
    write_u64_stream(out, &transformed);
}

fn write_cframes(out: &mut Vec<u8>, frames: &[CFrame]) {
    for frame in frames {
        out.push(0);
        let components = frame.get_components();
        for component in &components[3..12] {
            out.extend_from_slice(&component.to_le_bytes());
        }
    }
    write_f32_stream(
        out,
        &frames.iter().map(|frame| frame.x()).collect::<Vec<_>>(),
    );
    write_f32_stream(
        out,
        &frames.iter().map(|frame| frame.y()).collect::<Vec<_>>(),
    );
    write_f32_stream(
        out,
        &frames.iter().map(|frame| frame.z()).collect::<Vec<_>>(),
    );
}

fn collect<T>(
    slots: &[Option<&Variant>],
    read: impl Fn(Option<&Variant>) -> Result<T, BinaryError>,
) -> Result<Vec<T>, BinaryError> {
    slots.iter().map(|slot| read(*slot)).collect()
}

fn bool_at(slot: Option<&Variant>) -> Result<bool, BinaryError> {
    match slot {
        None => Ok(false),
        Some(Variant::Bool(value)) => Ok(*value),
        Some(_) => Err(BinaryError::InvalidProperty("expected a Bool value")),
    }
}

fn int32_at(slot: Option<&Variant>) -> Result<i32, BinaryError> {
    match slot {
        None => Ok(0),
        Some(Variant::Int32(value)) => Ok(*value),
        Some(_) => Err(BinaryError::InvalidProperty("expected an Int32 value")),
    }
}

fn int64_at(slot: Option<&Variant>) -> Result<i64, BinaryError> {
    match slot {
        None => Ok(0),
        Some(Variant::Int64(value)) => Ok(*value),
        Some(_) => Err(BinaryError::InvalidProperty("expected an Int64 value")),
    }
}

fn f32_at(slot: Option<&Variant>) -> Result<f32, BinaryError> {
    match slot {
        None => Ok(0.0),
        Some(Variant::Float32(value)) => Ok(*value),
        Some(_) => Err(BinaryError::InvalidProperty("expected a Float32 value")),
    }
}

fn f64_at(slot: Option<&Variant>) -> Result<f64, BinaryError> {
    match slot {
        None => Ok(0.0),
        Some(Variant::Float64(value)) => Ok(*value),
        Some(_) => Err(BinaryError::InvalidProperty("expected a Float64 value")),
    }
}

fn udim_at(slot: Option<&Variant>) -> Result<UDim, BinaryError> {
    match slot {
        None => Ok(UDim {
            scale: 0.0,
            offset: 0,
        }),
        Some(Variant::UDim(value)) => Ok(*value),
        Some(_) => Err(BinaryError::InvalidProperty("expected a UDim value")),
    }
}

fn udim2_at(slot: Option<&Variant>) -> Result<UDim2, BinaryError> {
    match slot {
        None => Ok(UDim2 {
            x: UDim {
                scale: 0.0,
                offset: 0,
            },
            y: UDim {
                scale: 0.0,
                offset: 0,
            },
        }),
        Some(Variant::UDim2(value)) => Ok(*value),
        Some(_) => Err(BinaryError::InvalidProperty("expected a UDim2 value")),
    }
}

fn ray_at(slot: Option<&Variant>) -> Result<Ray, BinaryError> {
    match slot {
        None => Ok(Ray::default()),
        Some(Variant::Ray(value)) => Ok(*value),
        Some(_) => Err(BinaryError::InvalidProperty("expected a Ray value")),
    }
}

fn faces_at(slot: Option<&Variant>) -> Result<Faces, BinaryError> {
    match slot {
        None => Ok(Faces::default()),
        Some(Variant::Faces(value)) => Ok(*value),
        Some(_) => Err(BinaryError::InvalidProperty("expected a Faces value")),
    }
}

fn faces_byte(faces: Faces) -> u8 {
    u8::from(faces.right)
        | (u8::from(faces.top) << 1)
        | (u8::from(faces.back) << 2)
        | (u8::from(faces.left) << 3)
        | (u8::from(faces.bottom) << 4)
        | (u8::from(faces.front) << 5)
}

fn axes_at(slot: Option<&Variant>) -> Result<Axes, BinaryError> {
    match slot {
        None => Ok(Axes::default()),
        Some(Variant::Axes(value)) => Ok(*value),
        Some(_) => Err(BinaryError::InvalidProperty("expected an Axes value")),
    }
}

fn axes_byte(axes: Axes) -> u8 {
    u8::from(axes.x) | (u8::from(axes.y) << 1) | (u8::from(axes.z) << 2)
}

fn brick_color_at(slot: Option<&Variant>) -> Result<BrickColor, BinaryError> {
    match slot {
        None => Ok(BrickColor::from_number(0)),
        Some(Variant::BrickColor(value)) => Ok(*value),
        Some(_) => Err(BinaryError::InvalidProperty("expected a BrickColor value")),
    }
}

fn color3_at(slot: Option<&Variant>) -> Result<Color3, BinaryError> {
    match slot {
        None => Ok(Color3::new(0.0, 0.0, 0.0)),
        Some(Variant::Color3(value)) => Ok(*value),
        Some(_) => Err(BinaryError::InvalidProperty("expected a Color3 value")),
    }
}

fn vector2_at(slot: Option<&Variant>) -> Result<Vector2, BinaryError> {
    match slot {
        None => Ok(Vector2::new(0.0, 0.0)),
        Some(Variant::Vector2(value)) => Ok(*value),
        Some(_) => Err(BinaryError::InvalidProperty("expected a Vector2 value")),
    }
}

fn vector3_at(slot: Option<&Variant>) -> Result<Vector3, BinaryError> {
    match slot {
        None => Ok(Vector3::new(0.0, 0.0, 0.0)),
        Some(Variant::Vector3(value)) => Ok(*value),
        Some(_) => Err(BinaryError::InvalidProperty("expected a Vector3 value")),
    }
}

fn vector2int16_at(slot: Option<&Variant>) -> Result<Vector2int16, BinaryError> {
    match slot {
        None => Ok(Vector2int16::new(0, 0)),
        Some(Variant::Vector2int16(value)) => Ok(*value),
        Some(_) => Err(BinaryError::InvalidProperty(
            "expected a Vector2int16 value",
        )),
    }
}

fn vector3int16_at(slot: Option<&Variant>) -> Result<Vector3int16, BinaryError> {
    match slot {
        None => Ok(Vector3int16::new(0, 0, 0)),
        Some(Variant::Vector3int16(value)) => Ok(*value),
        Some(_) => Err(BinaryError::InvalidProperty(
            "expected a Vector3int16 value",
        )),
    }
}

fn cframe_at(slot: Option<&Variant>) -> Result<CFrame, BinaryError> {
    match slot {
        None => Ok(CFrame::IDENTITY),
        Some(Variant::CFrame(value)) => Ok(*value),
        Some(_) => Err(BinaryError::InvalidProperty("expected a CFrame value")),
    }
}

fn enum_at(slot: Option<&Variant>) -> Result<EnumValue, BinaryError> {
    match slot {
        None => Ok(EnumValue(0)),
        Some(Variant::Enum(value)) => Ok(value.clone()),
        Some(_) => Err(BinaryError::InvalidProperty("expected an Enum value")),
    }
}

fn ref_at(slot: Option<&Variant>) -> Result<Option<rbx_variant::Ref>, BinaryError> {
    match slot {
        None => Ok(None),
        Some(Variant::Ref(value)) => Ok(*value),
        Some(_) => Err(BinaryError::InvalidProperty("expected a Ref value")),
    }
}

fn rect_at(slot: Option<&Variant>) -> Result<Rect, BinaryError> {
    match slot {
        None => Ok(Rect::default()),
        Some(Variant::Rect(value)) => Ok(*value),
        Some(_) => Err(BinaryError::InvalidProperty("expected a Rect value")),
    }
}

fn color3uint8_at(slot: Option<&Variant>) -> Result<Color3uint8, BinaryError> {
    match slot {
        None => Ok(Color3uint8::default()),
        Some(Variant::Color3uint8(value)) => Ok(*value),
        Some(_) => Err(BinaryError::InvalidProperty("expected a Color3uint8 value")),
    }
}

fn unique_id_at(slot: Option<&Variant>) -> Result<UniqueId, BinaryError> {
    match slot {
        None => Ok(UniqueId::default()),
        Some(Variant::UniqueId(value)) => Ok(*value),
        Some(_) => Err(BinaryError::InvalidProperty("expected a UniqueId value")),
    }
}

fn security_capabilities_at(slot: Option<&Variant>) -> Result<SecurityCapabilities, BinaryError> {
    match slot {
        None => Ok(SecurityCapabilities(0)),
        Some(Variant::SecurityCapabilities(value)) => Ok(value.clone()),
        Some(_) => Err(BinaryError::InvalidProperty(
            "expected a SecurityCapabilities value",
        )),
    }
}
