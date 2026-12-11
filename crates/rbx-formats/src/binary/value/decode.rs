//! Decoding of a `PROP` chunk's value section.

use std::collections::HashSet;

use rbx_math::{ColorSequenceKeypoint, NumberSequenceKeypoint};
use rbx_variant::{
    AssetContentMap, AssetContentMapEntry, Axes, BrickColor, CFrame, Color3, Color3uint8,
    ColorSequence, Content, CustomPhysicalProperties, EnumValue, Faces, Font, FontStyle,
    NetAssetRef, NumberRange, NumberSequence, ProtectedString, Ray, Rect, SecurityCapabilities,
    SharedString, UDim, UDim2, UniqueId, Variant, Vector2, Vector2int16, Vector3, Vector3int16,
};

use crate::PropertyType;

use super::super::cframe::special_rotation;
use super::super::cursor::Cursor;
use super::super::error::BinaryError;
use super::super::transform::{
    read_f32_stream, read_interleaved, read_referents, read_u32_stream, read_u64_stream,
    unzigzag_i32, unzigzag_i64,
};
use super::{referent_from_binary, types};

/// The maximum number of keypoints the math types accept in one sequence.
const MAX_SEQUENCE_KEYPOINTS: u32 = 20;

/// The result of decoding one `PROP` value section.
#[derive(Debug)]
pub(crate) enum DecodedValues {
    /// Values that the tree can hold.
    Values(Vec<Variant>),
    /// A known encoding that has no `Variant` representation; ignore the
    /// rest of the chunk.
    Skip,
}

/// Decodes `count` values of type `type_id`.
///
/// `declared` is the reflection-declared property type when the caller
/// supplied a descriptor provider. It only disambiguates carriers whose wire
/// encoding is otherwise shared: the `String` type can hold plain text,
/// `ProtectedString`, `ContentId` or `BinaryString`, and the `SharedString`
/// type can hold a `SharedString` or a `NetAssetRef`.
///
/// Unknown types return [`DecodedValues::Skip`] without consuming bytes; the
/// caller ignores the rest of the chunk. A known type with malformed bytes
/// returns an error.
pub(crate) fn decode_values(
    type_id: u8,
    cursor: &mut Cursor<'_>,
    count: usize,
    shared_strings: &[SharedString],
    declared: Option<PropertyType>,
) -> Result<DecodedValues, BinaryError> {
    let values = match type_id {
        types::STRING => decode_strings(cursor, count, declared)?,
        types::BOOL => decode_bools(cursor, count)?,
        types::INT32 => decode_int32(cursor, count)?,
        types::FLOAT32 => decode_f32(cursor, count)?,
        types::FLOAT64 => decode_f64(cursor, count)?,
        types::UDIM => decode_udim(cursor, count)?,
        types::UDIM2 => decode_udim2(cursor, count)?,
        types::RAY => decode_rays(cursor, count)?,
        types::FACES => decode_faces(cursor, count)?,
        types::AXES => decode_axes(cursor, count)?,
        types::BRICK_COLOR => decode_brick_colors(cursor, count)?,
        types::COLOR3 => decode_color3(cursor, count)?,
        types::VECTOR2 => decode_vector2(cursor, count)?,
        types::VECTOR3 => decode_vector3(cursor, count)?,
        types::VECTOR2INT16 => decode_vector2int16(cursor, count)?,
        types::CFRAME => decode_cframe(cursor, count)?,
        types::ENUM => decode_enums(cursor, count)?,
        types::REFERENT => decode_referent_values(cursor, count)?,
        types::VECTOR3INT16 => decode_vector3int16(cursor, count)?,
        types::NUMBER_SEQUENCE => decode_number_sequences(cursor, count)?,
        types::COLOR_SEQUENCE => decode_color_sequences(cursor, count)?,
        types::NUMBER_RANGE => decode_number_ranges(cursor, count)?,
        types::RECT => decode_rect(cursor, count)?,
        types::PHYSICAL_PROPERTIES => decode_physical_properties(cursor, count)?,
        types::COLOR3UINT8 => decode_color3uint8(cursor, count)?,
        types::INT64 => decode_int64(cursor, count)?,
        types::SHARED_STRING => decode_shared_strings(cursor, count, shared_strings, declared)?,
        types::BYTECODE => decode_bytecode(cursor, count)?,
        types::OPTIONAL => return decode_optional(cursor, count),
        types::UNIQUE_ID => decode_unique_ids(cursor, count)?,
        types::FONT => decode_fonts(cursor, count)?,
        types::SECURITY_CAPABILITIES => decode_security_capabilities(cursor, count)?,
        types::CONTENT => return decode_content(cursor, count),
        types::ASSET_CONTENT_MAP => {
            let mut values = Vec::new();
            for _ in 0..count {
                values.push(Variant::AssetContentMap(decode_asset_content_map(cursor)?));
            }
            values
        }
        // The quaternion CFrame variant is not produced by any current
        // writer and has no tree representation.
        types::CFRAME_QUAT => return Ok(DecodedValues::Skip),
        // Type zero is never valid, and newer type IDs are unknown.
        _ => return Ok(DecodedValues::Skip),
    };
    Ok(DecodedValues::Values(values))
}

fn decode_strings(
    cursor: &mut Cursor<'_>,
    count: usize,
    declared: Option<PropertyType>,
) -> Result<Vec<Variant>, BinaryError> {
    let mut values = Vec::new();
    for _ in 0..count {
        let bytes = cursor.read_len_prefixed()?;
        // Without a descriptor the container does not say whether a string
        // property is text or a binary blob. Valid UTF-8 becomes a String;
        // everything else keeps its exact bytes as a BinaryString. A declared
        // text carrier narrows the result, and a BinaryString property keeps
        // its bytes even when they are valid UTF-8.
        let value = match declared {
            Some(PropertyType::BinaryString) => Variant::BinaryString(bytes.to_vec()),
            Some(PropertyType::ProtectedString) => match std::str::from_utf8(bytes) {
                Ok(text) => Variant::ProtectedString(ProtectedString(text.to_owned())),
                Err(_) => Variant::BinaryString(bytes.to_vec()),
            },
            Some(PropertyType::ContentId) => match std::str::from_utf8(bytes) {
                Ok(text) => Variant::ContentId(rbx_variant::ContentId(text.to_owned())),
                Err(_) => Variant::BinaryString(bytes.to_vec()),
            },
            _ => match std::str::from_utf8(bytes) {
                Ok(text) => Variant::String(text.to_owned()),
                Err(_) => Variant::BinaryString(bytes.to_vec()),
            },
        };
        values.push(value);
    }
    Ok(values)
}

fn decode_bytecode(cursor: &mut Cursor<'_>, count: usize) -> Result<Vec<Variant>, BinaryError> {
    let mut values = Vec::new();
    for _ in 0..count {
        values.push(Variant::BinaryString(cursor.read_len_prefixed()?.to_vec()));
    }
    Ok(values)
}

fn decode_bools(cursor: &mut Cursor<'_>, count: usize) -> Result<Vec<Variant>, BinaryError> {
    let mut values = Vec::new();
    for _ in 0..count {
        values.push(Variant::Bool(cursor.read_u8()? != 0));
    }
    Ok(values)
}

fn decode_int32(cursor: &mut Cursor<'_>, count: usize) -> Result<Vec<Variant>, BinaryError> {
    Ok(read_u32_stream(cursor, count)?
        .into_iter()
        .map(|value| Variant::Int32(unzigzag_i32(value)))
        .collect())
}

fn decode_int64(cursor: &mut Cursor<'_>, count: usize) -> Result<Vec<Variant>, BinaryError> {
    Ok(read_u64_stream(cursor, count)?
        .into_iter()
        .map(|value| Variant::Int64(unzigzag_i64(value)))
        .collect())
}

fn decode_f32(cursor: &mut Cursor<'_>, count: usize) -> Result<Vec<Variant>, BinaryError> {
    Ok(read_f32_stream(cursor, count)?
        .into_iter()
        .map(Variant::Float32)
        .collect())
}

fn decode_f64(cursor: &mut Cursor<'_>, count: usize) -> Result<Vec<Variant>, BinaryError> {
    let mut values = Vec::new();
    for _ in 0..count {
        values.push(Variant::Float64(cursor.read_f64_le()?));
    }
    Ok(values)
}

fn decode_udim(cursor: &mut Cursor<'_>, count: usize) -> Result<Vec<Variant>, BinaryError> {
    let scales = read_f32_stream(cursor, count)?;
    let offsets = read_u32_stream(cursor, count)?;
    Ok(scales
        .into_iter()
        .zip(offsets)
        .map(|(scale, offset)| {
            Variant::UDim(UDim {
                scale,
                offset: unzigzag_i32(offset),
            })
        })
        .collect())
}

fn decode_udim2(cursor: &mut Cursor<'_>, count: usize) -> Result<Vec<Variant>, BinaryError> {
    let x_scales = read_f32_stream(cursor, count)?;
    let y_scales = read_f32_stream(cursor, count)?;
    let x_offsets = read_u32_stream(cursor, count)?;
    let y_offsets = read_u32_stream(cursor, count)?;
    Ok((0..count)
        .map(|index| {
            Variant::UDim2(UDim2 {
                x: UDim {
                    scale: x_scales[index],
                    offset: unzigzag_i32(x_offsets[index]),
                },
                y: UDim {
                    scale: y_scales[index],
                    offset: unzigzag_i32(y_offsets[index]),
                },
            })
        })
        .collect())
}

fn decode_rays(cursor: &mut Cursor<'_>, count: usize) -> Result<Vec<Variant>, BinaryError> {
    let mut values = Vec::new();
    for _ in 0..count {
        let origin = Vector3::new(
            cursor.read_f32_le()?,
            cursor.read_f32_le()?,
            cursor.read_f32_le()?,
        );
        let direction = Vector3::new(
            cursor.read_f32_le()?,
            cursor.read_f32_le()?,
            cursor.read_f32_le()?,
        );
        values.push(Variant::Ray(Ray { origin, direction }));
    }
    Ok(values)
}

fn decode_faces(cursor: &mut Cursor<'_>, count: usize) -> Result<Vec<Variant>, BinaryError> {
    let mut values = Vec::new();
    for _ in 0..count {
        let bits = cursor.read_u8()?;
        values.push(Variant::Faces(Faces {
            right: bits & 0x01 != 0,
            top: bits & 0x02 != 0,
            back: bits & 0x04 != 0,
            left: bits & 0x08 != 0,
            bottom: bits & 0x10 != 0,
            front: bits & 0x20 != 0,
        }));
    }
    Ok(values)
}

fn decode_axes(cursor: &mut Cursor<'_>, count: usize) -> Result<Vec<Variant>, BinaryError> {
    let mut values = Vec::new();
    for _ in 0..count {
        let bits = cursor.read_u8()?;
        values.push(Variant::Axes(Axes {
            x: bits & 0x01 != 0,
            y: bits & 0x02 != 0,
            z: bits & 0x04 != 0,
        }));
    }
    Ok(values)
}

fn decode_brick_colors(cursor: &mut Cursor<'_>, count: usize) -> Result<Vec<Variant>, BinaryError> {
    let raw = read_u32_stream(cursor, count)?;
    let mut values = Vec::with_capacity(raw.len());
    for number in raw {
        let number = u16::try_from(number)
            .map_err(|_| BinaryError::InvalidProperty("BrickColor number is out of range"))?;
        values.push(Variant::BrickColor(BrickColor::from_number(number)));
    }
    Ok(values)
}

fn decode_color3(cursor: &mut Cursor<'_>, count: usize) -> Result<Vec<Variant>, BinaryError> {
    let red = read_f32_stream(cursor, count)?;
    let green = read_f32_stream(cursor, count)?;
    let blue = read_f32_stream(cursor, count)?;
    Ok((0..count)
        .map(|index| Variant::Color3(Color3::new(red[index], green[index], blue[index])))
        .collect())
}

fn decode_vector2(cursor: &mut Cursor<'_>, count: usize) -> Result<Vec<Variant>, BinaryError> {
    let x = read_f32_stream(cursor, count)?;
    let y = read_f32_stream(cursor, count)?;
    Ok((0..count)
        .map(|index| Variant::Vector2(Vector2::new(x[index], y[index])))
        .collect())
}

fn decode_vector3(cursor: &mut Cursor<'_>, count: usize) -> Result<Vec<Variant>, BinaryError> {
    let x = read_f32_stream(cursor, count)?;
    let y = read_f32_stream(cursor, count)?;
    let z = read_f32_stream(cursor, count)?;
    Ok((0..count)
        .map(|index| Variant::Vector3(Vector3::new(x[index], y[index], z[index])))
        .collect())
}

fn decode_vector2int16(cursor: &mut Cursor<'_>, count: usize) -> Result<Vec<Variant>, BinaryError> {
    let mut values = Vec::new();
    for _ in 0..count {
        values.push(Variant::Vector2int16(Vector2int16::new(
            cursor.read_i16_le()?,
            cursor.read_i16_le()?,
        )));
    }
    Ok(values)
}

fn decode_vector3int16(cursor: &mut Cursor<'_>, count: usize) -> Result<Vec<Variant>, BinaryError> {
    let mut values = Vec::new();
    for _ in 0..count {
        values.push(Variant::Vector3int16(Vector3int16::new(
            cursor.read_i16_le()?,
            cursor.read_i16_le()?,
            cursor.read_i16_le()?,
        )));
    }
    Ok(values)
}

fn decode_cframes(cursor: &mut Cursor<'_>, count: usize) -> Result<Vec<CFrame>, BinaryError> {
    let mut rotations = Vec::new();
    for _ in 0..count {
        let selector = cursor.read_u8()?;
        let rotation = if selector == 0 {
            let mut matrix = [0.0f32; 9];
            for entry in &mut matrix {
                *entry = cursor.read_f32_le()?;
            }
            matrix
        } else {
            special_rotation(selector).ok_or(BinaryError::InvalidProperty(
                "CFrame has an unknown rotation selector",
            ))?
        };
        rotations.push(rotation);
    }
    let x = read_f32_stream(cursor, count)?;
    let y = read_f32_stream(cursor, count)?;
    let z = read_f32_stream(cursor, count)?;
    Ok((0..count)
        .map(|index| {
            let rotation = &rotations[index];
            CFrame::from_components(
                x[index],
                y[index],
                z[index],
                rotation[0],
                rotation[1],
                rotation[2],
                rotation[3],
                rotation[4],
                rotation[5],
                rotation[6],
                rotation[7],
                rotation[8],
            )
        })
        .collect())
}

fn decode_cframe(cursor: &mut Cursor<'_>, count: usize) -> Result<Vec<Variant>, BinaryError> {
    Ok(decode_cframes(cursor, count)?
        .into_iter()
        .map(Variant::CFrame)
        .collect())
}

fn decode_enums(cursor: &mut Cursor<'_>, count: usize) -> Result<Vec<Variant>, BinaryError> {
    Ok(read_u32_stream(cursor, count)?
        .into_iter()
        .map(|value| Variant::Enum(EnumValue(value)))
        .collect())
}

fn decode_referent_values(
    cursor: &mut Cursor<'_>,
    count: usize,
) -> Result<Vec<Variant>, BinaryError> {
    let raw = read_referents(cursor, count)?;
    let mut values = Vec::with_capacity(raw.len());
    for referent in raw {
        values.push(Variant::Ref(referent_from_binary(referent)?));
    }
    Ok(values)
}

fn decode_number_sequences(
    cursor: &mut Cursor<'_>,
    count: usize,
) -> Result<Vec<Variant>, BinaryError> {
    let mut values = Vec::new();
    for _ in 0..count {
        let keypoint_count = cursor.read_u32_le()?;
        if keypoint_count > MAX_SEQUENCE_KEYPOINTS {
            return Err(BinaryError::InvalidProperty(
                "NumberSequence has too many keypoints",
            ));
        }
        let mut keypoints = Vec::with_capacity(keypoint_count as usize);
        for _ in 0..keypoint_count {
            let time = cursor.read_f32_le()?;
            let value = cursor.read_f32_le()?;
            let envelope = cursor.read_f32_le()?;
            keypoints.push(
                NumberSequenceKeypoint::new_with_envelope(time, value, envelope)
                    .map_err(|_| BinaryError::InvalidProperty("invalid NumberSequence keypoint"))?,
            );
        }
        let sequence = NumberSequence::from_keypoints(keypoints)
            .map_err(|_| BinaryError::InvalidProperty("invalid NumberSequence"))?;
        values.push(Variant::NumberSequence(sequence));
    }
    Ok(values)
}

fn decode_color_sequences(
    cursor: &mut Cursor<'_>,
    count: usize,
) -> Result<Vec<Variant>, BinaryError> {
    let mut values = Vec::new();
    for _ in 0..count {
        let keypoint_count = cursor.read_u32_le()?;
        if keypoint_count > MAX_SEQUENCE_KEYPOINTS {
            return Err(BinaryError::InvalidProperty(
                "ColorSequence has too many keypoints",
            ));
        }
        let mut keypoints = Vec::with_capacity(keypoint_count as usize);
        for _ in 0..keypoint_count {
            let time = cursor.read_f32_le()?;
            let red = cursor.read_f32_le()?;
            let green = cursor.read_f32_le()?;
            let blue = cursor.read_f32_le()?;
            let _unused = cursor.read_f32_le()?;
            keypoints.push(
                ColorSequenceKeypoint::new(time, Color3::new(red, green, blue))
                    .map_err(|_| BinaryError::InvalidProperty("invalid ColorSequence keypoint"))?,
            );
        }
        let sequence = ColorSequence::from_keypoints(keypoints)
            .map_err(|_| BinaryError::InvalidProperty("invalid ColorSequence"))?;
        values.push(Variant::ColorSequence(sequence));
    }
    Ok(values)
}

fn decode_number_ranges(
    cursor: &mut Cursor<'_>,
    count: usize,
) -> Result<Vec<Variant>, BinaryError> {
    let mut values = Vec::new();
    for _ in 0..count {
        let minimum = cursor.read_f32_le()?;
        let maximum = cursor.read_f32_le()?;
        values.push(Variant::NumberRange(
            NumberRange::try_new(minimum, maximum)
                .map_err(|_| BinaryError::InvalidProperty("invalid NumberRange"))?,
        ));
    }
    Ok(values)
}

fn decode_rect(cursor: &mut Cursor<'_>, count: usize) -> Result<Vec<Variant>, BinaryError> {
    let min_x = read_f32_stream(cursor, count)?;
    let min_y = read_f32_stream(cursor, count)?;
    let max_x = read_f32_stream(cursor, count)?;
    let max_y = read_f32_stream(cursor, count)?;
    Ok((0..count)
        .map(|index| {
            Variant::Rect(Rect::new(
                Vector2::new(min_x[index], min_y[index]),
                Vector2::new(max_x[index], max_y[index]),
            ))
        })
        .collect())
}

fn decode_physical_properties(
    cursor: &mut Cursor<'_>,
    count: usize,
) -> Result<Vec<Variant>, BinaryError> {
    let mut values = Vec::new();
    for _ in 0..count {
        let flags = cursor.read_u8()?;
        if flags & 0x01 == 0 {
            // Bit 0 clear means the class defaults apply. Bit 1 alone is
            // accepted and also means no custom block.
            values.push(Variant::PhysicalProperties(None));
            continue;
        }
        let properties = CustomPhysicalProperties {
            density: cursor.read_f32_le()?,
            friction: cursor.read_f32_le()?,
            elasticity: cursor.read_f32_le()?,
            friction_weight: cursor.read_f32_le()?,
            elasticity_weight: cursor.read_f32_le()?,
            acoustic_absorption: if flags & 0x02 != 0 {
                cursor.read_f32_le()?
            } else {
                1.0
            },
        };
        values.push(Variant::PhysicalProperties(Some(properties)));
    }
    Ok(values)
}

fn decode_color3uint8(cursor: &mut Cursor<'_>, count: usize) -> Result<Vec<Variant>, BinaryError> {
    let red = cursor.take(count)?;
    let green = cursor.take(count)?;
    let blue = cursor.take(count)?;
    Ok((0..count)
        .map(|index| {
            Variant::Color3uint8(Color3uint8 {
                r: red[index],
                g: green[index],
                b: blue[index],
            })
        })
        .collect())
}

fn decode_shared_strings(
    cursor: &mut Cursor<'_>,
    count: usize,
    shared_strings: &[SharedString],
    declared: Option<PropertyType>,
) -> Result<Vec<Variant>, BinaryError> {
    let raw = read_u32_stream(cursor, count)?;
    let net_asset_ref = declared == Some(PropertyType::NetAssetRef);
    let mut values = Vec::with_capacity(raw.len());
    for index in raw {
        let string = shared_strings
            .get(index as usize)
            .ok_or(BinaryError::InvalidProperty(
                "shared string index is out of range",
            ))?;
        values.push(if net_asset_ref {
            Variant::NetAssetRef(NetAssetRef(string.clone()))
        } else {
            Variant::SharedString(string.clone())
        });
    }
    Ok(values)
}

fn decode_optional(cursor: &mut Cursor<'_>, count: usize) -> Result<DecodedValues, BinaryError> {
    let inner_type = cursor.read_u8()?;
    if inner_type != types::CFRAME {
        // Only OptionalCFrame is observable in files and only that shape has
        // a Variant. Skip the rest of the chunk.
        return Ok(DecodedValues::Skip);
    }
    let frames = decode_cframes(cursor, count)?;
    let presence_type = cursor.read_u8()?;
    if presence_type != types::BOOL {
        return Err(BinaryError::InvalidProperty(
            "optional value does not use a Bool presence array",
        ));
    }
    let mut values = Vec::with_capacity(count);
    for frame in frames {
        let present = cursor.read_u8()? != 0;
        values.push(Variant::OptionalCFrame(present.then_some(frame)));
    }
    Ok(DecodedValues::Values(values))
}

fn decode_unique_ids(cursor: &mut Cursor<'_>, count: usize) -> Result<Vec<Variant>, BinaryError> {
    let records = read_interleaved(cursor, count, 16)?;
    let mut values = Vec::with_capacity(count);
    for record in records.as_chunks::<16>().0 {
        let index = u32::from_be_bytes([record[0], record[1], record[2], record[3]]);
        let time = u32::from_be_bytes([record[4], record[5], record[6], record[7]]);
        let random = unzigzag_i64(u64::from_be_bytes([
            record[8], record[9], record[10], record[11], record[12], record[13], record[14],
            record[15],
        ]));
        values.push(Variant::UniqueId(UniqueId {
            index,
            time,
            random,
        }));
    }
    Ok(values)
}

fn decode_fonts(cursor: &mut Cursor<'_>, count: usize) -> Result<Vec<Variant>, BinaryError> {
    let mut values = Vec::new();
    for _ in 0..count {
        let family = cursor.read_string_lossy()?;
        let weight = cursor.read_u16_le()?;
        let style = match cursor.read_u8()? {
            0 => FontStyle::Normal,
            1 => FontStyle::Italic,
            _ => return Err(BinaryError::InvalidProperty("unknown font style")),
        };
        let cached = cursor.read_string_lossy()?;
        values.push(Variant::Font(Font {
            family,
            weight,
            style,
            cached_face_id: (!cached.is_empty()).then_some(cached),
        }));
    }
    Ok(values)
}

fn decode_security_capabilities(
    cursor: &mut Cursor<'_>,
    count: usize,
) -> Result<Vec<Variant>, BinaryError> {
    Ok(read_u64_stream(cursor, count)?
        .into_iter()
        .map(|bits| Variant::SecurityCapabilities(SecurityCapabilities(unzigzag_i64(bits) as u64)))
        .collect())
}

fn decode_content(cursor: &mut Cursor<'_>, count: usize) -> Result<DecodedValues, BinaryError> {
    let raw_types = read_u32_stream(cursor, count)?;
    let mut source_types = Vec::with_capacity(count);
    for raw in raw_types {
        let source_type = unzigzag_i32(raw);
        if !matches!(source_type, 0..=3) {
            // The reader cannot know which pool entries an unknown source
            // type consumes, so stop decoding this property.
            return Ok(DecodedValues::Skip);
        }
        source_types.push(source_type);
    }

    let uri_count = cursor.read_u32_le()?;
    let mut uris = Vec::new();
    for _ in 0..uri_count {
        uris.push(cursor.read_string_lossy()?);
    }

    let object_count = cursor.read_u32_le()? as usize;
    let objects = read_referents(cursor, object_count)?;

    // Internal bookkeeping for Roblox's copy/paste; read and discard.
    let external_count = cursor.read_u32_le()? as usize;
    let _external = read_referents(cursor, external_count)?;

    let mut uri_index = 0usize;
    let mut object_index = 0usize;
    let mut values = Vec::with_capacity(count);
    for source_type in source_types {
        let content = match source_type {
            0 | 3 => Content::None,
            1 => {
                let uri = uris.get(uri_index).ok_or(BinaryError::InvalidProperty(
                    "content URI pool is exhausted",
                ))?;
                uri_index += 1;
                Content::Uri(uri.clone())
            }
            2 => {
                let referent = *objects
                    .get(object_index)
                    .ok_or(BinaryError::InvalidProperty(
                        "content object pool is exhausted",
                    ))?;
                object_index += 1;
                match referent_from_binary(referent)? {
                    Some(referent) => Content::Object(referent),
                    None => Content::None,
                }
            }
            _ => return Ok(DecodedValues::Skip),
        };
        values.push(Variant::Content(content));
    }
    Ok(DecodedValues::Values(values))
}

/// Parses one `AssetContentMap` record.
///
/// Bundle ids and entry keys are decoded as UTF-8 with replacement, because
/// the value model stores them as Rust strings; payload bytes are kept exact.
/// A duplicated key keeps its first entry, as the format requires.
pub(crate) fn decode_asset_content_map(
    cursor: &mut Cursor<'_>,
) -> Result<AssetContentMap, BinaryError> {
    let flags = cursor.read_u8()?;
    let mut map = AssetContentMap::default();
    if flags & 0x01 != 0 {
        map.bundle_asset_id = Some(cursor.read_string_lossy()?);
    }
    if flags & 0x02 != 0 {
        let entry_count = cursor.read_i64_le()?;
        if entry_count < 0 {
            return Err(BinaryError::InvalidProperty(
                "AssetContentMap has a negative entry count",
            ));
        }
        let mut seen: HashSet<String> = HashSet::new();
        for _ in 0..entry_count {
            let key = cursor.read_string_lossy()?;
            let data = cursor.read_len_prefixed()?.to_vec();
            if seen.insert(key.clone()) {
                map.entries.push(AssetContentMapEntry { key, data });
            }
        }
    }
    Ok(map)
}
