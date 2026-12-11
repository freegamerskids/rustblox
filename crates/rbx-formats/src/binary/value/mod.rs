//! Property value encodings, one arm per binary type ID.
//!
//! [`decode_values`] turns one `PROP` chunk's value section into [`Variant`]s
//! and [`encode_values`] does the reverse. Values with no `Variant`
//! representation are validated and then reported as [`DecodedValues::Skip`].

mod decode;
mod encode;

use rbx_variant::{Ref, Variant};

use super::error::BinaryError;

#[cfg(test)]
pub(crate) use decode::decode_asset_content_map;
pub(crate) use decode::{DecodedValues, decode_values};
pub(crate) use encode::encode_values;

/// Binary type IDs, named after their payload shape.
pub(crate) mod types {
    pub(crate) const STRING: u8 = 0x01;
    pub(crate) const BOOL: u8 = 0x02;
    pub(crate) const INT32: u8 = 0x03;
    pub(crate) const FLOAT32: u8 = 0x04;
    pub(crate) const FLOAT64: u8 = 0x05;
    pub(crate) const UDIM: u8 = 0x06;
    pub(crate) const UDIM2: u8 = 0x07;
    pub(crate) const RAY: u8 = 0x08;
    pub(crate) const FACES: u8 = 0x09;
    pub(crate) const AXES: u8 = 0x0A;
    pub(crate) const BRICK_COLOR: u8 = 0x0B;
    pub(crate) const COLOR3: u8 = 0x0C;
    pub(crate) const VECTOR2: u8 = 0x0D;
    pub(crate) const VECTOR3: u8 = 0x0E;
    pub(crate) const VECTOR2INT16: u8 = 0x0F;
    pub(crate) const CFRAME: u8 = 0x10;
    pub(crate) const CFRAME_QUAT: u8 = 0x11;
    pub(crate) const ENUM: u8 = 0x12;
    pub(crate) const REFERENT: u8 = 0x13;
    pub(crate) const VECTOR3INT16: u8 = 0x14;
    pub(crate) const NUMBER_SEQUENCE: u8 = 0x15;
    pub(crate) const COLOR_SEQUENCE: u8 = 0x16;
    pub(crate) const NUMBER_RANGE: u8 = 0x17;
    pub(crate) const RECT: u8 = 0x18;
    pub(crate) const PHYSICAL_PROPERTIES: u8 = 0x19;
    pub(crate) const COLOR3UINT8: u8 = 0x1A;
    pub(crate) const INT64: u8 = 0x1B;
    pub(crate) const SHARED_STRING: u8 = 0x1C;
    pub(crate) const BYTECODE: u8 = 0x1D;
    pub(crate) const OPTIONAL: u8 = 0x1E;
    pub(crate) const UNIQUE_ID: u8 = 0x1F;
    pub(crate) const FONT: u8 = 0x20;
    pub(crate) const SECURITY_CAPABILITIES: u8 = 0x21;
    pub(crate) const CONTENT: u8 = 0x22;
    pub(crate) const ASSET_CONTENT_MAP: u8 = 0x23;
}

/// The binary type ID for a value, or an error when the container has no
/// encoding for it.
///
/// Several `Variant`s share the `String` encoding because the container does
/// not distinguish plain text, `ProtectedString` source and legacy
/// `ContentId` URIs. A descriptor-aware reader restores the distinction;
/// without descriptors it falls back to valid UTF-8 as `String`. Likewise
/// `NetAssetRef` shares the `SharedString` type and table.
pub(crate) fn binary_type_id(value: &Variant) -> Result<u8, BinaryError> {
    match value {
        Variant::String(_) | Variant::ProtectedString(_) | Variant::ContentId(_) => {
            Ok(types::STRING)
        }
        Variant::BinaryString(_) => Ok(types::BYTECODE),
        Variant::Bool(_) => Ok(types::BOOL),
        Variant::Int32(_) => Ok(types::INT32),
        Variant::Int64(_) => Ok(types::INT64),
        Variant::Float32(_) => Ok(types::FLOAT32),
        Variant::Float64(_) => Ok(types::FLOAT64),
        Variant::UDim(_) => Ok(types::UDIM),
        Variant::UDim2(_) => Ok(types::UDIM2),
        Variant::Ray(_) => Ok(types::RAY),
        Variant::Faces(_) => Ok(types::FACES),
        Variant::Axes(_) => Ok(types::AXES),
        Variant::BrickColor(_) => Ok(types::BRICK_COLOR),
        Variant::Color3(_) => Ok(types::COLOR3),
        Variant::Vector2(_) => Ok(types::VECTOR2),
        Variant::Vector3(_) => Ok(types::VECTOR3),
        Variant::Vector2int16(_) => Ok(types::VECTOR2INT16),
        Variant::CFrame(_) => Ok(types::CFRAME),
        Variant::Enum(_) => Ok(types::ENUM),
        Variant::Ref(_) => Ok(types::REFERENT),
        Variant::Vector3int16(_) => Ok(types::VECTOR3INT16),
        Variant::NumberSequence(_) => Ok(types::NUMBER_SEQUENCE),
        Variant::ColorSequence(_) => Ok(types::COLOR_SEQUENCE),
        Variant::NumberRange(_) => Ok(types::NUMBER_RANGE),
        Variant::Rect(_) => Ok(types::RECT),
        Variant::PhysicalProperties(_) => Ok(types::PHYSICAL_PROPERTIES),
        Variant::Color3uint8(_) => Ok(types::COLOR3UINT8),
        Variant::SharedString(_) | Variant::NetAssetRef(_) => Ok(types::SHARED_STRING),
        Variant::AssetContentMap(_) => Ok(types::ASSET_CONTENT_MAP),
        Variant::OptionalCFrame(_) => Ok(types::OPTIONAL),
        Variant::UniqueId(_) => Ok(types::UNIQUE_ID),
        Variant::Font(_) => Ok(types::FONT),
        Variant::SecurityCapabilities(_) => Ok(types::SECURITY_CAPABILITIES),
        Variant::Content(_) => Ok(types::CONTENT),
        // Tags, Attributes and Region3 values are blob or runtime-only types
        // with no container encoding, as are any future variants.
        Variant::Tags(_)
        | Variant::Attributes(_)
        | Variant::Region3(_)
        | Variant::Region3int16(_) => Err(BinaryError::UnsupportedValue(value.ty())),
        _ => Err(BinaryError::UnsupportedValue(value.ty())),
    }
}

/// Returns the string inside any value that the `String` type can carry.
pub(crate) fn string_of(value: &Variant) -> Option<&str> {
    match value {
        Variant::String(text) => Some(text),
        Variant::ProtectedString(text) => Some(&text.0),
        Variant::ContentId(text) => Some(&text.0),
        _ => None,
    }
}

/// Maps a binary referent to the nonzero [`Ref`] used by the tree.
///
/// Binary referents are non-negative `i32`s and `-1` is nil. [`Ref`] cannot
/// hold zero, so binary referent `n` maps to `Ref(n + 1)` and back.
pub(crate) fn referent_from_binary(referent: i32) -> Result<Option<Ref>, BinaryError> {
    match referent {
        -1 => Ok(None),
        value if value >= 0 => {
            let referent = Ref::new(value as u64 + 1)
                .ok_or(BinaryError::InvalidProperty("invalid instance referent"))?;
            Ok(Some(referent))
        }
        _ => Err(BinaryError::InvalidProperty(
            "instance referent below the null referent",
        )),
    }
}

/// Maps a [`Ref`] back to its binary referent.
pub(crate) fn binary_referent(referent: Option<Ref>) -> Result<i32, BinaryError> {
    match referent {
        None => Ok(-1),
        Some(referent) => {
            let raw = referent.get() - 1;
            if raw > i32::MAX as u64 {
                Err(BinaryError::UnsupportedReferent(referent))
            } else {
                Ok(raw as i32)
            }
        }
    }
}

#[cfg(test)]
mod tests;
