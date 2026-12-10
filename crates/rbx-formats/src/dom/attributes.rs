//! Serialized attribute and tag blobs.
//!
//! Place and model files do not store attributes and tags as ordinary typed
//! properties. `AttributesSerialize` is a byte blob and `Tags` is a
//! NUL-delimited string, both carried by the container as an opaque string.
//! This module turns those bytes into the live maps `rbx-dom` stores and back.
//!
//! The attribute layout is the public "Roblox Attributes Binary Format" write
//! up (rojo-rbx/rbx-dom `docs/attributes.md`, MIT): a `u32` entry count
//! followed by `count` name/type/value records, with little-endian numeric
//! fields. Attribute type IDs are a separate numbering from the binary
//! property type IDs in `docs/spec/formats-binary.md`. The tag layout is the
//! NUL-separated list the engine writes for `Tags`.
//!
//! Decoding is strict: a truncated record, an unknown type byte, a duplicate
//! name, invalid UTF-8 in a name or string value, trailing bytes, or a value
//! the live attribute map cannot hold rejects the whole blob. The caller keeps
//! the original bytes as an opaque property so nothing is lost.

use std::collections::BTreeMap;

use rbx_math::{
    BrickColor, CFrame, Color3, ColorSequence, ColorSequenceKeypoint, NumberRange, NumberSequence,
    NumberSequenceKeypoint, Rect, UDim, UDim2, Vector2, Vector3,
};
use rbx_variant::{Attributes, Font, FontStyle, Variant};

use super::rotations;

/// Why an attribute or tag blob could not be decoded or encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AttributeError {
    /// A length field or fixed-size record ran past the end of the blob.
    Truncated,
    /// A name, string value or tag was not valid UTF-8.
    InvalidUtf8,
    /// The record's type byte does not name a supported attribute type.
    UnexpectedType(u8),
    /// Two attribute records used the same name.
    DuplicateName,
    /// Bytes remained after the declared number of records.
    TrailingBytes,
    /// A numeric value does not fit the live representation.
    InvalidValue,
    /// The live attribute map holds a value with no attribute wire type.
    UnsupportedValue,
}

/// Bounds-checked reader for the blob's little-endian fields.
struct Reader<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len() - self.position
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], AttributeError> {
        let end = self
            .position
            .checked_add(count)
            .ok_or(AttributeError::InvalidValue)?;
        let slice = self
            .bytes
            .get(self.position..end)
            .ok_or(AttributeError::Truncated)?;
        self.position = end;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8, AttributeError> {
        Ok(self.take(1)?[0])
    }

    fn read_u16(&mut self) -> Result<u16, AttributeError> {
        let bytes: [u8; 2] = self.take(2)?.try_into().expect("two bytes");
        Ok(u16::from_le_bytes(bytes))
    }

    fn read_u32(&mut self) -> Result<u32, AttributeError> {
        let bytes: [u8; 4] = self.take(4)?.try_into().expect("four bytes");
        Ok(u32::from_le_bytes(bytes))
    }

    fn read_i32(&mut self) -> Result<i32, AttributeError> {
        let bytes: [u8; 4] = self.take(4)?.try_into().expect("four bytes");
        Ok(i32::from_le_bytes(bytes))
    }

    fn read_f32(&mut self) -> Result<f32, AttributeError> {
        let bytes: [u8; 4] = self.take(4)?.try_into().expect("four bytes");
        Ok(f32::from_le_bytes(bytes))
    }

    fn read_f64(&mut self) -> Result<f64, AttributeError> {
        let bytes: [u8; 8] = self.take(8)?.try_into().expect("eight bytes");
        Ok(f64::from_le_bytes(bytes))
    }

    fn read_string(&mut self) -> Result<&'a [u8], AttributeError> {
        let length = self.read_u32()? as usize;
        self.take(length)
    }
}

/// The smallest possible attribute record: a zero-length name, a type byte
/// and one value byte.
const MINIMUM_RECORD_BYTES: usize = 6;

/// Decodes an `AttributesSerialize` blob into the live attribute map.
pub(super) fn decode_attributes(bytes: &[u8]) -> Result<Attributes, AttributeError> {
    let mut reader = Reader::new(bytes);
    let count = reader.read_u32()? as usize;
    if count > reader.remaining() / MINIMUM_RECORD_BYTES {
        return Err(AttributeError::Truncated);
    }
    let mut attributes = BTreeMap::new();
    for _ in 0..count {
        let name_bytes = reader.read_string()?;
        let name = std::str::from_utf8(name_bytes)
            .map_err(|_| AttributeError::InvalidUtf8)?
            .to_owned();
        let value = decode_value(&mut reader)?;
        if attributes.insert(name, value).is_some() {
            return Err(AttributeError::DuplicateName);
        }
    }
    if reader.remaining() != 0 {
        return Err(AttributeError::TrailingBytes);
    }
    Ok(attributes)
}

/// Decodes one type-tagged attribute value.
fn decode_value(reader: &mut Reader<'_>) -> Result<Variant, AttributeError> {
    let value = match reader.read_u8()? {
        0x02 => {
            let bytes = reader.read_string()?;
            let text = std::str::from_utf8(bytes)
                .map_err(|_| AttributeError::InvalidUtf8)?
                .to_owned();
            Variant::String(text)
        }
        0x03 => Variant::Bool(reader.read_u8()? != 0),
        0x04 => Variant::Float64(f64::from(reader.read_i32()?)),
        0x05 => Variant::Float64(f64::from(reader.read_f32()?)),
        0x06 => Variant::Float64(reader.read_f64()?),
        0x09 => Variant::UDim(UDim {
            scale: reader.read_f32()?,
            offset: reader.read_i32()?,
        }),
        0x0A => Variant::UDim2(UDim2 {
            x: UDim {
                scale: reader.read_f32()?,
                offset: reader.read_i32()?,
            },
            y: UDim {
                scale: reader.read_f32()?,
                offset: reader.read_i32()?,
            },
        }),
        0x0E => {
            let number = reader.read_u32()?;
            let number = u16::try_from(number).map_err(|_| AttributeError::InvalidValue)?;
            Variant::BrickColor(BrickColor::from_number(number))
        }
        0x0F => Variant::Color3(Color3::new(
            reader.read_f32()?,
            reader.read_f32()?,
            reader.read_f32()?,
        )),
        0x10 => Variant::Vector2(Vector2::new(reader.read_f32()?, reader.read_f32()?)),
        0x11 => Variant::Vector3(Vector3::new(
            reader.read_f32()?,
            reader.read_f32()?,
            reader.read_f32()?,
        )),
        0x14 => {
            let position = Vector3::new(reader.read_f32()?, reader.read_f32()?, reader.read_f32()?);
            let selector = reader.read_u8()?;
            let matrix = if selector == 0 {
                let mut matrix = [0.0f32; 9];
                for entry in &mut matrix {
                    *entry = reader.read_f32()?;
                }
                matrix
            } else {
                rotations::matrix(selector).ok_or(AttributeError::InvalidValue)?
            };
            Variant::CFrame(cframe(position, matrix))
        }
        0x17 => {
            let count = reader.read_u32()? as usize;
            if count > reader.remaining() / 12 {
                return Err(AttributeError::Truncated);
            }
            let mut keypoints = Vec::with_capacity(count);
            for _ in 0..count {
                let envelope = reader.read_f32()?;
                let time = reader.read_f32()?;
                let value = reader.read_f32()?;
                let keypoint = NumberSequenceKeypoint::new_with_envelope(time, value, envelope)
                    .map_err(|_| AttributeError::InvalidValue)?;
                keypoints.push(keypoint);
            }
            let sequence = NumberSequence::from_keypoints(keypoints)
                .map_err(|_| AttributeError::InvalidValue)?;
            Variant::NumberSequence(sequence)
        }
        0x19 => {
            let count = reader.read_u32()? as usize;
            if count > reader.remaining() / 20 {
                return Err(AttributeError::Truncated);
            }
            let mut keypoints = Vec::with_capacity(count);
            for _ in 0..count {
                let _envelope = reader.read_f32()?;
                let time = reader.read_f32()?;
                let color = Color3::new(reader.read_f32()?, reader.read_f32()?, reader.read_f32()?);
                let keypoint = ColorSequenceKeypoint::new(time, color)
                    .map_err(|_| AttributeError::InvalidValue)?;
                keypoints.push(keypoint);
            }
            let sequence = ColorSequence::from_keypoints(keypoints)
                .map_err(|_| AttributeError::InvalidValue)?;
            Variant::ColorSequence(sequence)
        }
        0x1B => {
            let min = reader.read_f32()?;
            let max = reader.read_f32()?;
            let range = NumberRange::try_new(min, max).map_err(|_| AttributeError::InvalidValue)?;
            Variant::NumberRange(range)
        }
        0x1C => {
            let min = Vector2::new(reader.read_f32()?, reader.read_f32()?);
            let max = Vector2::new(reader.read_f32()?, reader.read_f32()?);
            Variant::Rect(Rect::new(min, max))
        }
        0x21 => {
            let weight = reader.read_u16()?;
            let style = match reader.read_u8()? {
                0 => FontStyle::Normal,
                1 => FontStyle::Italic,
                _ => return Err(AttributeError::InvalidValue),
            };
            let family = read_utf8(reader)?;
            let cached_face_id = read_utf8(reader)?;
            Variant::Font(Font {
                family,
                weight,
                style,
                cached_face_id: (!cached_face_id.is_empty()).then_some(cached_face_id),
            })
        }
        other => return Err(AttributeError::UnexpectedType(other)),
    };
    Ok(value)
}

/// Reads a length-prefixed UTF-8 string.
fn read_utf8(reader: &mut Reader<'_>) -> Result<String, AttributeError> {
    let bytes = reader.read_string()?;
    Ok(std::str::from_utf8(bytes)
        .map_err(|_| AttributeError::InvalidUtf8)?
        .to_owned())
}

/// Builds a CFrame from a position and a row-major matrix.
fn cframe(position: Vector3, matrix: [f32; 9]) -> CFrame {
    CFrame::from_components(
        position.x, position.y, position.z, matrix[0], matrix[1], matrix[2], matrix[3], matrix[4],
        matrix[5], matrix[6], matrix[7], matrix[8],
    )
}

/// Encodes the live attribute map as an `AttributesSerialize` blob.
pub(super) fn encode_attributes(attributes: &Attributes) -> Result<Vec<u8>, AttributeError> {
    let mut bytes = Vec::new();
    let count = u32::try_from(attributes.len()).map_err(|_| AttributeError::InvalidValue)?;
    push_u32(&mut bytes, count);
    for (name, value) in attributes {
        push_string(&mut bytes, name.as_bytes())?;
        encode_value(&mut bytes, value)?;
    }
    Ok(bytes)
}

/// Appends one type byte and the value's body.
fn encode_value(bytes: &mut Vec<u8>, value: &Variant) -> Result<(), AttributeError> {
    match value {
        Variant::String(text) => {
            bytes.push(0x02);
            push_string(bytes, text.as_bytes())?;
        }
        Variant::Bool(value) => {
            bytes.push(0x03);
            bytes.push(u8::from(*value));
        }
        Variant::Float64(value) => {
            bytes.push(0x06);
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        Variant::UDim(udim) => {
            bytes.push(0x09);
            bytes.extend_from_slice(&udim.scale.to_le_bytes());
            bytes.extend_from_slice(&udim.offset.to_le_bytes());
        }
        Variant::UDim2(udim2) => {
            bytes.push(0x0A);
            bytes.extend_from_slice(&udim2.x.scale.to_le_bytes());
            bytes.extend_from_slice(&udim2.x.offset.to_le_bytes());
            bytes.extend_from_slice(&udim2.y.scale.to_le_bytes());
            bytes.extend_from_slice(&udim2.y.offset.to_le_bytes());
        }
        Variant::BrickColor(brick_color) => {
            bytes.push(0x0E);
            bytes.extend_from_slice(&u32::from(brick_color.number).to_le_bytes());
        }
        Variant::Color3(color) => {
            bytes.push(0x0F);
            bytes.extend_from_slice(&color.r.to_le_bytes());
            bytes.extend_from_slice(&color.g.to_le_bytes());
            bytes.extend_from_slice(&color.b.to_le_bytes());
        }
        Variant::Vector2(vector) => {
            bytes.push(0x10);
            bytes.extend_from_slice(&vector.x.to_le_bytes());
            bytes.extend_from_slice(&vector.y.to_le_bytes());
        }
        Variant::Vector3(vector) => {
            bytes.push(0x11);
            bytes.extend_from_slice(&vector.x.to_le_bytes());
            bytes.extend_from_slice(&vector.y.to_le_bytes());
            bytes.extend_from_slice(&vector.z.to_le_bytes());
        }
        Variant::CFrame(frame) => {
            bytes.push(0x14);
            let components = frame.get_components();
            for component in &components[..3] {
                bytes.extend_from_slice(&component.to_le_bytes());
            }
            let matrix: [f32; 9] = components[3..]
                .try_into()
                .expect("get_components returns three positions and nine matrix entries");
            match rotations::selector(matrix) {
                Some(selector) => bytes.push(selector),
                None => {
                    bytes.push(0);
                    for entry in matrix {
                        bytes.extend_from_slice(&entry.to_le_bytes());
                    }
                }
            }
        }
        Variant::NumberSequence(sequence) => {
            bytes.push(0x17);
            let count = u32::try_from(sequence.keypoints().len())
                .map_err(|_| AttributeError::InvalidValue)?;
            push_u32(bytes, count);
            for keypoint in sequence.keypoints() {
                bytes.extend_from_slice(&keypoint.envelope().to_le_bytes());
                bytes.extend_from_slice(&keypoint.time().to_le_bytes());
                bytes.extend_from_slice(&keypoint.value().to_le_bytes());
            }
        }
        Variant::ColorSequence(sequence) => {
            bytes.push(0x19);
            let count = u32::try_from(sequence.keypoints().len())
                .map_err(|_| AttributeError::InvalidValue)?;
            push_u32(bytes, count);
            for keypoint in sequence.keypoints() {
                bytes.extend_from_slice(&0.0f32.to_le_bytes());
                bytes.extend_from_slice(&keypoint.time().to_le_bytes());
                let color = keypoint.value();
                bytes.extend_from_slice(&color.r.to_le_bytes());
                bytes.extend_from_slice(&color.g.to_le_bytes());
                bytes.extend_from_slice(&color.b.to_le_bytes());
            }
        }
        Variant::NumberRange(range) => {
            bytes.push(0x1B);
            bytes.extend_from_slice(&range.min().to_le_bytes());
            bytes.extend_from_slice(&range.max().to_le_bytes());
        }
        Variant::Rect(rect) => {
            bytes.push(0x1C);
            bytes.extend_from_slice(&rect.min().x.to_le_bytes());
            bytes.extend_from_slice(&rect.min().y.to_le_bytes());
            bytes.extend_from_slice(&rect.max().x.to_le_bytes());
            bytes.extend_from_slice(&rect.max().y.to_le_bytes());
        }
        Variant::Font(font) => {
            bytes.push(0x21);
            bytes.extend_from_slice(&font.weight.to_le_bytes());
            bytes.push(match font.style {
                FontStyle::Normal => 0,
                FontStyle::Italic => 1,
            });
            push_string(bytes, font.family.as_bytes())?;
            push_string(
                bytes,
                font.cached_face_id.as_deref().unwrap_or("").as_bytes(),
            )?;
        }
        _ => return Err(AttributeError::UnsupportedValue),
    }
    Ok(())
}

/// Appends a `u32` length followed by the bytes.
fn push_string(bytes: &mut Vec<u8>, value: &[u8]) -> Result<(), AttributeError> {
    let length = u32::try_from(value.len()).map_err(|_| AttributeError::InvalidValue)?;
    push_u32(bytes, length);
    bytes.extend_from_slice(value);
    Ok(())
}

/// Appends a little-endian `u32`.
fn push_u32(bytes: &mut Vec<u8>, value: u32) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

/// Decodes the NUL-delimited `Tags` blob.
///
/// Empty segments are ignored, so a trailing NUL and repeated separators do
/// not create empty tags. Every non-empty tag must be valid UTF-8.
pub(super) fn decode_tags(bytes: &[u8]) -> Result<Vec<String>, AttributeError> {
    let mut tags = Vec::new();
    for segment in bytes.split(|byte| *byte == 0) {
        if segment.is_empty() {
            continue;
        }
        let tag = std::str::from_utf8(segment)
            .map_err(|_| AttributeError::InvalidUtf8)?
            .to_owned();
        tags.push(tag);
    }
    Ok(tags)
}

/// Encodes tags as the NUL-delimited `Tags` blob.
pub(super) fn encode_tags(tags: &[String]) -> Vec<u8> {
    tags.join("\0").into_bytes()
}
