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
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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
#[derive(Debug, Clone, Copy, PartialEq, Default)]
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
    }
}
