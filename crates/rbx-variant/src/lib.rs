//! Property values: the `Variant` enum every property, attribute and serialized value is stored as,
//! plus the non-geometric value types and the instance identifier `Ref`.

use std::collections::BTreeMap;
use std::num::NonZeroU64;
use std::sync::Arc;

pub use rbx_math::{
    Axes, BrickColor, CFrame, Color3, ColorSequence, Faces, NumberRange, NumberSequence, Ray, Rect,
    Region3, Region3int16, UDim, UDim2, Vector2, Vector2int16, Vector3, Vector3int16,
};

/// Identifies one instance. Never zero; a null reference is `Option<Ref>::None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Ref(NonZeroU64);

impl Ref {
    /// Wraps a raw identifier; `None` for zero.
    pub const fn new(raw: u64) -> Option<Self> {
        match NonZeroU64::new(raw) {
            Some(id) => Some(Self(id)),
            None => None,
        }
    }

    /// The raw identifier.
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

/// An immutable, cheaply cloned byte blob deduplicated across instances.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct SharedString(Arc<[u8]>);

impl SharedString {
    /// Wraps the bytes.
    pub fn new(bytes: impl Into<Arc<[u8]>>) -> Self {
        Self(bytes.into())
    }

    /// The bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// A colour stored as three bytes, as some properties serialize it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Color3uint8 {
    /// Red.
    pub r: u8,
    /// Green.
    pub g: u8,
    /// Blue.
    pub b: u8,
}

/// The identity value assigned to an instance when it is saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct UniqueId {
    /// Per-session counter.
    pub index: u32,
    /// Creation time component.
    pub time: u32,
    /// Random component.
    pub random: i64,
}

/// Font style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FontStyle {
    /// Upright.
    #[default]
    Normal,
    /// Slanted.
    Italic,
}

/// A font face reference.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Font {
    /// Font family asset URI.
    pub family: String,
    /// Weight, 100..=900.
    pub weight: u16,
    /// Style.
    pub style: FontStyle,
    /// Resolved face asset, when the file carries one.
    pub cached_face_id: Option<String>,
}

/// Custom physical material properties.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CustomPhysicalProperties {
    /// Mass per unit volume.
    pub density: f32,
    /// Friction coefficient.
    pub friction: f32,
    /// Restitution.
    pub elasticity: f32,
    /// Friction blending weight.
    pub friction_weight: f32,
    /// Elasticity blending weight.
    pub elasticity_weight: f32,
    /// Acoustic absorption, `0.0..=1.0`. A file that omits the field reads `1.0`.
    pub acoustic_absorption: f32,
}

impl Default for CustomPhysicalProperties {
    fn default() -> Self {
        Self {
            density: 0.0,
            friction: 0.0,
            elasticity: 0.0,
            friction_weight: 0.0,
            elasticity_weight: 0.0,
            acoustic_absorption: 1.0,
        }
    }
}

/// One key and opaque byte payload of an [`AssetContentMap`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetContentMapEntry {
    /// Map key, unique within its map.
    pub key: String,
    /// Opaque payload bytes.
    pub data: Vec<u8>,
}

/// A map of asset keys to opaque payloads, optionally backed by a bundle asset.
///
/// The XML format can only carry the inline entries. The binary format can also
/// carry a bundle asset id, whose string is preserved as written.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AssetContentMap {
    /// Bundle asset id, as the decimal digits stored in the file.
    pub bundle_asset_id: Option<String>,
    /// Inline entries in wire order. Keys are unique; a reader keeps the first
    /// entry for a repeated key.
    pub entries: Vec<AssetContentMapEntry>,
}

impl AssetContentMap {
    /// Whether the map has neither a bundle id nor any inline entry.
    pub fn is_empty(&self) -> bool {
        self.bundle_asset_id.is_none() && self.entries.is_empty()
    }

    /// The payload for `key`, if present.
    pub fn get(&self, key: &str) -> Option<&[u8]> {
        self.entries
            .iter()
            .find(|entry| entry.key == key)
            .map(|entry| entry.data.as_slice())
    }
}

/// A content reference: nothing, a URI, or an in-memory object.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Content {
    /// No content.
    #[default]
    None,
    /// An asset URI such as `rbxassetid://123`.
    Uri(String),
    /// An object held in memory.
    Object(Ref),
}

/// Instance attributes, keyed by name.
pub type Attributes = BTreeMap<String, Variant>;

macro_rules! variants {
    ($($(#[$doc:meta])* $name:ident($ty:ty),)*) => {
        /// Any property, attribute or serialized value.
        #[derive(Debug, Clone, PartialEq)]
        #[non_exhaustive]
        pub enum Variant {
            $($(#[$doc])* $name($ty),)*
        }

        /// The type tag of a [`Variant`].
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum VariantType {
            $($(#[$doc])* $name,)*
        }

        impl Variant {
            /// This value's type tag.
            pub fn ty(&self) -> VariantType {
                match self {
                    $(Self::$name(_) => VariantType::$name,)*
                }
            }
        }

        $(impl From<$ty> for Variant {
            fn from(value: $ty) -> Self {
                Self::$name(value)
            }
        })*
    };
}

variants! {
    /// Boolean.
    Bool(bool),
    /// 32-bit integer.
    Int32(i32),
    /// 64-bit integer.
    Int64(i64),
    /// 32-bit float.
    Float32(f32),
    /// 64-bit float.
    Float64(f64),
    /// UTF-8 text.
    String(String),
    /// Arbitrary bytes.
    BinaryString(Vec<u8>),
    /// Script source text.
    ProtectedString(ProtectedString),
    /// Content reference.
    Content(Content),
    /// Legacy content URI.
    ContentId(ContentId),
    /// Axis set.
    Axes(Axes),
    /// Face set.
    Faces(Faces),
    /// Palette colour.
    BrickColor(BrickColor),
    /// Coordinate frame.
    CFrame(CFrame),
    /// Optional coordinate frame.
    OptionalCFrame(Option<CFrame>),
    /// Float colour.
    Color3(Color3),
    /// Byte colour.
    Color3uint8(Color3uint8),
    /// Colour gradient.
    ColorSequence(ColorSequence),
    /// Number gradient.
    NumberSequence(NumberSequence),
    /// Number interval.
    NumberRange(NumberRange),
    /// Enum item value.
    Enum(EnumValue),
    /// Font face.
    Font(Font),
    /// Physical properties; `None` means material defaults.
    PhysicalProperties(Option<CustomPhysicalProperties>),
    /// Ray.
    Ray(Ray),
    /// 2D rectangle.
    Rect(Rect),
    /// Instance reference; `None` is nil.
    Ref(Option<Ref>),
    /// Float box.
    Region3(Region3),
    /// Integer box.
    Region3int16(Region3int16),
    /// Deduplicated blob.
    SharedString(SharedString),
    /// Deduplicated blob referenced by the network asset cache.
    NetAssetRef(NetAssetRef),
    /// Key-to-bytes asset map.
    AssetContentMap(AssetContentMap),
    /// UI dimension.
    UDim(UDim),
    /// 2D UI dimension.
    UDim2(UDim2),
    /// Saved identity.
    UniqueId(UniqueId),
    /// 2D vector.
    Vector2(Vector2),
    /// 2D int16 vector.
    Vector2int16(Vector2int16),
    /// 3D vector.
    Vector3(Vector3),
    /// 3D int16 vector.
    Vector3int16(Vector3int16),
    /// Script capability bitset.
    SecurityCapabilities(SecurityCapabilities),
    /// CollectionService tags.
    Tags(Tags),
    /// Attribute map.
    Attributes(Attributes),
}

macro_rules! newtypes {
    ($($(#[$doc:meta])* $name:ident($ty:ty);)*) => {$(
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
        pub struct $name(pub $ty);
    )*};
}

newtypes! {
    /// Script source text, distinct from plain strings in files.
    ProtectedString(String);
    /// A legacy content URI.
    ContentId(String);
    /// Deduplicated blob referenced by the network asset cache.
    NetAssetRef(SharedString);
    /// The numeric value of an enum item.
    EnumValue(u32);
    /// A script capability bitset.
    SecurityCapabilities(u64);
    /// An ordered list of tag names.
    Tags(Vec<String>);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ref_rejects_zero() {
        assert_eq!(Ref::new(0), None);
        assert_eq!(Ref::new(7).map(Ref::get), Some(7));
    }

    #[test]
    fn newtypes_keep_distinct_variant_types() {
        assert_eq!(Variant::from(String::from("a")).ty(), VariantType::String);
        assert_eq!(
            Variant::from(ProtectedString("a".into())).ty(),
            VariantType::ProtectedString
        );
        assert_eq!(
            Variant::from(NetAssetRef(SharedString::new(b"a".to_vec()))).ty(),
            VariantType::NetAssetRef
        );
    }

    #[test]
    fn asset_content_map_models_bundle_and_ordered_entries() {
        let map = AssetContentMap {
            bundle_asset_id: Some("123".to_owned()),
            entries: vec![
                AssetContentMapEntry {
                    key: "a".to_owned(),
                    data: vec![0, 1, 2],
                },
                AssetContentMapEntry {
                    key: "b".to_owned(),
                    data: Vec::new(),
                },
            ],
        };
        assert!(!map.is_empty());
        assert_eq!(map.get("a"), Some(&[0, 1, 2][..]));
        assert_eq!(map.get("missing"), None);
        assert_eq!(
            Variant::AssetContentMap(map).ty(),
            VariantType::AssetContentMap
        );
        assert!(AssetContentMap::default().is_empty());
    }

    #[test]
    fn custom_physical_properties_default_acoustic_absorption_is_one() {
        assert_eq!(CustomPhysicalProperties::default().acoustic_absorption, 1.0);
    }
}
