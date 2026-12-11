//! Wire-level property values for the replication protocol.
//!
//! This module owns the primitive value encodings of
//! `docs/spec/net-application-roblox.md` section 9: type tags, the cached and
//! deferred string forms, CFrame selectors and quantisation, faces and axes,
//! content prefixes and the tuple/array/dictionary/map containers.
//!
//! The public [`NetworkValue`] mirrors every wire value, including the ones
//! `rbx_variant::Variant` cannot represent (`Nil`, containers, path
//! waypoints, single keypoints). [`NetworkValue::from_variant`] and
//! [`NetworkValue::to_variant`] convert between the two representations and
//! report an unsupported value instead of dropping it.
//!
//! # Confidence
//!
//! The layouts follow section 9. The choices the spec marks LOW or leaves
//! open are isolated here:
//!
//! - [`PROTECTED_STRING_CARRIES_BYTES`]: the spec's type table calls the
//!   protected-string bodies empty, while section 9.2 says join-data strings
//!   are always inline. Rustblox writes the string bytes in both layouts.
//! - [`shared_string_digest`]: the 16-byte digest algorithm is not public.
//!   Rustblox uses the first 16 bytes of SHA-256.
//! - [`NetValueLimits`] names the caps a decoder applies before allocating.
//! - Enum values are the numeric enum item values, not item indices; the
//!   schema carries only enum names and bit sizes.
//! - `ComplicatedCFrame` values are decoded exactly as section 9.3 writes the
//!   field layout. Encoding a non-special rotation in that form is reported
//!   as unsupported because the 17-bit component masks overlap the mode bits.

use std::collections::HashMap;
use std::fmt;

use rbx_math::{
    Axes, BrickColor, CFrame, Color3, ColorSequence, ColorSequenceKeypoint, Faces, NumberRange,
    NumberSequence, NumberSequenceKeypoint, Ray, Rect, Region3, Region3int16, UDim, UDim2, Vector2,
    Vector2int16, Vector3, Vector3int16,
};
use rbx_raknet::wire::{Reader, Writer};
use rbx_variant::{
    Content, CustomPhysicalProperties, ProtectedString, Ref, SharedString, Variant, VariantType,
};

use super::{JoinError, JoinSchema};
use crate::roblox::messages::Referent;

/// The protected-string body choice described in the module docs.
pub const PROTECTED_STRING_CARRIES_BYTES: bool = true;

/// The largest type tag a schema property may declare.
pub const MAX_WIRE_TAG: u8 = 0x3D;

/// One wire type tag from section 9.1.
///
/// Unknown tags are preserved as [`WireType::new`] values so a schema decoder
/// can report them at the point where a value needs their layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WireType(u8);

impl WireType {
    /// No value (`0x00`).
    pub const NIL: Self = Self(0x00);
    /// Cached string (`0x01`).
    pub const STRING: Self = Self(0x01);
    /// Length-prefixed string (`0x02`).
    pub const STRING_NO_CACHE: Self = Self(0x02);
    /// Protected string, first variant (`0x03`).
    pub const PROTECTED_STRING0: Self = Self(0x03);
    /// Protected string, second variant (`0x04`).
    pub const PROTECTED_STRING1: Self = Self(0x04);
    /// Protected string, third variant (`0x05`).
    pub const PROTECTED_STRING2: Self = Self(0x05);
    /// Protected string, fourth variant (`0x06`).
    pub const PROTECTED_STRING3: Self = Self(0x06);
    /// Enum item (`0x07`).
    pub const ENUM: Self = Self(0x07);
    /// Binary string (`0x08`).
    pub const BINARY_STRING: Self = Self(0x08);
    /// Boolean (`0x09`).
    pub const BOOL: Self = Self(0x09);
    /// Signed 32-bit integer (`0x0A`).
    pub const INT: Self = Self(0x0A);
    /// 32-bit float (`0x0B`).
    pub const FLOAT: Self = Self(0x0B);
    /// 64-bit float (`0x0C`).
    pub const DOUBLE: Self = Self(0x0C);
    /// UI dimension (`0x0D`).
    pub const UDIM: Self = Self(0x0D);
    /// Two-dimensional UI dimension (`0x0E`).
    pub const UDIM2: Self = Self(0x0E);
    /// Ray (`0x0F`).
    pub const RAY: Self = Self(0x0F);
    /// Face set (`0x10`).
    pub const FACES: Self = Self(0x10);
    /// Axis set (`0x11`).
    pub const AXES: Self = Self(0x11);
    /// Palette colour (`0x12`).
    pub const BRICK_COLOR: Self = Self(0x12);
    /// Floating-point colour (`0x13`).
    pub const COLOR3: Self = Self(0x13);
    /// Byte colour (`0x14`).
    pub const COLOR3UINT8: Self = Self(0x14);
    /// Two-dimensional vector (`0x15`).
    pub const VECTOR2: Self = Self(0x15);
    /// Simple three-dimensional vector (`0x16`).
    pub const SIMPLE_VECTOR3: Self = Self(0x16);
    /// Bit-packed vector (`0x17`).
    pub const COMPLICATED_VECTOR3: Self = Self(0x17);
    /// Two int16 components (`0x18`).
    pub const VECTOR2INT16: Self = Self(0x18);
    /// Three int16 components (`0x19`).
    pub const VECTOR3INT16: Self = Self(0x19);
    /// Simple CFrame (`0x1A`).
    pub const SIMPLE_CFRAME: Self = Self(0x1A);
    /// Quantised CFrame (`0x1B`).
    pub const COMPLICATED_CFRAME: Self = Self(0x1B);
    /// Instance reference (`0x1C`).
    pub const INSTANCE: Self = Self(0x1C);
    /// Heterogeneous tuple (`0x1D`).
    pub const TUPLE: Self = Self(0x1D);
    /// Heterogeneous array (`0x1E`).
    pub const ARRAY: Self = Self(0x1E);
    /// String-keyed dictionary (`0x1F`).
    pub const DICTIONARY: Self = Self(0x1F);
    /// String-keyed map (`0x20`).
    pub const MAP: Self = Self(0x20);
    /// Content reference (`0x21`).
    pub const CONTENT: Self = Self(0x21);
    /// Peer address (`0x22`).
    pub const SYSTEM_ADDRESS: Self = Self(0x22);
    /// Number sequence (`0x23`).
    pub const NUMBER_SEQUENCE: Self = Self(0x23);
    /// One number-sequence keypoint (`0x24`).
    pub const NUMBER_SEQUENCE_KEYPOINT: Self = Self(0x24);
    /// Number range (`0x25`).
    pub const NUMBER_RANGE: Self = Self(0x25);
    /// Colour sequence (`0x26`).
    pub const COLOR_SEQUENCE: Self = Self(0x26);
    /// One colour-sequence keypoint (`0x27`).
    pub const COLOR_SEQUENCE_KEYPOINT: Self = Self(0x27);
    /// Rectangle (`0x28`).
    pub const RECT2D: Self = Self(0x28);
    /// Physical properties (`0x29`).
    pub const PHYSICAL_PROPERTIES: Self = Self(0x29);
    /// Axis-aligned region (`0x2A`).
    pub const REGION3: Self = Self(0x2A);
    /// Integer axis-aligned region (`0x2B`).
    pub const REGION3INT16: Self = Self(0x2B);
    /// Signed 64-bit integer (`0x2C`).
    pub const INT64: Self = Self(0x2C);
    /// Path waypoint (`0x2D`).
    pub const PATH_WAYPOINT: Self = Self(0x2D);
    /// Deferred shared string (`0x2E`).
    pub const SHARED_STRING: Self = Self(0x2E);
    /// Deferred Luau string (`0x2F`).
    pub const LUAU_STRING: Self = Self(0x2F);
    /// Unix milliseconds (`0x30`).
    pub const DATE_TIME: Self = Self(0x30);
    /// Optimised string (`0x31`).
    pub const OPTIMIZED_STRING: Self = Self(0x31);
    /// World pivot (`0x33`).
    pub const WORLD_PIVOT_DATA: Self = Self(0x33);
    /// Security capability bits (`0x37`).
    pub const CAPABILITIES: Self = Self(0x37);
    /// Non-decoded frame-authentication state (`0x3A`).
    pub const FACS_REPLICATION_DATA: Self = Self(0x3A);
    /// Schema-only subtype (`0x3C`).
    pub const SCHEMA_SUBTYPE: Self = Self(0x3C);
    /// Content-like string (`0x3D`).
    pub const CONTENT_LIKE: Self = Self(0x3D);

    /// Wraps a raw tag.
    pub const fn new(tag: u8) -> Self {
        Self(tag)
    }

    /// The raw tag byte.
    pub const fn tag(self) -> u8 {
        self.0
    }

    /// True when the tag has a documented layout.
    pub const fn is_known(self) -> bool {
        matches!(self.0, 0x00..=0x31 | 0x33 | 0x37 | 0x3A | 0x3C | 0x3D)
    }

    /// The specification's name for the tag, or `unknown`.
    pub const fn name(self) -> &'static str {
        match self.0 {
            0x00 => "Nil",
            0x01 => "String",
            0x02 => "StringNoCache",
            0x03 => "ProtectedString0",
            0x04 => "ProtectedString1",
            0x05 => "ProtectedString2",
            0x06 => "ProtectedString3",
            0x07 => "Enum",
            0x08 => "BinaryString",
            0x09 => "Bool",
            0x0A => "Int",
            0x0B => "Float",
            0x0C => "Double",
            0x0D => "UDim",
            0x0E => "UDim2",
            0x0F => "Ray",
            0x10 => "Faces",
            0x11 => "Axes",
            0x12 => "BrickColor",
            0x13 => "Color3",
            0x14 => "Color3uint8",
            0x15 => "Vector2",
            0x16 => "SimpleVector3",
            0x17 => "ComplicatedVector3",
            0x18 => "Vector2int16",
            0x19 => "Vector3int16",
            0x1A => "SimpleCFrame",
            0x1B => "ComplicatedCFrame",
            0x1C => "Instance",
            0x1D => "Tuple",
            0x1E => "Array",
            0x1F => "Dictionary",
            0x20 => "Map",
            0x21 => "Content",
            0x22 => "SystemAddress",
            0x23 => "NumberSequence",
            0x24 => "NumberSequenceKeypoint",
            0x25 => "NumberRange",
            0x26 => "ColorSequence",
            0x27 => "ColorSequenceKeypoint",
            0x28 => "Rect2D",
            0x29 => "PhysicalProperties",
            0x2A => "Region3",
            0x2B => "Region3int16",
            0x2C => "Int64",
            0x2D => "PathWaypoint",
            0x2E => "SharedString",
            0x2F => "LuauString",
            0x30 => "DateTime",
            0x31 => "OptimizedString",
            0x33 => "WorldPivotData",
            0x37 => "Capabilities",
            0x3A => "FacsReplicationData",
            0x3C => "SchemaSubtype",
            0x3D => "ContentLike",
            _ => "unknown",
        }
    }
}

impl fmt::Display for WireType {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

/// The wire type a `Variant` naturally uses.
///
/// The mapping is the one a schema declaration uses; `None` means the value
/// type has no documented wire encoding in this layer.
pub fn wire_type_for_variant(ty: VariantType) -> Option<WireType> {
    Some(match ty {
        VariantType::Bool => WireType::BOOL,
        VariantType::Int32 => WireType::INT,
        VariantType::Int64 => WireType::INT64,
        VariantType::Float32 => WireType::FLOAT,
        VariantType::Float64 => WireType::DOUBLE,
        VariantType::String => WireType::STRING,
        VariantType::BinaryString => WireType::BINARY_STRING,
        VariantType::ProtectedString => WireType::PROTECTED_STRING3,
        VariantType::Content => WireType::CONTENT,
        VariantType::ContentId => WireType::CONTENT,
        VariantType::Axes => WireType::AXES,
        VariantType::Faces => WireType::FACES,
        VariantType::BrickColor => WireType::BRICK_COLOR,
        VariantType::CFrame => WireType::SIMPLE_CFRAME,
        VariantType::Color3 => WireType::COLOR3,
        VariantType::Color3uint8 => WireType::COLOR3UINT8,
        VariantType::ColorSequence => WireType::COLOR_SEQUENCE,
        VariantType::NumberSequence => WireType::NUMBER_SEQUENCE,
        VariantType::NumberRange => WireType::NUMBER_RANGE,
        VariantType::Enum => WireType::ENUM,
        VariantType::PhysicalProperties => WireType::PHYSICAL_PROPERTIES,
        VariantType::Ray => WireType::RAY,
        VariantType::Rect => WireType::RECT2D,
        VariantType::Ref => WireType::INSTANCE,
        VariantType::Region3 => WireType::REGION3,
        VariantType::Region3int16 => WireType::REGION3INT16,
        VariantType::SharedString => WireType::SHARED_STRING,
        VariantType::Tags => WireType::SHARED_STRING,
        VariantType::UDim => WireType::UDIM,
        VariantType::UDim2 => WireType::UDIM2,
        VariantType::Vector2 => WireType::VECTOR2,
        VariantType::Vector2int16 => WireType::VECTOR2INT16,
        VariantType::Vector3 => WireType::SIMPLE_VECTOR3,
        VariantType::Vector3int16 => WireType::VECTOR3INT16,
        VariantType::SecurityCapabilities => WireType::CAPABILITIES,
        VariantType::OptionalCFrame
        | VariantType::Font
        | VariantType::NetAssetRef
        | VariantType::AssetContentMap
        | VariantType::UniqueId
        | VariantType::Attributes => return None,
        _ => return None,
    })
}

/// One decoded or to-be-encoded wire value.
///
/// This mirrors every section 9 layout. Values without a `rbx_variant`
/// counterpart stay in this type; [`NetworkValue::to_variant`] reports them as
/// unsupported instead of folding them into a lookalike.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum NetworkValue {
    /// The `Nil` element tag.
    Nil,
    /// UTF-8 text carried by a string-family tag.
    String(String),
    /// Script source text.
    ProtectedString(String),
    /// Arbitrary bytes.
    BinaryString(Vec<u8>),
    /// An enum item. The id is present only when the value was a tagged
    /// container element.
    Enum {
        /// Schema enum id, when the container carried one.
        enum_id: Option<u16>,
        /// Numeric enum item value.
        value: u32,
    },
    /// Boolean.
    Bool(bool),
    /// Signed 32-bit integer.
    Int32(i32),
    /// Signed 64-bit integer.
    Int64(i64),
    /// 32-bit float.
    Float32(f32),
    /// 64-bit float.
    Float64(f64),
    /// UI dimension.
    UDim(UDim),
    /// Two-dimensional UI dimension.
    UDim2(UDim2),
    /// Ray.
    Ray(Ray),
    /// Face set.
    Faces(Faces),
    /// Axis set.
    Axes(Axes),
    /// Palette colour.
    BrickColor(BrickColor),
    /// Floating-point colour.
    Color3(Color3),
    /// Byte colour.
    Color3uint8(rbx_variant::Color3uint8),
    /// Two-dimensional vector.
    Vector2(Vector2),
    /// Three-dimensional vector.
    Vector3(Vector3),
    /// Two-component int16 vector.
    Vector2int16(Vector2int16),
    /// Three-component int16 vector.
    Vector3int16(Vector3int16),
    /// Coordinate frame.
    CFrame(CFrame),
    /// Instance reference; the null referent is `None`.
    Reference(Referent),
    /// Heterogeneous tuple.
    Tuple(Vec<NetworkValue>),
    /// Heterogeneous array.
    Array(Vec<NetworkValue>),
    /// String-keyed dictionary, in wire order.
    Dictionary(Vec<(String, NetworkValue)>),
    /// String-keyed map, in wire order.
    Map(Vec<(String, NetworkValue)>),
    /// Content URI; empty is `None`.
    Content(Option<String>),
    /// Peer namespace id.
    SystemAddress(u32),
    /// Number sequence.
    NumberSequence(NumberSequence),
    /// One number-sequence keypoint.
    NumberSequenceKeypoint {
        /// Time in `0.0..=1.0`.
        time: f32,
        /// Value.
        value: f32,
        /// Envelope.
        envelope: f32,
    },
    /// Number range.
    NumberRange(NumberRange),
    /// Colour sequence.
    ColorSequence(ColorSequence),
    /// One colour-sequence keypoint.
    ColorSequenceKeypoint {
        /// Time in `0.0..=1.0`.
        time: f32,
        /// Colour.
        color: Color3,
        /// Envelope, which `rbx_variant` cannot store.
        envelope: f32,
    },
    /// Rectangle.
    Rect(Rect),
    /// Physical properties; `None` means the material defaults.
    PhysicalProperties(Option<CustomPhysicalProperties>),
    /// Axis-aligned region.
    Region3(Region3),
    /// Integer axis-aligned region.
    Region3int16(Region3int16),
    /// Path waypoint.
    PathWaypoint {
        /// Position.
        position: Vector3,
        /// Action enum value.
        action: u32,
    },
    /// Resolved shared-string bytes.
    SharedString(SharedString),
    /// An unresolved shared-string digest.
    SharedStringDigest([u8; 16]),
    /// Unix milliseconds.
    DateTime(u64),
    /// Security capability bits.
    SecurityCapabilities(u64),
    /// World pivot data.
    WorldPivot {
        /// Uninterpreted flags byte.
        flags: u8,
        /// Little-endian position components.
        position: Vector3,
    },
}

impl NetworkValue {
    /// Converts a live value into its wire form.
    ///
    /// `enum_id` is the schema enum id when the caller knows the declared
    /// enum; it is only needed for tagged container elements.
    ///
    /// # Errors
    ///
    /// Returns [`JoinError::UnsupportedValue`] for a value with no documented
    /// wire form.
    pub fn from_variant(value: &Variant, enum_id: Option<u16>) -> Result<Self, JoinError> {
        Ok(match value {
            Variant::Bool(value) => Self::Bool(*value),
            Variant::Int32(value) => Self::Int32(*value),
            Variant::Int64(value) => Self::Int64(*value),
            Variant::Float32(value) => Self::Float32(*value),
            Variant::Float64(value) => Self::Float64(*value),
            Variant::String(value) => Self::String(value.clone()),
            Variant::BinaryString(value) => Self::BinaryString(value.clone()),
            Variant::ProtectedString(value) => Self::ProtectedString(value.0.clone()),
            Variant::Content(value) => match value {
                Content::None => Self::Content(None),
                Content::Uri(uri) => Self::Content(Some(uri.clone())),
                Content::Object(_) => {
                    return Err(unsupported(
                        "Content::Object",
                        "in-memory object references have no property wire form",
                    ));
                }
            },
            Variant::ContentId(value) => {
                if value.0.is_empty() {
                    Self::Content(None)
                } else {
                    Self::Content(Some(value.0.clone()))
                }
            }
            Variant::Axes(value) => Self::Axes(*value),
            Variant::Faces(value) => Self::Faces(*value),
            Variant::BrickColor(value) => Self::BrickColor(*value),
            Variant::CFrame(value) => Self::CFrame(*value),
            Variant::Color3(value) => Self::Color3(*value),
            Variant::Color3uint8(value) => Self::Color3uint8(*value),
            Variant::ColorSequence(value) => Self::ColorSequence(value.clone()),
            Variant::NumberSequence(value) => Self::NumberSequence(value.clone()),
            Variant::NumberRange(value) => Self::NumberRange(*value),
            Variant::Enum(value) => Self::Enum {
                enum_id,
                value: value.0,
            },
            Variant::PhysicalProperties(value) => Self::PhysicalProperties(*value),
            Variant::Ray(value) => Self::Ray(*value),
            Variant::Rect(value) => Self::Rect(*value),
            Variant::Ref(value) => match value {
                None => Self::Reference(Referent::NULL),
                Some(referent) => Self::Reference(Referent {
                    peer: 1,
                    instance: u32::try_from(referent.get())
                        .map_err(|_| JoinError::InvalidReferent)?,
                }),
            },
            Variant::Region3(value) => Self::Region3(*value),
            Variant::Region3int16(value) => Self::Region3int16(*value),
            Variant::SharedString(value) => Self::SharedString(value.clone()),
            Variant::SecurityCapabilities(value) => Self::SecurityCapabilities(value.0),
            Variant::Tags(tags) => Self::SharedString(SharedString::new(encode_tags(&tags.0))),
            Variant::UDim(value) => Self::UDim(*value),
            Variant::UDim2(value) => Self::UDim2(*value),
            Variant::Vector2(value) => Self::Vector2(*value),
            Variant::Vector2int16(value) => Self::Vector2int16(*value),
            Variant::Vector3(value) => Self::Vector3(*value),
            Variant::Vector3int16(value) => Self::Vector3int16(*value),
            Variant::OptionalCFrame(_)
            | Variant::Font(_)
            | Variant::NetAssetRef(_)
            | Variant::AssetContentMap(_)
            | Variant::UniqueId(_)
            | Variant::Attributes(_) => {
                return Err(unsupported(variant_type_name(value), "no wire encoding"));
            }
            _ => return Err(unsupported("unknown Variant", "no wire encoding")),
        })
    }

    /// Converts a wire value into a live value.
    ///
    /// Referents map to the server peer's instance ids, which is the identity
    /// a join snapshot uses. [`Self::to_variant_with_peer`] keeps a different
    /// namespace distinct.
    ///
    /// # Errors
    ///
    /// Returns [`JoinError::UnsupportedValue`] for a wire-only value that
    /// `rbx_variant::Variant` cannot store.
    pub fn to_variant(self) -> Result<Variant, JoinError> {
        self.to_variant_with_peer(0)
    }

    /// Converts a wire value into a live value, treating `local_peer` as the
    /// snapshot's server namespace.
    ///
    /// # Errors
    ///
    /// Returns [`JoinError::UnsupportedValue`] for a wire-only value that
    /// `rbx_variant::Variant` cannot store.
    pub fn to_variant_with_peer(self, local_peer: u32) -> Result<Variant, JoinError> {
        Ok(match self {
            Self::Bool(value) => Variant::Bool(value),
            Self::Int32(value) => Variant::Int32(value),
            Self::Int64(value) => Variant::Int64(value),
            Self::Float32(value) => Variant::Float32(value),
            Self::Float64(value) => Variant::Float64(value),
            Self::String(value) => Variant::String(value),
            Self::ProtectedString(value) => Variant::ProtectedString(ProtectedString(value)),
            Self::BinaryString(value) => Variant::BinaryString(value),
            Self::Enum { value, .. } => Variant::Enum(rbx_variant::EnumValue(value)),
            Self::Axes(value) => Variant::Axes(value),
            Self::Faces(value) => Variant::Faces(value),
            Self::BrickColor(value) => Variant::BrickColor(value),
            Self::CFrame(value) => Variant::CFrame(value),
            Self::Color3(value) => Variant::Color3(value),
            Self::Color3uint8(value) => Variant::Color3uint8(value),
            Self::ColorSequence(value) => Variant::ColorSequence(value),
            Self::NumberSequence(value) => Variant::NumberSequence(value),
            Self::NumberRange(value) => Variant::NumberRange(value),
            Self::PhysicalProperties(value) => Variant::PhysicalProperties(value),
            Self::Ray(value) => Variant::Ray(value),
            Self::Rect(value) => Variant::Rect(value),
            Self::Reference(referent) => Variant::Ref(referent_to_ref(referent, local_peer)),
            Self::Region3(value) => Variant::Region3(value),
            Self::Region3int16(value) => Variant::Region3int16(value),
            Self::SharedString(value) => Variant::SharedString(value),
            Self::SecurityCapabilities(value) => {
                Variant::SecurityCapabilities(rbx_variant::SecurityCapabilities(value))
            }
            Self::UDim(value) => Variant::UDim(value),
            Self::UDim2(value) => Variant::UDim2(value),
            Self::Vector2(value) => Variant::Vector2(value),
            Self::Vector2int16(value) => Variant::Vector2int16(value),
            Self::Vector3(value) => Variant::Vector3(value),
            Self::Vector3int16(value) => Variant::Vector3int16(value),
            Self::Content(uri) => Variant::Content(match uri {
                Some(uri) => Content::Uri(uri),
                None => Content::None,
            }),
            Self::Nil
            | Self::Tuple(_)
            | Self::Array(_)
            | Self::Dictionary(_)
            | Self::Map(_)
            | Self::SystemAddress(_)
            | Self::NumberSequenceKeypoint { .. }
            | Self::ColorSequenceKeypoint { .. }
            | Self::PathWaypoint { .. }
            | Self::SharedStringDigest(_)
            | Self::DateTime(_)
            | Self::WorldPivot { .. } => {
                return Err(unsupported(
                    self.kind_name(),
                    "no rbx_variant representation",
                ));
            }
        })
    }

    /// The wire tag a container element writes for this value.
    pub fn wire_tag(&self) -> WireType {
        match self {
            Self::Nil => WireType::NIL,
            Self::String(_) => WireType::STRING_NO_CACHE,
            Self::ProtectedString(_) => WireType::PROTECTED_STRING3,
            Self::BinaryString(_) => WireType::BINARY_STRING,
            Self::Enum { .. } => WireType::ENUM,
            Self::Bool(_) => WireType::BOOL,
            Self::Int32(_) => WireType::INT,
            Self::Int64(_) => WireType::INT64,
            Self::Float32(_) => WireType::FLOAT,
            Self::Float64(_) => WireType::DOUBLE,
            Self::UDim(_) => WireType::UDIM,
            Self::UDim2(_) => WireType::UDIM2,
            Self::Ray(_) => WireType::RAY,
            Self::Faces(_) => WireType::FACES,
            Self::Axes(_) => WireType::AXES,
            Self::BrickColor(_) => WireType::BRICK_COLOR,
            Self::Color3(_) => WireType::COLOR3,
            Self::Color3uint8(_) => WireType::COLOR3UINT8,
            Self::Vector2(_) => WireType::VECTOR2,
            Self::Vector3(_) => WireType::SIMPLE_VECTOR3,
            Self::Vector2int16(_) => WireType::VECTOR2INT16,
            Self::Vector3int16(_) => WireType::VECTOR3INT16,
            Self::CFrame(_) => WireType::SIMPLE_CFRAME,
            Self::Reference(_) => WireType::INSTANCE,
            Self::Tuple(_) => WireType::TUPLE,
            Self::Array(_) => WireType::ARRAY,
            Self::Dictionary(_) => WireType::DICTIONARY,
            Self::Map(_) => WireType::MAP,
            Self::Content(_) => WireType::CONTENT,
            Self::SystemAddress(_) => WireType::SYSTEM_ADDRESS,
            Self::NumberSequence(_) => WireType::NUMBER_SEQUENCE,
            Self::NumberSequenceKeypoint { .. } => WireType::NUMBER_SEQUENCE_KEYPOINT,
            Self::NumberRange(_) => WireType::NUMBER_RANGE,
            Self::ColorSequence(_) => WireType::COLOR_SEQUENCE,
            Self::ColorSequenceKeypoint { .. } => WireType::COLOR_SEQUENCE_KEYPOINT,
            Self::Rect(_) => WireType::RECT2D,
            Self::PhysicalProperties(_) => WireType::PHYSICAL_PROPERTIES,
            Self::Region3(_) => WireType::REGION3,
            Self::Region3int16(_) => WireType::REGION3INT16,
            Self::PathWaypoint { .. } => WireType::PATH_WAYPOINT,
            Self::SharedString(_) | Self::SharedStringDigest(_) => WireType::SHARED_STRING,
            Self::DateTime(_) => WireType::DATE_TIME,
            Self::SecurityCapabilities(_) => WireType::CAPABILITIES,
            Self::WorldPivot { .. } => WireType::WORLD_PIVOT_DATA,
        }
    }

    /// True when this value can be written under `ty` without a tag.
    pub fn is_compatible(&self, ty: WireType) -> bool {
        matches!(
            (self, ty),
            (Self::Nil, WireType::NIL)
                | (
                    Self::String(_),
                    WireType::STRING | WireType::STRING_NO_CACHE
                )
                | (
                    Self::String(_),
                    WireType::PROTECTED_STRING0
                        | WireType::PROTECTED_STRING1
                        | WireType::PROTECTED_STRING2
                        | WireType::PROTECTED_STRING3
                )
                | (Self::String(_), WireType::OPTIMIZED_STRING)
                | (
                    Self::ProtectedString(_),
                    WireType::PROTECTED_STRING0
                        | WireType::PROTECTED_STRING1
                        | WireType::PROTECTED_STRING2
                        | WireType::PROTECTED_STRING3
                )
                | (Self::BinaryString(_), WireType::BINARY_STRING)
                | (Self::Enum { .. }, WireType::ENUM)
                | (Self::Bool(_), WireType::BOOL)
                | (Self::Int32(_), WireType::INT)
                | (Self::Int64(_), WireType::INT64)
                | (Self::Float32(_), WireType::FLOAT)
                | (Self::Float64(_), WireType::DOUBLE)
                | (Self::UDim(_), WireType::UDIM)
                | (Self::UDim2(_), WireType::UDIM2)
                | (Self::Ray(_), WireType::RAY)
                | (Self::Faces(_), WireType::FACES)
                | (Self::Axes(_), WireType::AXES)
                | (Self::BrickColor(_), WireType::BRICK_COLOR)
                | (Self::Color3(_), WireType::COLOR3)
                | (Self::Color3uint8(_), WireType::COLOR3UINT8)
                | (Self::Vector2(_), WireType::VECTOR2)
                | (
                    Self::Vector3(_),
                    WireType::SIMPLE_VECTOR3 | WireType::COMPLICATED_VECTOR3
                )
                | (Self::Vector2int16(_), WireType::VECTOR2INT16)
                | (Self::Vector3int16(_), WireType::VECTOR3INT16)
                | (
                    Self::CFrame(_),
                    WireType::SIMPLE_CFRAME | WireType::COMPLICATED_CFRAME
                )
                | (Self::Reference(_), WireType::INSTANCE)
                | (Self::Tuple(_), WireType::TUPLE)
                | (Self::Array(_), WireType::ARRAY)
                | (Self::Dictionary(_), WireType::DICTIONARY)
                | (Self::Map(_), WireType::MAP)
                | (Self::Content(_), WireType::CONTENT | WireType::CONTENT_LIKE)
                | (Self::SystemAddress(_), WireType::SYSTEM_ADDRESS)
                | (Self::NumberSequence(_), WireType::NUMBER_SEQUENCE)
                | (
                    Self::NumberSequenceKeypoint { .. },
                    WireType::NUMBER_SEQUENCE_KEYPOINT
                )
                | (Self::NumberRange(_), WireType::NUMBER_RANGE)
                | (Self::ColorSequence(_), WireType::COLOR_SEQUENCE)
                | (
                    Self::ColorSequenceKeypoint { .. },
                    WireType::COLOR_SEQUENCE_KEYPOINT
                )
                | (Self::Rect(_), WireType::RECT2D)
                | (Self::PhysicalProperties(_), WireType::PHYSICAL_PROPERTIES)
                | (Self::Region3(_), WireType::REGION3)
                | (Self::Region3int16(_), WireType::REGION3INT16)
                | (Self::PathWaypoint { .. }, WireType::PATH_WAYPOINT)
                | (
                    Self::SharedString(_) | Self::SharedStringDigest(_),
                    WireType::SHARED_STRING
                )
                | (Self::DateTime(_), WireType::DATE_TIME)
                | (Self::SecurityCapabilities(_), WireType::CAPABILITIES)
                | (Self::WorldPivot { .. }, WireType::WORLD_PIVOT_DATA)
        )
    }

    /// A display name for the value's wire type.
    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::Nil => "Nil",
            Self::String(_) => "String",
            Self::ProtectedString(_) => "ProtectedString",
            Self::BinaryString(_) => "BinaryString",
            Self::Enum { .. } => "Enum",
            Self::Bool(_) => "Bool",
            Self::Int32(_) => "Int",
            Self::Int64(_) => "Int64",
            Self::Float32(_) => "Float",
            Self::Float64(_) => "Double",
            Self::UDim(_) => "UDim",
            Self::UDim2(_) => "UDim2",
            Self::Ray(_) => "Ray",
            Self::Faces(_) => "Faces",
            Self::Axes(_) => "Axes",
            Self::BrickColor(_) => "BrickColor",
            Self::Color3(_) => "Color3",
            Self::Color3uint8(_) => "Color3uint8",
            Self::Vector2(_) => "Vector2",
            Self::Vector3(_) => "Vector3",
            Self::Vector2int16(_) => "Vector2int16",
            Self::Vector3int16(_) => "Vector3int16",
            Self::CFrame(_) => "CFrame",
            Self::Reference(_) => "Instance",
            Self::Tuple(_) => "Tuple",
            Self::Array(_) => "Array",
            Self::Dictionary(_) => "Dictionary",
            Self::Map(_) => "Map",
            Self::Content(_) => "Content",
            Self::SystemAddress(_) => "SystemAddress",
            Self::NumberSequence(_) => "NumberSequence",
            Self::NumberSequenceKeypoint { .. } => "NumberSequenceKeypoint",
            Self::NumberRange(_) => "NumberRange",
            Self::ColorSequence(_) => "ColorSequence",
            Self::ColorSequenceKeypoint { .. } => "ColorSequenceKeypoint",
            Self::Rect(_) => "Rect",
            Self::PhysicalProperties(_) => "PhysicalProperties",
            Self::Region3(_) => "Region3",
            Self::Region3int16(_) => "Region3int16",
            Self::PathWaypoint { .. } => "PathWaypoint",
            Self::SharedString(_) => "SharedString",
            Self::SharedStringDigest(_) => "SharedString",
            Self::DateTime(_) => "DateTime",
            Self::SecurityCapabilities(_) => "Capabilities",
            Self::WorldPivot { .. } => "WorldPivotData",
        }
    }
}

fn unsupported(value_type: &'static str, reason: &'static str) -> JoinError {
    JoinError::UnsupportedValue {
        class: String::new(),
        property: String::new(),
        value_type,
        reason,
    }
}

/// The name of a variant's type for diagnostics.
pub fn variant_type_name(value: &Variant) -> &'static str {
    match value {
        Variant::Bool(_) => "Bool",
        Variant::Int32(_) => "Int32",
        Variant::Int64(_) => "Int64",
        Variant::Float32(_) => "Float32",
        Variant::Float64(_) => "Float64",
        Variant::String(_) => "String",
        Variant::BinaryString(_) => "BinaryString",
        Variant::ProtectedString(_) => "ProtectedString",
        Variant::Content(_) => "Content",
        Variant::ContentId(_) => "ContentId",
        Variant::Axes(_) => "Axes",
        Variant::Faces(_) => "Faces",
        Variant::BrickColor(_) => "BrickColor",
        Variant::CFrame(_) => "CFrame",
        Variant::OptionalCFrame(_) => "OptionalCFrame",
        Variant::Color3(_) => "Color3",
        Variant::Color3uint8(_) => "Color3uint8",
        Variant::ColorSequence(_) => "ColorSequence",
        Variant::NumberSequence(_) => "NumberSequence",
        Variant::NumberRange(_) => "NumberRange",
        Variant::Enum(_) => "Enum",
        Variant::Font(_) => "Font",
        Variant::PhysicalProperties(_) => "PhysicalProperties",
        Variant::Ray(_) => "Ray",
        Variant::Rect(_) => "Rect",
        Variant::Ref(_) => "Ref",
        Variant::Region3(_) => "Region3",
        Variant::Region3int16(_) => "Region3int16",
        Variant::SharedString(_) => "SharedString",
        Variant::NetAssetRef(_) => "NetAssetRef",
        Variant::AssetContentMap(_) => "AssetContentMap",
        Variant::UDim(_) => "UDim",
        Variant::UDim2(_) => "UDim2",
        Variant::UniqueId(_) => "UniqueId",
        Variant::Vector2(_) => "Vector2",
        Variant::Vector2int16(_) => "Vector2int16",
        Variant::Vector3(_) => "Vector3",
        Variant::Vector3int16(_) => "Vector3int16",
        Variant::SecurityCapabilities(_) => "SecurityCapabilities",
        Variant::Tags(_) => "Tags",
        Variant::Attributes(_) => "Attributes",
        _ => "unknown Variant",
    }
}

/// NUL-joins tags as the `Tags` shared-string payload.
pub fn encode_tags(tags: &[String]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for (index, tag) in tags.iter().enumerate() {
        if index != 0 {
            bytes.push(0);
        }
        bytes.extend_from_slice(tag.as_bytes());
    }
    bytes
}

/// Splits a NUL-joined tag payload into tag names.
pub fn decode_tags(bytes: &[u8]) -> Result<Vec<String>, JoinError> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    bytes
        .split(|byte| *byte == 0)
        .map(|tag| {
            std::str::from_utf8(tag)
                .map(str::to_owned)
                .map_err(|_| JoinError::InvalidUtf8)
        })
        .collect()
}

/// The digest a shared string uses in this implementation.
///
/// The wire's algorithm is not public (`[INFERENCE]`). Rustblox uses the first
/// 16 bytes of SHA-256 so two peers agree and a collision is far less likely
/// than with a short truncation of the ticket hash.
pub fn shared_string_digest(bytes: &[u8]) -> [u8; 16] {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    let mut truncated = [0u8; 16];
    truncated.copy_from_slice(&digest[..16]);
    truncated
}

/// The per-direction cached-string table of section 9.2.
///
/// The cache is used by the two-round incremental creation-record layout.
/// Join data always uses varuint-length inline strings and does not touch it.
#[derive(Debug, Clone)]
pub struct StringCache {
    slots: Vec<Option<String>>,
    next: usize,
}

impl Default for StringCache {
    fn default() -> Self {
        Self {
            slots: vec![None; 128],
            next: 1,
        }
    }
}

impl StringCache {
    /// An empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Forgets every slot.
    pub fn clear(&mut self) {
        self.slots.fill(None);
        self.next = 1;
    }

    /// Number of occupied slots.
    pub fn occupied(&self) -> usize {
        self.slots.iter().filter(|slot| slot.is_some()).count()
    }

    /// Writes a cached string.
    pub(crate) fn encode(&mut self, value: &str, writer: &mut Writer) -> Result<(), JoinError> {
        if value.is_empty() {
            writer.u8(0x00);
            return Ok(());
        }
        if let Some(index) = self
            .slots
            .iter()
            .enumerate()
            .skip(1)
            .find_map(|(index, slot)| (slot.as_deref() == Some(value)).then_some(index))
        {
            writer.u8(index as u8);
            return Ok(());
        }
        let length = u32::try_from(value.len())
            .map_err(|_| JoinError::limit("cached string", u32::MAX as usize))?;
        let slot = if self.next < self.slots.len() {
            let slot = self.next;
            self.next += 1;
            slot
        } else {
            1
        };
        self.slots[slot] = Some(value.to_owned());
        writer
            .u8(0x80 | slot as u8)
            .u32_be(length)
            .bytes(value.as_bytes());
        Ok(())
    }

    /// Reads a cached string.
    pub(crate) fn decode(
        &mut self,
        reader: &mut Reader<'_>,
        limit: usize,
    ) -> Result<String, JoinError> {
        let first = reader.u8()?;
        match first {
            0x00 => Ok(String::new()),
            0x01..=0x7F => {
                let slot = usize::from(first);
                if let Some(value) = &self.slots[slot] {
                    Ok(value.clone())
                } else {
                    Err(JoinError::MissingStringSlot(first))
                }
            }
            0x80..=0xFF => {
                let slot = usize::from(first & 0x7F);
                let length = reader.u32_be()? as usize;
                if length > limit {
                    return Err(JoinError::limit("cached string", limit));
                }
                let bytes = reader.bytes(length)?;
                let value = std::str::from_utf8(bytes)
                    .map_err(|_| JoinError::InvalidUtf8)?
                    .to_owned();
                self.slots[slot] = Some(value.clone());
                Ok(value)
            }
        }
    }
}

/// The deferred shared-string table of section 9.2.
///
/// Entries keep first-use order, which is the order the resolution records are
/// written in.
#[derive(Debug, Clone, Default)]
pub struct DeferredStrings {
    entries: Vec<([u8; 16], Vec<u8>)>,
    lookup: HashMap<[u8; 16], usize>,
    flushed: usize,
}

impl DeferredStrings {
    /// An empty table.
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of known entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// True when no digest is known.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The bytes for `digest`, if known.
    pub fn get(&self, digest: &[u8; 16]) -> Option<&[u8]> {
        self.lookup
            .get(digest)
            .map(|index| self.entries[*index].1.as_slice())
    }

    /// Adds `bytes` and returns its digest, in first-use order.
    pub fn insert(&mut self, bytes: &[u8]) -> [u8; 16] {
        let digest = shared_string_digest(bytes);
        if !self.lookup.contains_key(&digest) {
            self.lookup.insert(digest, self.entries.len());
            self.entries.push((digest, bytes.to_vec()));
        }
        digest
    }

    /// Resolves a digest that arrived in a resolution record.
    ///
    /// # Errors
    ///
    /// Returns [`JoinError::DuplicateResolution`] when the digest is already
    /// known.
    pub fn resolve(&mut self, digest: [u8; 16], bytes: Vec<u8>) -> Result<(), JoinError> {
        if self.lookup.contains_key(&digest) {
            return Err(JoinError::DuplicateResolution(digest));
        }
        self.lookup.insert(digest, self.entries.len());
        self.entries.push((digest, bytes));
        Ok(())
    }

    /// Entries that have not been written as resolution records yet.
    pub fn pending(&self) -> &[([u8; 16], Vec<u8>)] {
        &self.entries[self.flushed..]
    }

    /// Marks every pending entry as written.
    pub fn mark_flushed(&mut self) {
        self.flushed = self.entries.len();
    }
}

/// Caps applied by every join-data decoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetValueLimits {
    /// Largest decompressed record stream.
    pub max_decompressed_bytes: usize,
    /// Largest compressed 0x0B payload.
    pub max_compressed_bytes: usize,
    /// Largest number of instances in a body.
    pub max_instances: usize,
    /// Largest number of properties in one creation record.
    pub max_properties: usize,
    /// Largest string, blob or deferred payload.
    pub max_string_bytes: usize,
    /// Largest container element count.
    pub max_container_elements: usize,
    /// Largest nested container depth.
    pub max_value_depth: usize,
    /// Largest schema body.
    pub max_schema_bytes: usize,
}

impl NetValueLimits {
    /// The defaults documented on this type.
    pub const DEFAULT: Self = Self {
        max_decompressed_bytes: 16 * 1024 * 1024,
        max_compressed_bytes: 16 * 1024 * 1024,
        max_instances: 1_000_000,
        max_properties: 255,
        max_string_bytes: 4 * 1024 * 1024,
        max_container_elements: 1_000_000,
        max_value_depth: 16,
        max_schema_bytes: 8 * 1024 * 1024,
    };
}

impl Default for NetValueLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Whether values use the join-data or the two-round incremental layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ValueMode {
    /// One property round, raw strings, content as a whole URI.
    Join,
    /// Two property rounds, cached strings and prefix/suffix content.
    Incremental,
}

pub(crate) struct ValueEncoder<'a> {
    pub(crate) schema: &'a JoinSchema,
    pub(crate) limits: &'a NetValueLimits,
    pub(crate) mode: ValueMode,
    pub(crate) deferred: &'a mut DeferredStrings,
    pub(crate) strings: Option<&'a mut StringCache>,
    pub(crate) depth: usize,
}

pub(crate) struct ValueDecoder<'a> {
    pub(crate) schema: &'a JoinSchema,
    pub(crate) limits: &'a NetValueLimits,
    pub(crate) mode: ValueMode,
    pub(crate) deferred: &'a mut DeferredStrings,
    pub(crate) strings: Option<&'a mut StringCache>,
    pub(crate) depth: usize,
}

/// Encodes one property value without a type tag.
pub(crate) fn encode_value(
    value: &NetworkValue,
    ty: WireType,
    writer: &mut Writer,
    context: &mut ValueEncoder<'_>,
) -> Result<(), JoinError> {
    if !value.is_compatible(ty) {
        return Err(JoinError::TypeMismatch {
            class: String::new(),
            property: String::new(),
            expected: ty.tag(),
            found: value.kind_name(),
        });
    }
    match ty {
        WireType::NIL => {}
        WireType::STRING | WireType::STRING_NO_CACHE => {
            let NetworkValue::String(text) = value else {
                unreachable!("compatibility checked")
            };
            match (context.mode, ty) {
                (ValueMode::Incremental, WireType::STRING) => context
                    .strings
                    .as_deref_mut()
                    .expect("incremental layout has a string cache")
                    .encode(text, writer)?,
                _ => {
                    write_var_utf8(writer, text, context.limits.max_string_bytes)?;
                }
            }
        }
        WireType::PROTECTED_STRING0
        | WireType::PROTECTED_STRING1
        | WireType::PROTECTED_STRING2
        | WireType::PROTECTED_STRING3 => {
            if PROTECTED_STRING_CARRIES_BYTES {
                let text = match value {
                    NetworkValue::ProtectedString(text) | NetworkValue::String(text) => text,
                    _ => unreachable!("compatibility checked"),
                };
                match (context.mode, ty) {
                    (ValueMode::Incremental, WireType::PROTECTED_STRING0)
                    | (ValueMode::Incremental, WireType::PROTECTED_STRING3) => context
                        .strings
                        .as_deref_mut()
                        .expect("incremental layout has a string cache")
                        .encode(text, writer)?,
                    _ => write_var_utf8(writer, text, context.limits.max_string_bytes)?,
                }
            }
        }
        WireType::BINARY_STRING => {
            let NetworkValue::BinaryString(bytes) = value else {
                unreachable!("compatibility checked")
            };
            write_var_bytes(writer, bytes, context.limits.max_string_bytes)?;
        }
        WireType::ENUM => {
            let NetworkValue::Enum { value, .. } = value else {
                unreachable!("compatibility checked")
            };
            writer.var_uint(u64::from(*value));
        }
        WireType::BOOL => {
            let NetworkValue::Bool(value) = value else {
                unreachable!("compatibility checked")
            };
            writer.u8(u8::from(*value));
        }
        WireType::INT => {
            let NetworkValue::Int32(value) = value else {
                unreachable!("compatibility checked")
            };
            writer.var_int(i64::from(*value));
        }
        WireType::INT64 => {
            let NetworkValue::Int64(value) = value else {
                unreachable!("compatibility checked")
            };
            writer.var_int(*value);
        }
        WireType::FLOAT => {
            let NetworkValue::Float32(value) = value else {
                unreachable!("compatibility checked")
            };
            writer.u32_be(value.to_bits());
        }
        WireType::DOUBLE => {
            let NetworkValue::Float64(value) = value else {
                unreachable!("compatibility checked")
            };
            writer.u64_be(value.to_bits());
        }
        WireType::UDIM => {
            let NetworkValue::UDim(value) = value else {
                unreachable!("compatibility checked")
            };
            write_udim(writer, *value);
        }
        WireType::UDIM2 => {
            let NetworkValue::UDim2(value) = value else {
                unreachable!("compatibility checked")
            };
            write_udim(writer, value.x);
            write_udim(writer, value.y);
        }
        WireType::RAY => {
            let NetworkValue::Ray(value) = value else {
                unreachable!("compatibility checked")
            };
            write_vector3(writer, value.origin);
            write_vector3(writer, value.direction);
        }
        WireType::FACES => {
            let NetworkValue::Faces(value) = value else {
                unreachable!("compatibility checked")
            };
            writer.u32_be(u32::from(encode_faces(*value)));
        }
        WireType::AXES => {
            let NetworkValue::Axes(value) = value else {
                unreachable!("compatibility checked")
            };
            writer.u32_be(u32::from(encode_axes(*value)));
        }
        WireType::BRICK_COLOR => {
            let NetworkValue::BrickColor(value) = value else {
                unreachable!("compatibility checked")
            };
            writer.u16_be(value.number);
        }
        WireType::COLOR3 => {
            let NetworkValue::Color3(value) = value else {
                unreachable!("compatibility checked")
            };
            write_color3(writer, *value);
        }
        WireType::COLOR3UINT8 => {
            let NetworkValue::Color3uint8(value) = value else {
                unreachable!("compatibility checked")
            };
            writer.u8(value.r).u8(value.g).u8(value.b);
        }
        WireType::VECTOR2 => {
            let NetworkValue::Vector2(value) = value else {
                unreachable!("compatibility checked")
            };
            writer.u32_be(value.x.to_bits()).u32_be(value.y.to_bits());
        }
        WireType::SIMPLE_VECTOR3 => {
            let NetworkValue::Vector3(value) = value else {
                unreachable!("compatibility checked")
            };
            write_vector3(writer, *value);
        }
        WireType::COMPLICATED_VECTOR3 => {
            return Err(unsupported(
                "ComplicatedVector3",
                "the bit-packed layout is not publicly decoded",
            ));
        }
        WireType::VECTOR2INT16 => {
            let NetworkValue::Vector2int16(value) = value else {
                unreachable!("compatibility checked")
            };
            writer.u16_be(value.x as u16).u16_be(value.y as u16);
        }
        WireType::VECTOR3INT16 => {
            let NetworkValue::Vector3int16(value) = value else {
                unreachable!("compatibility checked")
            };
            writer
                .u16_be(value.x as u16)
                .u16_be(value.y as u16)
                .u16_be(value.z as u16);
        }
        WireType::SIMPLE_CFRAME => {
            let NetworkValue::CFrame(value) = value else {
                unreachable!("compatibility checked")
            };
            write_simple_cframe(writer, *value)?;
        }
        WireType::COMPLICATED_CFRAME => {
            let NetworkValue::CFrame(value) = value else {
                unreachable!("compatibility checked")
            };
            write_complicated_cframe(writer, *value)?;
        }
        WireType::INSTANCE => {
            let NetworkValue::Reference(referent) = value else {
                unreachable!("compatibility checked")
            };
            referent.encode(writer);
        }
        WireType::TUPLE | WireType::ARRAY => {
            let elements = match value {
                NetworkValue::Tuple(elements) | NetworkValue::Array(elements) => elements,
                _ => unreachable!("compatibility checked"),
            };
            if elements.len() > context.limits.max_container_elements {
                return Err(JoinError::limit(
                    "container elements",
                    context.limits.max_container_elements,
                ));
            }
            context.depth += 1;
            if context.depth > context.limits.max_value_depth {
                return Err(JoinError::limit(
                    "value nesting",
                    context.limits.max_value_depth,
                ));
            }
            writer.var_uint(elements.len() as u64);
            for element in elements {
                encode_tagged(element, writer, context)?;
            }
            context.depth -= 1;
        }
        WireType::DICTIONARY | WireType::MAP => {
            let entries = match value {
                NetworkValue::Dictionary(entries) | NetworkValue::Map(entries) => entries,
                _ => unreachable!("compatibility checked"),
            };
            if entries.len() > context.limits.max_container_elements {
                return Err(JoinError::limit(
                    "container elements",
                    context.limits.max_container_elements,
                ));
            }
            context.depth += 1;
            if context.depth > context.limits.max_value_depth {
                return Err(JoinError::limit(
                    "value nesting",
                    context.limits.max_value_depth,
                ));
            }
            writer.var_uint(entries.len() as u64);
            for (key, element) in entries {
                write_var_utf8(writer, key, context.limits.max_string_bytes)?;
                encode_tagged(element, writer, context)?;
            }
            context.depth -= 1;
        }
        WireType::CONTENT | WireType::CONTENT_LIKE => {
            let NetworkValue::Content(uri) = value else {
                unreachable!("compatibility checked")
            };
            if context.mode == ValueMode::Join {
                write_var_utf8(
                    writer,
                    uri.as_deref().unwrap_or_default(),
                    context.limits.max_string_bytes,
                )?;
            } else {
                encode_content(uri.as_deref(), writer, context)?;
            }
        }
        WireType::SYSTEM_ADDRESS => {
            let NetworkValue::SystemAddress(peer) = value else {
                unreachable!("compatibility checked")
            };
            writer.var_uint(u64::from(*peer));
        }
        WireType::NUMBER_SEQUENCE => {
            let NetworkValue::NumberSequence(value) = value else {
                unreachable!("compatibility checked")
            };
            let keypoints = value.keypoints();
            if keypoints.len() > context.limits.max_container_elements {
                return Err(JoinError::limit(
                    "sequence keypoints",
                    context.limits.max_container_elements,
                ));
            }
            writer.u32_be(keypoints.len() as u32);
            for keypoint in keypoints {
                write_f32(writer, keypoint.time());
                write_f32(writer, keypoint.value());
                write_f32(writer, keypoint.envelope());
            }
        }
        WireType::NUMBER_SEQUENCE_KEYPOINT => {
            let NetworkValue::NumberSequenceKeypoint {
                time,
                value,
                envelope,
            } = value
            else {
                unreachable!("compatibility checked")
            };
            write_f32(writer, *time);
            write_f32(writer, *value);
            write_f32(writer, *envelope);
        }
        WireType::NUMBER_RANGE => {
            let NetworkValue::NumberRange(value) = value else {
                unreachable!("compatibility checked")
            };
            write_f32(writer, value.min());
            write_f32(writer, value.max());
        }
        WireType::COLOR_SEQUENCE => {
            let NetworkValue::ColorSequence(value) = value else {
                unreachable!("compatibility checked")
            };
            let keypoints = value.keypoints();
            if keypoints.len() > context.limits.max_container_elements {
                return Err(JoinError::limit(
                    "sequence keypoints",
                    context.limits.max_container_elements,
                ));
            }
            writer.u32_be(keypoints.len() as u32);
            for keypoint in keypoints {
                write_f32(writer, keypoint.time());
                write_color3(writer, keypoint.value());
                // The live value has no envelope; writing zero keeps the value
                // identical when it is read back.
                write_f32(writer, 0.0);
            }
        }
        WireType::COLOR_SEQUENCE_KEYPOINT => {
            let NetworkValue::ColorSequenceKeypoint {
                time,
                color,
                envelope,
            } = value
            else {
                unreachable!("compatibility checked")
            };
            write_f32(writer, *time);
            write_color3(writer, *color);
            write_f32(writer, *envelope);
        }
        WireType::RECT2D => {
            let NetworkValue::Rect(value) = value else {
                unreachable!("compatibility checked")
            };
            write_vector2(writer, value.min());
            write_vector2(writer, value.max());
        }
        WireType::PHYSICAL_PROPERTIES => {
            let NetworkValue::PhysicalProperties(value) = value else {
                unreachable!("compatibility checked")
            };
            match value {
                None => {
                    writer.u8(0);
                }
                Some(value) => {
                    writer.u8(1);
                    write_f32(writer, value.density);
                    write_f32(writer, value.friction);
                    write_f32(writer, value.elasticity);
                    write_f32(writer, value.friction_weight);
                    write_f32(writer, value.elasticity_weight);
                }
            }
        }
        WireType::REGION3 => {
            let NetworkValue::Region3(value) = value else {
                unreachable!("compatibility checked")
            };
            write_vector3(writer, value.min);
            write_vector3(writer, value.max);
        }
        WireType::REGION3INT16 => {
            let NetworkValue::Region3int16(value) = value else {
                unreachable!("compatibility checked")
            };
            write_vector3int16(writer, value.min);
            write_vector3int16(writer, value.max);
        }
        WireType::PATH_WAYPOINT => {
            let NetworkValue::PathWaypoint { position, action } = value else {
                unreachable!("compatibility checked")
            };
            write_vector3(writer, *position);
            writer.u32_be(*action);
        }
        WireType::SHARED_STRING => {
            let digest = match value {
                NetworkValue::SharedString(bytes) => context.deferred.insert(bytes.as_bytes()),
                NetworkValue::SharedStringDigest(digest) => *digest,
                _ => unreachable!("compatibility checked"),
            };
            writer.bytes(&digest);
        }
        WireType::LUAU_STRING => {
            return Err(unsupported(
                "LuauString",
                "the signature field has no rbx_variant representation",
            ));
        }
        WireType::DATE_TIME => {
            let NetworkValue::DateTime(value) = value else {
                unreachable!("compatibility checked")
            };
            writer.u64_be(*value);
        }
        WireType::OPTIMIZED_STRING => {
            let NetworkValue::String(text) = value else {
                unreachable!("compatibility checked")
            };
            write_optimized_string(writer, text, context.limits.max_string_bytes)?;
        }
        WireType::WORLD_PIVOT_DATA => {
            let NetworkValue::WorldPivot { flags, position } = value else {
                unreachable!("compatibility checked")
            };
            writer.u8(*flags);
            writer.u32_le(position.x.to_bits());
            writer.u32_le(position.y.to_bits());
            writer.u32_le(position.z.to_bits());
        }
        WireType::CAPABILITIES => {
            let NetworkValue::SecurityCapabilities(value) = value else {
                unreachable!("compatibility checked")
            };
            writer.var_uint(*value);
        }
        WireType::FACS_REPLICATION_DATA | WireType::SCHEMA_SUBTYPE => {
            return Err(unsupported(ty.name(), "the value layout is not public"));
        }
        _ => {
            return Err(JoinError::UnknownWireType(ty.tag()));
        }
    }
    Ok(())
}

/// Encodes one tagged container element.
pub(crate) fn encode_tagged(
    value: &NetworkValue,
    writer: &mut Writer,
    context: &mut ValueEncoder<'_>,
) -> Result<(), JoinError> {
    let ty = value.wire_tag();
    writer.u8(ty.tag());
    if ty == WireType::ENUM {
        let NetworkValue::Enum { enum_id, .. } = value else {
            unreachable!()
        };
        let Some(enum_id) = enum_id else {
            return Err(unsupported(
                "Enum",
                "a container element needs the schema enum id",
            ));
        };
        writer.u16_be(*enum_id);
    }
    encode_value(value, ty, writer, context)
}

/// Decodes one property value without a type tag.
pub(crate) fn decode_value(
    ty: WireType,
    reader: &mut Reader<'_>,
    context: &mut ValueDecoder<'_>,
) -> Result<NetworkValue, JoinError> {
    let limit = context.limits.max_string_bytes;
    Ok(match ty {
        WireType::NIL => NetworkValue::Nil,
        WireType::STRING => {
            let text = match context.mode {
                ValueMode::Join => read_var_utf8(reader, limit)?,
                ValueMode::Incremental => context
                    .strings
                    .as_deref_mut()
                    .expect("incremental layout has a string cache")
                    .decode(reader, limit)?,
            };
            NetworkValue::String(text)
        }
        WireType::STRING_NO_CACHE => NetworkValue::String(read_var_utf8(reader, limit)?),
        WireType::PROTECTED_STRING0
        | WireType::PROTECTED_STRING1
        | WireType::PROTECTED_STRING2
        | WireType::PROTECTED_STRING3 => {
            if !PROTECTED_STRING_CARRIES_BYTES {
                NetworkValue::ProtectedString(String::new())
            } else {
                let text = match (context.mode, ty) {
                    (ValueMode::Incremental, WireType::PROTECTED_STRING0)
                    | (ValueMode::Incremental, WireType::PROTECTED_STRING3) => context
                        .strings
                        .as_deref_mut()
                        .expect("incremental layout has a string cache")
                        .decode(reader, limit)?,
                    _ => read_var_utf8(reader, limit)?,
                };
                NetworkValue::ProtectedString(text)
            }
        }
        WireType::BINARY_STRING => NetworkValue::BinaryString(read_var_bytes(reader, limit)?),
        WireType::ENUM => NetworkValue::Enum {
            enum_id: None,
            value: u32::try_from(reader.var_uint()?)
                .map_err(|_| JoinError::InvalidField("enum value above u32"))?,
        },
        WireType::BOOL => NetworkValue::Bool(reader.u8()? != 0),
        WireType::INT => {
            let value = reader.var_int()?;
            NetworkValue::Int32(
                i32::try_from(value).map_err(|_| JoinError::InvalidField("Int above i32"))?,
            )
        }
        WireType::INT64 => NetworkValue::Int64(reader.var_int()?),
        WireType::FLOAT => NetworkValue::Float32(f32::from_bits(reader.u32_be()?)),
        WireType::DOUBLE => NetworkValue::Float64(f64::from_bits(reader.u64_be()?)),
        WireType::UDIM => NetworkValue::UDim(read_udim(reader)?),
        WireType::UDIM2 => NetworkValue::UDim2(UDim2 {
            x: read_udim(reader)?,
            y: read_udim(reader)?,
        }),
        WireType::RAY => NetworkValue::Ray(Ray {
            origin: read_vector3(reader)?,
            direction: read_vector3(reader)?,
        }),
        WireType::FACES => NetworkValue::Faces(decode_faces(reader.u32_be()?)),
        WireType::AXES => NetworkValue::Axes(decode_axes(reader.u32_be()?)),
        WireType::BRICK_COLOR => {
            NetworkValue::BrickColor(BrickColor::from_number(reader.u16_be()?))
        }
        WireType::COLOR3 => NetworkValue::Color3(read_color3(reader)?),
        WireType::COLOR3UINT8 => NetworkValue::Color3uint8(rbx_variant::Color3uint8 {
            r: reader.u8()?,
            g: reader.u8()?,
            b: reader.u8()?,
        }),
        WireType::VECTOR2 => NetworkValue::Vector2(Vector2::new(
            f32::from_bits(reader.u32_be()?),
            f32::from_bits(reader.u32_be()?),
        )),
        WireType::SIMPLE_VECTOR3 => NetworkValue::Vector3(read_vector3(reader)?),
        WireType::COMPLICATED_VECTOR3 => {
            return Err(unsupported(
                "ComplicatedVector3",
                "the bit-packed layout is not publicly decoded",
            ));
        }
        WireType::VECTOR2INT16 => NetworkValue::Vector2int16(Vector2int16::new(
            reader.u16_be()? as i16,
            reader.u16_be()? as i16,
        )),
        WireType::VECTOR3INT16 => NetworkValue::Vector3int16(Vector3int16::new(
            reader.u16_be()? as i16,
            reader.u16_be()? as i16,
            reader.u16_be()? as i16,
        )),
        WireType::SIMPLE_CFRAME => NetworkValue::CFrame(read_simple_cframe(reader)?),
        WireType::COMPLICATED_CFRAME => NetworkValue::CFrame(read_complicated_cframe(reader)?),
        WireType::INSTANCE => NetworkValue::Reference(Referent::decode(reader)?),
        WireType::TUPLE | WireType::ARRAY => {
            context.depth += 1;
            if context.depth > context.limits.max_value_depth {
                return Err(JoinError::limit(
                    "value nesting",
                    context.limits.max_value_depth,
                ));
            }
            let count = reader.var_uint_usize(context.limits.max_container_elements)?;
            let mut elements = Vec::with_capacity(count.min(64));
            for _ in 0..count {
                elements.push(decode_tagged(reader, context)?);
            }
            context.depth -= 1;
            if ty == WireType::TUPLE {
                NetworkValue::Tuple(elements)
            } else {
                NetworkValue::Array(elements)
            }
        }
        WireType::DICTIONARY | WireType::MAP => {
            context.depth += 1;
            if context.depth > context.limits.max_value_depth {
                return Err(JoinError::limit(
                    "value nesting",
                    context.limits.max_value_depth,
                ));
            }
            let count = reader.var_uint_usize(context.limits.max_container_elements)?;
            let mut entries = Vec::with_capacity(count.min(64));
            for _ in 0..count {
                let key = read_var_utf8(reader, limit)?;
                let value = decode_tagged(reader, context)?;
                entries.push((key, value));
            }
            context.depth -= 1;
            if ty == WireType::DICTIONARY {
                NetworkValue::Dictionary(entries)
            } else {
                NetworkValue::Map(entries)
            }
        }
        WireType::CONTENT | WireType::CONTENT_LIKE => {
            if context.mode == ValueMode::Join {
                let uri = read_var_utf8(reader, limit)?;
                NetworkValue::Content((!uri.is_empty()).then_some(uri))
            } else {
                NetworkValue::Content(decode_content(reader, context)?)
            }
        }
        WireType::SYSTEM_ADDRESS => NetworkValue::SystemAddress(
            u32::try_from(reader.var_uint()?)
                .map_err(|_| JoinError::InvalidField("peer id above u32"))?,
        ),
        WireType::NUMBER_SEQUENCE => {
            let count = reader.u32_be()? as usize;
            if count > context.limits.max_container_elements {
                return Err(JoinError::limit(
                    "sequence keypoints",
                    context.limits.max_container_elements,
                ));
            }
            let mut keypoints = Vec::with_capacity(count.min(64));
            for _ in 0..count {
                let time = f32::from_bits(reader.u32_be()?);
                let value = f32::from_bits(reader.u32_be()?);
                let envelope = f32::from_bits(reader.u32_be()?);
                let keypoint = if envelope == 0.0 {
                    NumberSequenceKeypoint::new(time, value)
                } else {
                    NumberSequenceKeypoint::new_with_envelope(time, value, envelope)
                        .map_err(|_| JoinError::InvalidField("number sequence envelope"))?
                };
                keypoints.push(keypoint);
            }
            NetworkValue::NumberSequence(
                NumberSequence::from_keypoints(keypoints)
                    .map_err(|_| JoinError::InvalidField("number sequence keypoints"))?,
            )
        }
        WireType::NUMBER_SEQUENCE_KEYPOINT => NetworkValue::NumberSequenceKeypoint {
            time: f32::from_bits(reader.u32_be()?),
            value: f32::from_bits(reader.u32_be()?),
            envelope: f32::from_bits(reader.u32_be()?),
        },
        WireType::NUMBER_RANGE => {
            let min = f32::from_bits(reader.u32_be()?);
            let max = f32::from_bits(reader.u32_be()?);
            NetworkValue::NumberRange(
                NumberRange::try_new(min, max)
                    .map_err(|_| JoinError::InvalidField("inverted number range"))?,
            )
        }
        WireType::COLOR_SEQUENCE => {
            let count = reader.u32_be()? as usize;
            if count > context.limits.max_container_elements {
                return Err(JoinError::limit(
                    "sequence keypoints",
                    context.limits.max_container_elements,
                ));
            }
            let mut keypoints = Vec::with_capacity(count.min(64));
            for _ in 0..count {
                let time = f32::from_bits(reader.u32_be()?);
                let color = read_color3(reader)?;
                let envelope = f32::from_bits(reader.u32_be()?);
                if envelope != 0.0 {
                    return Err(unsupported(
                        "ColorSequence",
                        "the wire envelope has no rbx_variant representation",
                    ));
                }
                keypoints.push(
                    ColorSequenceKeypoint::new(time, color)
                        .map_err(|_| JoinError::InvalidField("color sequence keypoint"))?,
                );
            }
            NetworkValue::ColorSequence(
                ColorSequence::from_keypoints(keypoints)
                    .map_err(|_| JoinError::InvalidField("color sequence keypoints"))?,
            )
        }
        WireType::COLOR_SEQUENCE_KEYPOINT => NetworkValue::ColorSequenceKeypoint {
            time: f32::from_bits(reader.u32_be()?),
            color: read_color3(reader)?,
            envelope: f32::from_bits(reader.u32_be()?),
        },
        WireType::RECT2D => {
            let min = Vector2::new(
                f32::from_bits(reader.u32_be()?),
                f32::from_bits(reader.u32_be()?),
            );
            let max = Vector2::new(
                f32::from_bits(reader.u32_be()?),
                f32::from_bits(reader.u32_be()?),
            );
            if min.x > max.x || min.y > max.y {
                return Err(JoinError::InvalidField("inverted rectangle"));
            }
            NetworkValue::Rect(Rect::new(min, max))
        }
        WireType::PHYSICAL_PROPERTIES => {
            if reader.u8()? == 0 {
                NetworkValue::PhysicalProperties(None)
            } else {
                NetworkValue::PhysicalProperties(Some(CustomPhysicalProperties {
                    density: f32::from_bits(reader.u32_be()?),
                    friction: f32::from_bits(reader.u32_be()?),
                    elasticity: f32::from_bits(reader.u32_be()?),
                    friction_weight: f32::from_bits(reader.u32_be()?),
                    elasticity_weight: f32::from_bits(reader.u32_be()?),
                    acoustic_absorption: 1.0,
                }))
            }
        }
        WireType::REGION3 => {
            NetworkValue::Region3(Region3::new(read_vector3(reader)?, read_vector3(reader)?))
        }
        WireType::REGION3INT16 => NetworkValue::Region3int16(Region3int16::new(
            read_vector3int16(reader)?,
            read_vector3int16(reader)?,
        )),
        WireType::PATH_WAYPOINT => NetworkValue::PathWaypoint {
            position: read_vector3(reader)?,
            action: reader.u32_be()?,
        },
        WireType::SHARED_STRING => {
            let mut digest = [0u8; 16];
            digest.copy_from_slice(reader.bytes(16)?);
            NetworkValue::SharedStringDigest(digest)
        }
        WireType::LUAU_STRING => {
            let mut digest = [0u8; 16];
            digest.copy_from_slice(reader.bytes(16)?);
            let signature = reader.var_uint_usize(limit)?;
            reader.bytes(signature)?;
            NetworkValue::SharedStringDigest(digest)
        }
        WireType::DATE_TIME => NetworkValue::DateTime(reader.u64_be()?),
        WireType::OPTIMIZED_STRING => {
            NetworkValue::String(read_optimized_string(reader, limit, context.schema)?)
        }
        WireType::WORLD_PIVOT_DATA => NetworkValue::WorldPivot {
            flags: reader.u8()?,
            position: Vector3::new(
                f32::from_bits(reader.u32_le()?),
                f32::from_bits(reader.u32_le()?),
                f32::from_bits(reader.u32_le()?),
            ),
        },
        WireType::CAPABILITIES => NetworkValue::SecurityCapabilities(reader.var_uint()?),
        WireType::FACS_REPLICATION_DATA | WireType::SCHEMA_SUBTYPE => {
            return Err(unsupported(ty.name(), "the value layout is not public"));
        }
        _ => return Err(JoinError::UnknownWireType(ty.tag())),
    })
}

/// Decodes one tagged container element.
pub(crate) fn decode_tagged(
    reader: &mut Reader<'_>,
    context: &mut ValueDecoder<'_>,
) -> Result<NetworkValue, JoinError> {
    let tag = WireType::new(reader.u8()?);
    if !tag.is_known() {
        return Err(JoinError::UnknownWireType(tag.tag()));
    }
    let enum_id = if tag == WireType::ENUM {
        Some(reader.u16_be()?)
    } else {
        None
    };
    let mut value = decode_value(tag, reader, context)?;
    if let NetworkValue::Enum { enum_id: slot, .. } = &mut value {
        *slot = enum_id;
    }
    Ok(value)
}

/// Replaces every unresolved digest in `value` with its bytes.
pub(crate) fn resolve_value(
    value: NetworkValue,
    deferred: &DeferredStrings,
) -> Result<NetworkValue, JoinError> {
    Ok(match value {
        NetworkValue::SharedStringDigest(digest) => {
            let bytes = deferred
                .get(&digest)
                .ok_or(JoinError::UnresolvedSharedString(digest))?;
            NetworkValue::SharedString(SharedString::new(bytes.to_vec()))
        }
        NetworkValue::Tuple(elements) => NetworkValue::Tuple(
            elements
                .into_iter()
                .map(|value| resolve_value(value, deferred))
                .collect::<Result<_, _>>()?,
        ),
        NetworkValue::Array(elements) => NetworkValue::Array(
            elements
                .into_iter()
                .map(|value| resolve_value(value, deferred))
                .collect::<Result<_, _>>()?,
        ),
        NetworkValue::Dictionary(entries) => NetworkValue::Dictionary(
            entries
                .into_iter()
                .map(|(key, value)| Ok((key, resolve_value(value, deferred)?)))
                .collect::<Result<_, JoinError>>()?,
        ),
        NetworkValue::Map(entries) => NetworkValue::Map(
            entries
                .into_iter()
                .map(|(key, value)| Ok((key, resolve_value(value, deferred)?)))
                .collect::<Result<_, JoinError>>()?,
        ),
        other => other,
    })
}

pub(crate) fn referent_to_ref(referent: Referent, local_peer: u32) -> Option<Ref> {
    if referent.is_null() {
        return None;
    }
    if referent.instance != 0
        && (local_peer == 0 || referent.peer == local_peer)
        && let Some(referent) = Ref::new(u64::from(referent.instance))
    {
        return Some(referent);
    }
    Ref::new((u64::from(referent.peer) << 32) | u64::from(referent.instance))
}

fn write_f32(writer: &mut Writer, value: f32) {
    writer.u32_be(value.to_bits());
}

fn write_vector2(writer: &mut Writer, value: Vector2) {
    write_f32(writer, value.x);
    write_f32(writer, value.y);
}

fn read_vector3(reader: &mut Reader<'_>) -> Result<Vector3, JoinError> {
    Ok(Vector3::new(
        f32::from_bits(reader.u32_be()?),
        f32::from_bits(reader.u32_be()?),
        f32::from_bits(reader.u32_be()?),
    ))
}

fn write_vector3(writer: &mut Writer, value: Vector3) {
    write_f32(writer, value.x);
    write_f32(writer, value.y);
    write_f32(writer, value.z);
}

fn write_vector3int16(writer: &mut Writer, value: Vector3int16) {
    writer
        .u16_be(value.x as u16)
        .u16_be(value.y as u16)
        .u16_be(value.z as u16);
}

fn read_vector3int16(reader: &mut Reader<'_>) -> Result<Vector3int16, JoinError> {
    Ok(Vector3int16::new(
        reader.u16_be()? as i16,
        reader.u16_be()? as i16,
        reader.u16_be()? as i16,
    ))
}

fn write_color3(writer: &mut Writer, value: Color3) {
    write_f32(writer, value.r);
    write_f32(writer, value.g);
    write_f32(writer, value.b);
}

fn read_color3(reader: &mut Reader<'_>) -> Result<Color3, JoinError> {
    Ok(Color3::new(
        f32::from_bits(reader.u32_be()?),
        f32::from_bits(reader.u32_be()?),
        f32::from_bits(reader.u32_be()?),
    ))
}

fn write_udim(writer: &mut Writer, value: UDim) {
    write_f32(writer, value.scale);
    writer.u32_be(value.offset as u32);
}

fn read_udim(reader: &mut Reader<'_>) -> Result<UDim, JoinError> {
    Ok(UDim {
        scale: f32::from_bits(reader.u32_be()?),
        offset: reader.u32_be()? as i32,
    })
}

fn write_var_bytes(writer: &mut Writer, bytes: &[u8], limit: usize) -> Result<(), JoinError> {
    if bytes.len() > limit {
        return Err(JoinError::limit("string bytes", limit));
    }
    writer.var_uint(bytes.len() as u64).bytes(bytes);
    Ok(())
}

fn write_var_utf8(writer: &mut Writer, text: &str, limit: usize) -> Result<(), JoinError> {
    write_var_bytes(writer, text.as_bytes(), limit)
}

fn read_var_bytes(reader: &mut Reader<'_>, limit: usize) -> Result<Vec<u8>, JoinError> {
    let bytes = reader.var_string(limit)?;
    Ok(bytes.to_vec())
}

fn read_var_utf8(reader: &mut Reader<'_>, limit: usize) -> Result<String, JoinError> {
    let bytes = reader.var_string(limit)?;
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|_| JoinError::InvalidUtf8)
}

/// Encodes a face set in the wire's reversed bit order.
pub fn encode_faces(faces: Faces) -> u8 {
    u8::from(faces.front)
        | (u8::from(faces.bottom) << 1)
        | (u8::from(faces.left) << 2)
        | (u8::from(faces.back) << 3)
        | (u8::from(faces.top) << 4)
        | (u8::from(faces.right) << 5)
}

/// Decodes a face set from the wire's reversed bit order.
pub fn decode_faces(bits: u32) -> Faces {
    Faces {
        front: bits & (1 << 0) != 0,
        bottom: bits & (1 << 1) != 0,
        left: bits & (1 << 2) != 0,
        back: bits & (1 << 3) != 0,
        top: bits & (1 << 4) != 0,
        right: bits & (1 << 5) != 0,
    }
}

/// Encodes an axis set in the wire's reversed bit order.
pub fn encode_axes(axes: Axes) -> u8 {
    u8::from(axes.z) | (u8::from(axes.y) << 1) | (u8::from(axes.x) << 2)
}

/// Decodes an axis set from the wire's reversed bit order.
pub fn decode_axes(bits: u32) -> Axes {
    Axes {
        x: bits & (1 << 2) != 0,
        y: bits & (1 << 1) != 0,
        z: bits & (1 << 0) != 0,
    }
}

/// The six signed axes, in the order section 9.3 indexes them.
const AXES: [[f32; 3]; 6] = [
    [1.0, 0.0, 0.0],
    [0.0, 1.0, 0.0],
    [0.0, 0.0, 1.0],
    [-1.0, 0.0, 0.0],
    [0.0, -1.0, 0.0],
    [0.0, 0.0, -1.0],
];

/// The row-major rotation for `selector`, or an error for a singular pair.
///
/// Selector `0` is not a special rotation and returns
/// [`JoinError::CFrameSelector`] when asked through this function.
pub fn special_rotation(selector: u8) -> Result<[f32; 9], JoinError> {
    if selector == 0 || selector > 36 {
        return Err(JoinError::CFrameSelector(selector));
    }
    let index = usize::from(selector - 1);
    let first = AXES[index / 6];
    let second = AXES[index % 6];
    let third = cross(first, second);
    if third == [0.0, 0.0, 0.0] {
        return Err(JoinError::SingularCFrame(selector));
    }
    Ok([
        first[0], second[0], third[0], first[1], second[1], third[1], first[2], second[2], third[2],
    ])
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// The selector naming `matrix`, when the matrix is a proper signed rotation.
pub fn special_selector(matrix: &[f32; 9]) -> Option<u8> {
    for selector in 1..=36u8 {
        let Ok(candidate) = special_rotation(selector) else {
            continue;
        };
        if candidate
            .iter()
            .zip(matrix)
            .all(|(left, right)| (*left == 0.0 && *right == 0.0) || left == right)
        {
            return Some(selector);
        }
    }
    None
}

fn write_simple_cframe(writer: &mut Writer, value: CFrame) -> Result<(), JoinError> {
    let components = value.get_components();
    write_vector3(
        writer,
        Vector3::new(components[0], components[1], components[2]),
    );
    let rotation: [f32; 9] = components[3..12].try_into().expect("nine rotation entries");
    if let Some(selector) = special_selector(&rotation) {
        writer.u8(selector);
    } else {
        writer.u8(0);
        for entry in rotation {
            write_f32(writer, entry);
        }
    }
    Ok(())
}

fn read_simple_cframe(reader: &mut Reader<'_>) -> Result<CFrame, JoinError> {
    let position = read_vector3(reader)?;
    let selector = reader.u8()?;
    let rotation = if selector == 0 {
        let mut matrix = [0.0f32; 9];
        for entry in &mut matrix {
            *entry = f32::from_bits(reader.u32_be()?);
        }
        matrix
    } else {
        special_rotation(selector)?
    };
    Ok(cframe_from_matrix(
        position,
        rotation[0],
        rotation[1],
        rotation[2],
        rotation[3],
        rotation[4],
        rotation[5],
        rotation[6],
        rotation[7],
        rotation[8],
    ))
}

fn write_complicated_cframe(writer: &mut Writer, value: CFrame) -> Result<(), JoinError> {
    let components = value.get_components();
    write_vector3(
        writer,
        Vector3::new(components[0], components[1], components[2]),
    );
    let rotation: [f32; 9] = components[3..12].try_into().expect("nine rotation entries");
    if let Some(selector) = special_selector(&rotation) {
        writer.u8(selector);
        return Ok(());
    }
    // The documented packing gives the two 17-bit component masks the same
    // bits as the two-bit mode field, so an arbitrary rotation cannot be
    // quantised and read back by the same formula. Do not silently alter the
    // caller's rotation.
    Err(unsupported(
        "ComplicatedCFrame",
        "non-special rotations cannot be quantised without changing them",
    ))
}

fn read_complicated_cframe(reader: &mut Reader<'_>) -> Result<CFrame, JoinError> {
    let position = read_vector3(reader)?;
    let selector = reader.u8()?;
    let rotation = if selector == 0 {
        let first = reader.u16_be()?;
        let second = reader.u32_be()?;
        let mode = (second >> 30) as usize;
        let c0 = sign_extend(i32::from(first), 16) as f32 / (16_383.0 * std::f32::consts::SQRT_2);
        let c1 = sign_extend(((second >> 15) & 0x1_FFFF) as i32, 17) as f32
            / (16_383.0 * std::f32::consts::SQRT_2);
        let c2 = sign_extend((second & 0x1_FFFF) as i32, 17) as f32
            / (16_383.0 * std::f32::consts::SQRT_2);
        let omitted = mode.min(3);
        let mut components = [0.0f32; 4];
        let mut provided = [c0, c1, c2].into_iter();
        for (index, slot) in components.iter_mut().enumerate() {
            if index != omitted {
                *slot = provided.next().expect("three provided components");
            }
        }
        let remainder = (1.0 - c0 * c0 - c1 * c1 - c2 * c2).max(0.0).sqrt();
        components[omitted] = remainder;
        quaternion_matrix(components)
    } else {
        special_rotation(selector)?
    };
    Ok(cframe_from_matrix(
        position,
        rotation[0],
        rotation[1],
        rotation[2],
        rotation[3],
        rotation[4],
        rotation[5],
        rotation[6],
        rotation[7],
        rotation[8],
    ))
}

fn sign_extend(value: i32, bits: u32) -> i32 {
    let shift = 32 - bits;
    (value << shift) >> shift
}

fn quaternion_matrix([w, x, y, z]: [f32; 4]) -> [f32; 9] {
    [
        1.0 - 2.0 * (y * y + z * z),
        2.0 * (x * y - w * z),
        2.0 * (x * z + w * y),
        2.0 * (x * y + w * z),
        1.0 - 2.0 * (x * x + z * z),
        2.0 * (y * z - w * x),
        2.0 * (x * z - w * y),
        2.0 * (y * z + w * x),
        1.0 - 2.0 * (x * x + y * y),
    ]
}

#[allow(clippy::too_many_arguments)]
fn cframe_from_matrix(
    position: Vector3,
    r00: f32,
    r01: f32,
    r02: f32,
    r10: f32,
    r11: f32,
    r12: f32,
    r20: f32,
    r21: f32,
    r22: f32,
) -> CFrame {
    CFrame::from_components(
        position.x, position.y, position.z, r00, r01, r02, r10, r11, r12, r20, r21, r22,
    )
}

fn encode_content(
    uri: Option<&str>,
    writer: &mut Writer,
    context: &mut ValueEncoder<'_>,
) -> Result<(), JoinError> {
    let uri = uri.unwrap_or_default();
    let mut best: Option<(usize, &str)> = None;
    for (index, prefix) in context.schema.content_prefixes().iter().enumerate() {
        if uri.starts_with(prefix.as_str()) {
            let suffix = &uri[prefix.len()..];
            if best.as_ref().is_none_or(|(best_index, _)| {
                prefix.len() > context.schema.content_prefixes()[*best_index].len()
            }) {
                best = Some((index, suffix));
            }
        }
    }
    let Some((index, suffix)) = best else {
        return Err(unsupported(
            "Content",
            "the schema has no content prefix matching the URI",
        ));
    };
    if index > 127 {
        return Err(JoinError::limit("content prefix", 128));
    }
    let base = index as u8;
    writer.u8(base << 1);
    write_var_utf8(writer, suffix, context.limits.max_string_bytes)
}

fn decode_content(
    reader: &mut Reader<'_>,
    context: &mut ValueDecoder<'_>,
) -> Result<Option<String>, JoinError> {
    let selector = reader.u8()?;
    let index = usize::from(selector >> 1);
    let Some(prefix) = context.schema.content_prefixes().get(index) else {
        return Err(JoinError::InvalidField("content prefix index"));
    };
    let suffix = if selector & 1 == 0 {
        read_var_utf8(reader, context.limits.max_string_bytes)?
    } else {
        reader.var_int()?.to_string()
    };
    let uri = format!("{prefix}{suffix}");
    Ok((!uri.is_empty()).then_some(uri))
}

fn write_optimized_string(writer: &mut Writer, text: &str, limit: usize) -> Result<(), JoinError> {
    if text.len() > limit {
        return Err(JoinError::limit("optimized string", limit));
    }
    if text.len() <= 0x7E {
        writer.u8(text.len() as u8);
    } else {
        writer.u8(0x7F).var_uint(text.len() as u64);
    }
    writer.bytes(text.as_bytes());
    Ok(())
}

fn read_optimized_string(
    reader: &mut Reader<'_>,
    limit: usize,
    schema: &JoinSchema,
) -> Result<String, JoinError> {
    let header = reader.u8()?;
    if header <= 0x7F {
        let length = if header == 0x7F {
            reader.var_uint_usize(limit)?
        } else {
            usize::from(header)
        };
        if length > limit {
            return Err(JoinError::limit("optimized string", limit));
        }
        let bytes = reader.bytes(length)?;
        return std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| JoinError::InvalidUtf8);
    }
    let index = if header & 0x7F == 0x7F {
        reader.var_uint_usize(schema.optimized_strings().len())?
    } else {
        usize::from(header & 0x7F)
    };
    schema
        .optimized_strings()
        .get(index)
        .cloned()
        .ok_or(JoinError::InvalidField("optimized string index"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn faces_and_axes_reverse_the_file_bit_order() {
        let faces = Faces {
            right: true,
            top: false,
            back: true,
            left: false,
            bottom: true,
            front: false,
        };
        assert_eq!(encode_faces(faces), 42);
        assert_eq!(decode_faces(42), faces);
        assert_eq!(
            encode_axes(Axes {
                x: true,
                y: false,
                z: true
            }),
            0b101
        );
        assert_eq!(
            decode_axes(0b101),
            Axes {
                x: true,
                y: false,
                z: true
            }
        );
    }

    #[test]
    fn special_selectors_are_proper_rotations() {
        assert_eq!(
            special_rotation(2),
            Ok([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0])
        );
        assert_eq!(
            special_selector(&special_rotation(0x20).unwrap()),
            Some(0x20)
        );
        for selector in [1, 4, 8, 11, 15, 18, 19, 22, 26, 29, 33, 36] {
            assert_eq!(
                special_rotation(selector),
                Err(JoinError::SingularCFrame(selector))
            );
        }
        assert_eq!(special_rotation(0), Err(JoinError::CFrameSelector(0)));
        assert_eq!(special_rotation(37), Err(JoinError::CFrameSelector(37)));
    }

    #[test]
    fn string_cache_round_trips_and_rejects_missing_slots() {
        let mut cache = StringCache::new();
        let mut writer = Writer::new();
        cache.encode("hello", &mut writer).unwrap();
        cache.encode("hello", &mut writer).unwrap();
        cache.encode("", &mut writer).unwrap();
        cache.encode("world", &mut writer).unwrap();
        let bytes = writer.into_inner();
        let mut reader = Reader::new(&bytes);
        let mut decoder = StringCache::new();
        assert_eq!(decoder.decode(&mut reader, 1024), Ok("hello".to_owned()));
        assert_eq!(decoder.decode(&mut reader, 1024), Ok("hello".to_owned()));
        assert_eq!(decoder.decode(&mut reader, 1024), Ok(String::new()));
        assert_eq!(decoder.decode(&mut reader, 1024), Ok("world".to_owned()));
        assert!(reader.is_empty());

        let mut reader = Reader::new(&[0x02]);
        let mut empty = StringCache::new();
        assert_eq!(
            empty.decode(&mut reader, 1024),
            Err(JoinError::MissingStringSlot(2))
        );
    }

    #[test]
    fn deferred_table_keeps_first_use_order() {
        let mut table = DeferredStrings::new();
        let first = table.insert(b"a");
        let second = table.insert(b"b");
        assert_eq!(table.insert(b"a"), first);
        assert_eq!(table.pending().len(), 2);
        assert_eq!(table.pending()[0].0, first);
        assert_eq!(table.pending()[1].0, second);
        table.mark_flushed();
        assert!(table.pending().is_empty());
        assert_eq!(
            table.resolve(first, b"a".to_vec()),
            Err(JoinError::DuplicateResolution(first))
        );
    }

    #[test]
    fn complicated_cframe_special_rotation_round_trips() {
        let frame =
            CFrame::from_components(1.0, 2.0, 3.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0, -1.0, 0.0, 0.0);
        let mut writer = Writer::new();
        write_complicated_cframe(&mut writer, frame).unwrap();
        let bytes = writer.into_inner();
        let mut reader = Reader::new(&bytes);
        assert_eq!(read_complicated_cframe(&mut reader), Ok(frame));
    }

    #[test]
    fn simple_cframe_full_matrix_round_trips() {
        let frame = CFrame::from_components(
            4.0, 5.0, 6.0, 0.3, -0.4, 0.5, 0.6, 0.7, -0.8, 0.9, -0.1, 0.2,
        );
        let mut writer = Writer::new();
        write_simple_cframe(&mut writer, frame).unwrap();
        let bytes = writer.into_inner();
        let mut reader = Reader::new(&bytes);
        assert_eq!(read_simple_cframe(&mut reader), Ok(frame));
    }

    #[test]
    fn nested_containers_round_trip() {
        let schema = JoinSchema::default();
        let limits = NetValueLimits::DEFAULT;
        let value = NetworkValue::Tuple(vec![
            NetworkValue::Nil,
            NetworkValue::Array(vec![
                NetworkValue::Int32(7),
                NetworkValue::String("x".to_owned()),
            ]),
            NetworkValue::Dictionary(vec![("k".to_owned(), NetworkValue::Bool(true))]),
            NetworkValue::Map(vec![("m".to_owned(), NetworkValue::Float64(1.5))]),
            NetworkValue::Enum {
                enum_id: Some(0),
                value: 3,
            },
        ]);
        let mut deferred = DeferredStrings::new();
        let mut strings = StringCache::new();
        let mut writer = Writer::new();
        let mut encoder = ValueEncoder {
            schema: &schema,
            limits: &limits,
            mode: ValueMode::Join,
            deferred: &mut deferred,
            strings: Some(&mut strings),
            depth: 0,
        };
        encode_value(&value, WireType::TUPLE, &mut writer, &mut encoder).unwrap();
        let bytes = writer.into_inner();
        let mut reader = Reader::new(&bytes);
        let mut deferred = DeferredStrings::new();
        let mut strings = StringCache::new();
        let mut decoder = ValueDecoder {
            schema: &schema,
            limits: &limits,
            mode: ValueMode::Join,
            deferred: &mut deferred,
            strings: Some(&mut strings),
            depth: 0,
        };
        assert_eq!(
            decode_value(WireType::TUPLE, &mut reader, &mut decoder).unwrap(),
            value
        );
        assert!(reader.is_empty());
    }

    #[test]
    fn every_tag_is_typed_and_unknown_tags_are_rejected() {
        let schema = JoinSchema::default();
        let limits = NetValueLimits::DEFAULT;
        for tag in 0..=u8::MAX {
            let mut bytes = [0u8; 32];
            bytes[0] = tag;
            let mut reader = Reader::new(&bytes);
            let mut deferred = DeferredStrings::new();
            let mut strings = StringCache::new();
            let mut context = ValueDecoder {
                schema: &schema,
                limits: &limits,
                mode: ValueMode::Join,
                deferred: &mut deferred,
                strings: Some(&mut strings),
                depth: 0,
            };
            let result = decode_tagged(&mut reader, &mut context);
            if WireType::new(tag).is_known() {
                // A known tag either decodes from the zero filler or reports
                // a structural error; neither may panic or loop.
                let _ = result;
            } else {
                assert_eq!(result, Err(JoinError::UnknownWireType(tag)));
            }
        }
    }

    #[test]
    fn tags_blob_round_trips() {
        let tags = vec!["red".to_owned(), "blue".to_owned()];
        assert_eq!(decode_tags(&encode_tags(&tags)).unwrap(), tags);
    }
}
