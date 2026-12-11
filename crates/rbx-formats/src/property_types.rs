//! The property-type descriptor interface shared by the file readers and writers.

/// Answers whether a class exists and, if so, the serialized type of its properties.
///
/// Implementations are expected to describe only serializable properties: returning `None` for a
/// property the class knows but does not serialize makes a descriptor-first reader skip it. This
/// is the integration point for the reflection database; the format modules do not depend on
/// `rbx-reflection`.
pub trait PropertyTypes {
    /// Returns whether `class` is known to the metadata database.
    fn knows_class(&self, class: &str) -> bool;

    /// Returns the serialized type of `property` on `class`, or `None` when the class has no such
    /// serializable property.
    fn property_type(&self, class: &str, property: &str) -> Option<PropertyType>;
}

/// A [`PropertyTypes`] provider that knows no classes, forcing tag-fallback decoding.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoPropertyTypes;

impl PropertyTypes for NoPropertyTypes {
    fn knows_class(&self, _class: &str) -> bool {
        false
    }

    fn property_type(&self, _class: &str, _property: &str) -> Option<PropertyType> {
        None
    }
}

/// A property type as it appears in reflection metadata and the file formats.
///
/// The variant names are engine type names; use [`PropertyType::canonical_tag`] for the XML
/// element tag the writer emits and [`PropertyType::from_tag`] for the XML reader's fallback
/// mapping. The binary reader uses the type only to choose a value carrier whose wire encoding is
/// otherwise shared, such as `String`, `ContentId` and `ProtectedString`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PropertyType {
    /// Boolean.
    Bool,
    /// Signed 32-bit integer.
    Int32,
    /// Signed 64-bit integer.
    Int64,
    /// 32-bit float.
    Float32,
    /// 64-bit float.
    Float64,
    /// Text string.
    String,
    /// Script source text.
    ProtectedString,
    /// Enum item numeric value.
    Enum,
    /// Palette colour number.
    BrickColor,
    /// Opaque Base64 bytes.
    BinaryString,
    /// Key into the file's shared-string table.
    SharedString,
    /// Key into the file's shared-string table, with the engine's `NetAssetRef` type.
    NetAssetRef,
    /// Legacy content URI.
    ContentId,
    /// Content: none, URI or object reference.
    Content,
    /// Instance reference.
    Ref,
    /// Two floats.
    Vector2,
    /// Three floats.
    Vector3,
    /// Two signed 16-bit integers.
    Vector2int16,
    /// Three signed 16-bit integers.
    Vector3int16,
    /// Position and row-major rotation.
    CFrame,
    /// Three floats.
    Color3,
    /// Packed `0xFFRRGGBB` colour.
    Color3uint8,
    /// Two floats.
    NumberRange,
    /// Number keypoints.
    NumberSequence,
    /// Colour keypoints.
    ColorSequence,
    /// Scale and offset.
    UDim,
    /// Two scales and two offsets.
    UDim2,
    /// Two 2D vectors.
    Rect,
    /// Origin and direction.
    Ray,
    /// Three-bit axis set.
    Axes,
    /// Six-bit face set.
    Faces,
    /// Font family, weight, style and optional cached face.
    Font,
    /// Custom physical material values.
    PhysicalProperties,
    /// Saved identity.
    UniqueId,
    /// Script capability bitset.
    SecurityCapabilities,
    /// Optional coordinate frame.
    OptionalCFrame,
    /// Key-to-bytes asset map.
    AssetContentMap,
}

impl PropertyType {
    /// The XML element tag this project writes for the type.
    pub const fn canonical_tag(self) -> &'static str {
        match self {
            Self::Bool => "bool",
            Self::Int32 => "int",
            Self::Int64 => "int64",
            Self::Float32 => "float",
            Self::Float64 => "double",
            Self::String => "string",
            Self::ProtectedString => "ProtectedString",
            Self::Enum => "token",
            Self::BrickColor => "int",
            Self::BinaryString => "BinaryString",
            Self::SharedString => "SharedString",
            Self::NetAssetRef => "NetAssetRef",
            Self::ContentId => "ContentId",
            Self::Content => "Content",
            Self::Ref => "Ref",
            Self::Vector2 => "Vector2",
            Self::Vector3 => "Vector3",
            Self::Vector2int16 => "Vector2int16",
            Self::Vector3int16 => "Vector3int16",
            Self::CFrame => "CoordinateFrame",
            Self::Color3 => "Color3",
            Self::Color3uint8 => "Color3uint8",
            Self::NumberRange => "NumberRange",
            Self::NumberSequence => "NumberSequence",
            Self::ColorSequence => "ColorSequence",
            Self::UDim => "UDim",
            Self::UDim2 => "UDim2",
            Self::Rect => "Rect2D",
            Self::Ray => "Ray",
            Self::Axes => "Axes",
            Self::Faces => "Faces",
            Self::Font => "Font",
            Self::PhysicalProperties => "PhysicalProperties",
            Self::UniqueId => "UniqueId",
            Self::SecurityCapabilities => "SecurityCapabilities",
            Self::OptionalCFrame => "OptionalCoordinateFrame",
            Self::AssetContentMap => "AssetContentMap",
        }
    }

    /// Maps an XML element tag to the type used when no descriptor is available.
    ///
    /// Returns `None` for tags that are not part of the documented wire format. The mapping is
    /// case-sensitive, and `int` maps to [`PropertyType::Int32`] because a bare `int` element can
    /// only be a 32-bit integer without a descriptor.
    pub fn from_tag(tag: &str) -> Option<Self> {
        Some(match tag {
            "bool" => Self::Bool,
            "int" => Self::Int32,
            "int64" => Self::Int64,
            "float" => Self::Float32,
            "double" => Self::Float64,
            "string" => Self::String,
            "ProtectedString" => Self::ProtectedString,
            "token" => Self::Enum,
            "BrickColor" => Self::BrickColor,
            "BinaryString" => Self::BinaryString,
            "SharedString" => Self::SharedString,
            "NetAssetRef" => Self::NetAssetRef,
            "ContentId" => Self::ContentId,
            "Content" => Self::Content,
            "Ref" => Self::Ref,
            "Vector2" => Self::Vector2,
            "Vector3" => Self::Vector3,
            "Vector2int16" => Self::Vector2int16,
            "Vector3int16" => Self::Vector3int16,
            "CoordinateFrame" => Self::CFrame,
            "Color3" => Self::Color3,
            "Color3uint8" => Self::Color3uint8,
            "NumberRange" => Self::NumberRange,
            "NumberSequence" => Self::NumberSequence,
            "ColorSequence" => Self::ColorSequence,
            "UDim" => Self::UDim,
            "UDim2" => Self::UDim2,
            "Rect2D" => Self::Rect,
            "Ray" => Self::Ray,
            "Axes" => Self::Axes,
            "Faces" => Self::Faces,
            "Font" => Self::Font,
            "PhysicalProperties" => Self::PhysicalProperties,
            "UniqueId" => Self::UniqueId,
            "SecurityCapabilities" => Self::SecurityCapabilities,
            "OptionalCoordinateFrame" => Self::OptionalCFrame,
            "AssetContentMap" => Self::AssetContentMap,
            _ => return None,
        })
    }
}
