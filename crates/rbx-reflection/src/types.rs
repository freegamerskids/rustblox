//! Descriptor types stored in the reflection database.
//!
//! These types are wire-compatible with the committed database produced by
//! `rbx-reflection-gen`: adding, removing or reordering an enum variant or a
//! struct field changes the on-disk format, so the format version in
//! [`Provenance`] must be bumped at the same time.

use rbx_math::{ColorSequence, ColorSequenceKeypoint, NumberSequenceKeypoint};
use rbx_variant::{
    Axes, CFrame, Color3, Content, ContentId, EnumValue, Faces, NumberRange, NumberSequence,
    ProtectedString, Ray, Rect, UDim, UDim2, Variant, VariantType, Vector2, Vector3, Vector3int16,
};
use serde::{Deserialize, Serialize};

/// The database format version understood by this crate.
pub const FORMAT_VERSION: u16 = 3;

/// Where the committed database came from.
///
/// The database is generated from a `Full-API-Dump.json` file published by the
/// `MaximumADHD/Roblox-Client-Tracker` mirror at a pinned commit. The raw dump
/// is never committed; only this generated database and its provenance are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provenance {
    /// On-disk database format version.
    pub format_version: u16,
    /// Commit of the tracker repository the source dump was taken from.
    pub tracker_commit: String,
    /// Client version the tracker commit corresponds to.
    pub client_version: String,
}

impl Provenance {
    /// Builds provenance for the current format version.
    pub fn new(tracker_commit: impl Into<String>, client_version: impl Into<String>) -> Self {
        Self {
            format_version: FORMAT_VERSION,
            tracker_commit: tracker_commit.into(),
            client_version: client_version.into(),
        }
    }
}

/// A class-level behavioural tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ClassTag {
    /// Scripts may not construct the class through the instance constructor.
    NotCreatable,
    /// The class is a data-model singleton service.
    Service,
    /// Instances of the class do not replicate across the network.
    NotReplicated,
    /// Explorer-style tooling hides the class.
    NotBrowsable,
    /// The class is deprecated for new work.
    Deprecated,
    /// Historical replication marker; stored but not interpreted yet.
    PlayerReplicated,
    /// Historical settings marker; stored but not interpreted yet.
    Settings,
    /// Historical user-settings marker; stored but not interpreted yet.
    UserSettings,
}

/// A property-level access or serialization tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum PropertyTag {
    /// Scripts cannot assign the property through property syntax.
    ReadOnly,
    /// Scripts cannot read the property through property syntax.
    WriteOnly,
    /// Scripts cannot read or write the property through property syntax.
    NotScriptable,
    /// The property is not replicated through ordinary property replication.
    NotReplicated,
    /// The property is deprecated for new work.
    Deprecated,
    /// The property is intended for internal tooling.
    Hidden,
    /// Property browsers hide the property.
    NotBrowsable,
}

/// A tag on a function, event or callback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum MemberTag {
    /// The member may yield.
    CanYield,
    /// The member may not yield.
    NoYield,
    /// The member yields (legacy spelling).
    Yields,
    /// The member runs under a custom Luau state.
    CustomLuaState,
    /// The member is deprecated for new work.
    Deprecated,
    /// The member is intended for internal tooling.
    Hidden,
    /// Tooling hides the member.
    NotBrowsable,
    /// The member is not replicated.
    NotReplicated,
}

/// A tag on an enumeration itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum EnumTag {
    /// The enumeration is deprecated for new work.
    Deprecated,
}

/// A tag on one enumeration item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum EnumItemTag {
    /// The item is deprecated for new work.
    Deprecated,
    /// Tooling hides the item.
    NotBrowsable,
}

/// A normalised member security label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Security {
    /// No extra privilege is required.
    None,
    /// The caller must be a plugin.
    Plugin,
    /// The caller must be a local user such as the command bar.
    LocalUser,
    /// The caller must be Roblox script code.
    RobloxScript,
    /// The caller must be engine code.
    RobloxEngine,
    /// The member is not accessible through any script identity.
    NotAccessible,
}

/// The type of a value a property stores.
///
/// Where the source type maps to one of the `rbx_variant` value tags the
/// mapped tag is exposed; otherwise the source spelling is kept so callers can
/// report the gap instead of guessing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PropertyValueType {
    /// The property stores values of this `rbx_variant` tag.
    Variant(VariantType),
    /// The property's values have no `rbx_variant` mapping.
    Unsupported(UnsupportedType),
}

/// A source type that has no `rbx_variant` representation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsupportedType {
    /// Source type category, for example `DataType` or `Group`.
    pub category: String,
    /// Source type name, for example `TweenInfo`.
    pub name: String,
}

/// A serialized property name that differs from the canonical property name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SerializedForm {
    /// Name used inside place and model files.
    pub name: String,
    /// Canonical property that receives the loaded value.
    pub target: String,
    /// Type used by the stored representation.
    pub value_type: PropertyValueType,
    /// A file reader may accept this name.
    pub can_load: bool,
    /// The engine writes this name when saving.
    pub can_save: bool,
    /// How the stored value becomes a canonical property value.
    pub conversion: SerializedConversion,
}

/// Conversion applied to a serialized form before it reaches its canonical property.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SerializedConversion {
    /// The stored type is the canonical type.
    Identity,
    /// A packed three-byte colour becomes a floating-point colour.
    Color3uint8ToColor3,
}

/// One declared property.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PropertyDescriptor {
    /// Canonical, script-visible property name.
    pub name: String,
    /// Value type of the property.
    pub value_type: PropertyValueType,
    /// Display category, for example `Data` or `Appearance`.
    pub category: Option<String>,
    /// Enumeration name when `value_type` is `Variant(Enum)`.
    pub enum_name: Option<String>,
    /// Referenced class name when `value_type` is `Variant(Ref)`.
    pub class_name: Option<String>,
    /// Security level required to read the property.
    pub read_security: Security,
    /// Security level required to write the property.
    pub write_security: Security,
    /// Access and serialization tags declared on the property.
    pub tags: Vec<PropertyTag>,
    /// A file reader may load the canonical name.
    pub can_load: bool,
    /// The engine writes the canonical name when saving.
    pub can_save: bool,
}

impl PropertyDescriptor {
    /// Whether the property carries `tag`.
    pub fn has_tag(&self, tag: PropertyTag) -> bool {
        self.tags.contains(&tag)
    }
}

/// One declared event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventDescriptor {
    /// Event name.
    pub name: String,
    /// Event arguments.
    pub parameters: Vec<Parameter>,
    /// Security level required to connect.
    pub security: Security,
    /// Tags declared on the event.
    pub tags: Vec<MemberTag>,
}

impl EventDescriptor {
    /// Whether the event carries `tag`.
    pub fn has_tag(&self, tag: MemberTag) -> bool {
        self.tags.contains(&tag)
    }
}

/// One declared function.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionDescriptor {
    /// Function name.
    pub name: String,
    /// Function arguments.
    pub parameters: Vec<Parameter>,
    /// Return values; empty for a `null` return type.
    pub returns: Vec<TypeRef>,
    /// Security level required to call.
    pub security: Security,
    /// Tags declared on the function.
    pub tags: Vec<MemberTag>,
}

impl FunctionDescriptor {
    /// Whether the function carries `tag`.
    pub fn has_tag(&self, tag: MemberTag) -> bool {
        self.tags.contains(&tag)
    }
}

/// One declared callback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallbackDescriptor {
    /// Callback name.
    pub name: String,
    /// Callback arguments.
    pub parameters: Vec<Parameter>,
    /// Return values; empty for a `null` return type.
    pub returns: Vec<TypeRef>,
    /// Security level required to assign the callback.
    pub security: Security,
    /// Tags declared on the callback.
    pub tags: Vec<MemberTag>,
}

impl CallbackDescriptor {
    /// Whether the callback carries `tag`.
    pub fn has_tag(&self, tag: MemberTag) -> bool {
        self.tags.contains(&tag)
    }
}

/// One parameter of a function, event or callback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Parameter {
    /// Parameter name.
    pub name: String,
    /// Parameter type as spelled by the source.
    pub ty: TypeRef,
    /// Whether the source supplies a default value for the parameter.
    pub optional: bool,
}

/// A type name used in a signature.
///
/// Unlike property value types, signature types cover group types such as
/// `Tuple`, `Array` and `Dictionary`, so the source category and name are kept
/// verbatim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypeRef {
    /// Source category: `Primitive`, `DataType`, `Enum`, `Class` or `Group`.
    pub category: String,
    /// Source type name.
    pub name: String,
}

/// One declared enumeration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnumDescriptor {
    /// Enumeration name.
    pub name: String,
    /// Tags declared on the enumeration.
    pub tags: Vec<EnumTag>,
    /// Items, ordered by numeric value.
    pub items: Vec<EnumItem>,
}

impl EnumDescriptor {
    /// Looks up an item by exact name.
    pub fn item(&self, name: &str) -> Option<&EnumItem> {
        self.items.iter().find(|item| item.name == name)
    }

    /// Looks up an item by numeric value.
    pub fn item_by_value(&self, value: u32) -> Option<&EnumItem> {
        self.items
            .binary_search_by_key(&value, |item| item.value)
            .ok()
            .map(|index| &self.items[index])
    }
}

/// One item of an enumeration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnumItem {
    /// Item name.
    pub name: String,
    /// Numeric value.
    pub value: u32,
    /// Tags declared on the item.
    pub tags: Vec<EnumItemTag>,
}

/// A typed default value of a property.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum DefaultValue {
    /// Boolean default.
    Bool(bool),
    /// 32-bit integer default.
    Int32(i32),
    /// 64-bit integer default.
    Int64(i64),
    /// 32-bit float default.
    Float32(f32),
    /// 64-bit float default.
    Float64(f64),
    /// UTF-8 string default.
    String(String),
    /// Arbitrary binary default.
    BinaryString(Vec<u8>),
    /// Script source default.
    ProtectedString(String),
    /// Legacy content URI default.
    ContentId(String),
    /// 2D vector default.
    Vector2(f32, f32),
    /// 3D vector default.
    Vector3(f32, f32, f32),
    /// 2D int16 vector default.
    Vector3int16(i16, i16, i16),
    /// Floating-point colour default.
    Color3(f32, f32, f32),
    /// Colour-sequence default, as `(time, red, green, blue)` keypoints.
    ColorSequence(Vec<[f32; 4]>),
    /// Coordinate-frame default, position followed by the row-major rotation.
    CFrame([f32; 12]),
    /// UI dimension default.
    UDim { scale: f32, offset: f32 },
    /// 2D UI dimension default.
    UDim2 {
        x_scale: f32,
        x_offset: f32,
        y_scale: f32,
        y_offset: f32,
    },
    /// Number range default.
    NumberRange { min: f32, max: f32 },
    /// Number sequence default, as `(time, value, envelope)` keypoints.
    NumberSequence(Vec<[f32; 3]>),
    /// Rectangle default.
    Rect {
        min_x: f32,
        min_y: f32,
        max_x: f32,
        max_y: f32,
    },
    /// Ray default.
    Ray {
        origin: [f32; 3],
        direction: [f32; 3],
    },
    /// Axis-set default.
    Axes { x: bool, y: bool, z: bool },
    /// Face-set default.
    Faces {
        right: bool,
        top: bool,
        back: bool,
        left: bool,
        bottom: bool,
        front: bool,
    },
    /// A physical-properties property that uses material defaults.
    PhysicalPropertiesDefault,
    /// Enumeration-item default.
    Enum {
        /// Enumeration name.
        enumeration: String,
        /// Item name.
        item: String,
        /// Numeric item value.
        value: u32,
    },
}

impl DefaultValue {
    /// Converts the stored default to an engine property value.
    ///
    /// Returns `None` when the stored data cannot form a valid value, which
    /// cannot happen for a database produced by the generator.
    pub fn to_variant(&self) -> Option<Variant> {
        Some(match self {
            Self::Bool(value) => Variant::Bool(*value),
            Self::Int32(value) => Variant::Int32(*value),
            Self::Int64(value) => Variant::Int64(*value),
            Self::Float32(value) => Variant::Float32(*value),
            Self::Float64(value) => Variant::Float64(*value),
            Self::String(value) => Variant::String(value.clone()),
            Self::BinaryString(value) => Variant::BinaryString(value.clone()),
            Self::ProtectedString(value) => {
                Variant::ProtectedString(ProtectedString(value.clone()))
            }
            Self::ContentId(value) => Variant::ContentId(ContentId(value.clone())),
            Self::Vector2(x, y) => Variant::Vector2(Vector2::new(*x, *y)),
            Self::Vector3(x, y, z) => Variant::Vector3(Vector3::new(*x, *y, *z)),
            Self::Vector3int16(x, y, z) => Variant::Vector3int16(Vector3int16::new(*x, *y, *z)),
            Self::Color3(r, g, b) => Variant::Color3(Color3::new(*r, *g, *b)),
            Self::ColorSequence(points) => {
                let mut keypoints = Vec::with_capacity(points.len());
                for [time, red, green, blue] in points {
                    keypoints.push(
                        ColorSequenceKeypoint::new(*time, Color3::new(*red, *green, *blue)).ok()?,
                    );
                }
                Variant::ColorSequence(ColorSequence::from_keypoints(keypoints).ok()?)
            }
            Self::CFrame(components) => Variant::CFrame(CFrame::from_components(
                components[0],
                components[1],
                components[2],
                components[3],
                components[4],
                components[5],
                components[6],
                components[7],
                components[8],
                components[9],
                components[10],
                components[11],
            )),
            Self::UDim { scale, offset } => Variant::UDim(UDim::new(*scale, *offset)),
            Self::UDim2 {
                x_scale,
                x_offset,
                y_scale,
                y_offset,
            } => Variant::UDim2(UDim2::new(*x_scale, *x_offset, *y_scale, *y_offset)),
            Self::NumberRange { min, max } => {
                Variant::NumberRange(NumberRange::try_new(*min, *max).ok()?)
            }
            Self::NumberSequence(points) => {
                let mut keypoints = Vec::with_capacity(points.len());
                for [time, value, envelope] in points {
                    keypoints.push(
                        NumberSequenceKeypoint::new_with_envelope(*time, *value, *envelope).ok()?,
                    );
                }
                Variant::NumberSequence(NumberSequence::from_keypoints(keypoints).ok()?)
            }
            Self::Rect {
                min_x,
                min_y,
                max_x,
                max_y,
            } => Variant::Rect(Rect::from_corners(*min_x, *min_y, *max_x, *max_y)),
            Self::Ray { origin, direction } => Variant::Ray(Ray::new(
                Vector3::new(origin[0], origin[1], origin[2]),
                Vector3::new(direction[0], direction[1], direction[2]),
            )),
            Self::Axes { x, y, z } => Variant::Axes(Axes {
                x: *x,
                y: *y,
                z: *z,
            }),
            Self::Faces {
                right,
                top,
                back,
                left,
                bottom,
                front,
            } => Variant::Faces(Faces {
                right: *right,
                top: *top,
                back: *back,
                left: *left,
                bottom: *bottom,
                front: *front,
            }),
            Self::PhysicalPropertiesDefault => Variant::PhysicalProperties(None),
            Self::Enum { value, .. } => Variant::Enum(EnumValue(*value)),
        })
    }

    /// The `rbx_variant` tag of the value this default produces.
    pub fn ty(&self) -> VariantType {
        match self {
            Self::Bool(_) => VariantType::Bool,
            Self::Int32(_) => VariantType::Int32,
            Self::Int64(_) => VariantType::Int64,
            Self::Float32(_) => VariantType::Float32,
            Self::Float64(_) => VariantType::Float64,
            Self::String(_) => VariantType::String,
            Self::BinaryString(_) => VariantType::BinaryString,
            Self::ProtectedString(_) => VariantType::ProtectedString,
            Self::ContentId(_) => VariantType::ContentId,
            Self::Vector2(..) => VariantType::Vector2,
            Self::Vector3(..) => VariantType::Vector3,
            Self::Vector3int16(..) => VariantType::Vector3int16,
            Self::Color3(..) => VariantType::Color3,
            Self::ColorSequence(_) => VariantType::ColorSequence,
            Self::CFrame(_) => VariantType::CFrame,
            Self::UDim { .. } => VariantType::UDim,
            Self::UDim2 { .. } => VariantType::UDim2,
            Self::NumberRange { .. } => VariantType::NumberRange,
            Self::NumberSequence(_) => VariantType::NumberSequence,
            Self::Rect { .. } => VariantType::Rect,
            Self::Ray { .. } => VariantType::Ray,
            Self::Axes { .. } => VariantType::Axes,
            Self::Faces { .. } => VariantType::Faces,
            Self::PhysicalPropertiesDefault => VariantType::PhysicalProperties,
            Self::Enum { .. } => VariantType::Enum,
        }
    }
}

/// Where one explicit default override came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DefaultSource {
    /// A `Default` field published by the pinned `Full-API-Dump.json`.
    Dump,
    /// A documented property value in the Roblox Creator Documentation
    /// (CC BY 4.0), pinned by repository revision.
    CreatorDocs {
        /// Page reference, for example `BasePart#CanCollide`.
        page: String,
        /// `Roblox/creator-docs` commit the page was read from.
        revision: String,
    },
    /// A value observed in an official `Roblox/rbx-test-files` fixture
    /// (MIT), pinned by repository revision.
    Fixture {
        /// Fixture path inside the repository.
        path: String,
        /// `Roblox/rbx-test-files` commit the fixture was read from.
        revision: String,
    },
}

/// How [`ReflectionDatabase::default_value`] resolved a property default.
///
/// [`ReflectionDatabase::default_value`]: crate::ReflectionDatabase::default_value
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DefaultKind {
    /// An explicit default published by the pinned API dump.
    Dump,
    /// An explicit curated default with a Creator Docs or fixture citation.
    Curated,
    /// No explicit default; the property's type-zero value was used.
    ZeroFallback,
    /// No explicit default; `Name` used the queried class name.
    Name,
}

/// One explicit default override declared on a class.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DefaultOverride {
    /// Canonical property name the override applies to.
    pub property: String,
    /// Typed value the property receives.
    pub value: DefaultValue,
    /// Public source of the value.
    pub source: DefaultSource,
}

/// One class descriptor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClassDescriptor {
    /// Canonical class name.
    pub name: String,
    /// Immediate superclass; `None` only for the hierarchy root.
    pub superclass: Option<String>,
    /// Tags declared on this class only; tags are not inherited.
    pub tags: Vec<ClassTag>,
    /// Properties declared on this class only.
    pub properties: Vec<PropertyDescriptor>,
    /// Events declared on this class only.
    pub events: Vec<EventDescriptor>,
    /// Functions declared on this class only.
    pub functions: Vec<FunctionDescriptor>,
    /// Callbacks declared on this class only.
    pub callbacks: Vec<CallbackDescriptor>,
    /// Serialized-name aliases declared on this class only.
    pub serialized_forms: Vec<SerializedForm>,
    /// Default overrides declared on this class, sorted by property name.
    pub defaults: Vec<DefaultOverride>,
}

impl ClassDescriptor {
    /// Whether the class carries `tag`.
    pub fn has_tag(&self, tag: ClassTag) -> bool {
        self.tags.contains(&tag)
    }

    /// Looks up a member declared on this class only.
    pub fn property(&self, name: &str) -> Option<&PropertyDescriptor> {
        self.properties
            .iter()
            .find(|property| property.name == name)
    }

    /// Looks up an event declared on this class only.
    pub fn event(&self, name: &str) -> Option<&EventDescriptor> {
        self.events.iter().find(|event| event.name == name)
    }

    /// Looks up a function declared on this class only.
    pub fn function(&self, name: &str) -> Option<&FunctionDescriptor> {
        self.functions.iter().find(|function| function.name == name)
    }

    /// Looks up a callback declared on this class only.
    pub fn callback(&self, name: &str) -> Option<&CallbackDescriptor> {
        self.callbacks.iter().find(|callback| callback.name == name)
    }

    /// Looks up a default override declared on this class only.
    pub fn declared_override(&self, property: &str) -> Option<&DefaultOverride> {
        self.defaults
            .iter()
            .find(|default| default.property == property)
    }

    /// Looks up the value of a default override declared on this class only.
    pub fn declared_default(&self, property: &str) -> Option<&DefaultValue> {
        self.declared_override(property)
            .map(|default| &default.value)
    }
}

/// The source spelling of a property value type, used by the wire format.
///
/// `rbx_variant::VariantType` is a foreign, non-exhaustive type that does not
/// implement Serde, so the database encodes the tag through this mirror.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
enum WireVariantType {
    Bool,
    Int32,
    Int64,
    Float32,
    Float64,
    String,
    BinaryString,
    ProtectedString,
    Content,
    ContentId,
    NetAssetRef,
    AssetContentMap,
    Axes,
    Faces,
    BrickColor,
    CFrame,
    OptionalCFrame,
    Color3,
    Color3uint8,
    ColorSequence,
    NumberSequence,
    NumberRange,
    Enum,
    Font,
    PhysicalProperties,
    Ray,
    Rect,
    Ref,
    Region3,
    Region3int16,
    SharedString,
    UDim,
    UDim2,
    UniqueId,
    Vector2,
    Vector2int16,
    Vector3,
    Vector3int16,
    SecurityCapabilities,
    Tags,
    Attributes,
}

impl WireVariantType {
    fn from_variant_type(ty: VariantType) -> Option<Self> {
        Some(match ty {
            VariantType::Bool => Self::Bool,
            VariantType::Int32 => Self::Int32,
            VariantType::Int64 => Self::Int64,
            VariantType::Float32 => Self::Float32,
            VariantType::Float64 => Self::Float64,
            VariantType::String => Self::String,
            VariantType::BinaryString => Self::BinaryString,
            VariantType::ProtectedString => Self::ProtectedString,
            VariantType::Content => Self::Content,
            VariantType::ContentId => Self::ContentId,
            VariantType::NetAssetRef => Self::NetAssetRef,
            VariantType::AssetContentMap => Self::AssetContentMap,
            VariantType::Axes => Self::Axes,
            VariantType::Faces => Self::Faces,
            VariantType::BrickColor => Self::BrickColor,
            VariantType::CFrame => Self::CFrame,
            VariantType::OptionalCFrame => Self::OptionalCFrame,
            VariantType::Color3 => Self::Color3,
            VariantType::Color3uint8 => Self::Color3uint8,
            VariantType::ColorSequence => Self::ColorSequence,
            VariantType::NumberSequence => Self::NumberSequence,
            VariantType::NumberRange => Self::NumberRange,
            VariantType::Enum => Self::Enum,
            VariantType::Font => Self::Font,
            VariantType::PhysicalProperties => Self::PhysicalProperties,
            VariantType::Ray => Self::Ray,
            VariantType::Rect => Self::Rect,
            VariantType::Ref => Self::Ref,
            VariantType::Region3 => Self::Region3,
            VariantType::Region3int16 => Self::Region3int16,
            VariantType::SharedString => Self::SharedString,
            VariantType::UDim => Self::UDim,
            VariantType::UDim2 => Self::UDim2,
            VariantType::UniqueId => Self::UniqueId,
            VariantType::Vector2 => Self::Vector2,
            VariantType::Vector2int16 => Self::Vector2int16,
            VariantType::Vector3 => Self::Vector3,
            VariantType::Vector3int16 => Self::Vector3int16,
            VariantType::SecurityCapabilities => Self::SecurityCapabilities,
            VariantType::Tags => Self::Tags,
            VariantType::Attributes => Self::Attributes,
            _ => return None,
        })
    }

    fn to_variant_type(self) -> VariantType {
        match self {
            Self::Bool => VariantType::Bool,
            Self::Int32 => VariantType::Int32,
            Self::Int64 => VariantType::Int64,
            Self::Float32 => VariantType::Float32,
            Self::Float64 => VariantType::Float64,
            Self::String => VariantType::String,
            Self::BinaryString => VariantType::BinaryString,
            Self::ProtectedString => VariantType::ProtectedString,
            Self::Content => VariantType::Content,
            Self::ContentId => VariantType::ContentId,
            Self::NetAssetRef => VariantType::NetAssetRef,
            Self::AssetContentMap => VariantType::AssetContentMap,
            Self::Axes => VariantType::Axes,
            Self::Faces => VariantType::Faces,
            Self::BrickColor => VariantType::BrickColor,
            Self::CFrame => VariantType::CFrame,
            Self::OptionalCFrame => VariantType::OptionalCFrame,
            Self::Color3 => VariantType::Color3,
            Self::Color3uint8 => VariantType::Color3uint8,
            Self::ColorSequence => VariantType::ColorSequence,
            Self::NumberSequence => VariantType::NumberSequence,
            Self::NumberRange => VariantType::NumberRange,
            Self::Enum => VariantType::Enum,
            Self::Font => VariantType::Font,
            Self::PhysicalProperties => VariantType::PhysicalProperties,
            Self::Ray => VariantType::Ray,
            Self::Rect => VariantType::Rect,
            Self::Ref => VariantType::Ref,
            Self::Region3 => VariantType::Region3,
            Self::Region3int16 => VariantType::Region3int16,
            Self::SharedString => VariantType::SharedString,
            Self::UDim => VariantType::UDim,
            Self::UDim2 => VariantType::UDim2,
            Self::UniqueId => VariantType::UniqueId,
            Self::Vector2 => VariantType::Vector2,
            Self::Vector2int16 => VariantType::Vector2int16,
            Self::Vector3 => VariantType::Vector3,
            Self::Vector3int16 => VariantType::Vector3int16,
            Self::SecurityCapabilities => VariantType::SecurityCapabilities,
            Self::Tags => VariantType::Tags,
            Self::Attributes => VariantType::Attributes,
        }
    }
}

#[derive(Serialize, Deserialize)]
enum WirePropertyValueType {
    Variant(WireVariantType),
    Unsupported { category: String, name: String },
}

impl Serialize for PropertyValueType {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match self {
            Self::Variant(ty) => {
                let wire = WireVariantType::from_variant_type(*ty).ok_or_else(|| {
                    serde::ser::Error::custom("variant type has no database encoding")
                })?;
                WirePropertyValueType::Variant(wire).serialize(serializer)
            }
            Self::Unsupported(ty) => WirePropertyValueType::Unsupported {
                category: ty.category.clone(),
                name: ty.name.clone(),
            }
            .serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for PropertyValueType {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Ok(match WirePropertyValueType::deserialize(deserializer)? {
            WirePropertyValueType::Variant(wire) => Self::Variant(wire.to_variant_type()),
            WirePropertyValueType::Unsupported { category, name } => {
                Self::Unsupported(UnsupportedType { category, name })
            }
        })
    }
}

/// Whether a property of this type has a defined zero fallback.
pub(crate) fn has_zero(ty: VariantType) -> bool {
    matches!(
        ty,
        VariantType::Bool
            | VariantType::Int32
            | VariantType::Int64
            | VariantType::Float32
            | VariantType::Float64
            | VariantType::String
            | VariantType::BinaryString
            | VariantType::ProtectedString
            | VariantType::Content
            | VariantType::ContentId
            | VariantType::Axes
            | VariantType::Faces
            | VariantType::CFrame
            | VariantType::OptionalCFrame
            | VariantType::Color3
            | VariantType::Color3uint8
            | VariantType::ColorSequence
            | VariantType::NumberSequence
            | VariantType::NumberRange
            | VariantType::Font
            | VariantType::PhysicalProperties
            | VariantType::Rect
            | VariantType::Ref
            | VariantType::Region3
            | VariantType::Region3int16
            | VariantType::SharedString
            | VariantType::UDim
            | VariantType::UDim2
            | VariantType::UniqueId
            | VariantType::Vector2
            | VariantType::Vector2int16
            | VariantType::Vector3
            | VariantType::Vector3int16
            | VariantType::SecurityCapabilities
            | VariantType::Tags
            | VariantType::Attributes
    )
}

/// A zero value for a property type, when one is defined.
pub(crate) fn zero_variant(ty: VariantType) -> Option<Variant> {
    use rbx_variant::{
        Attributes, Color3uint8, Font, Region3, Region3int16, SecurityCapabilities, SharedString,
        Tags, UniqueId, Vector2int16,
    };
    Some(match ty {
        VariantType::Bool => Variant::Bool(false),
        VariantType::Int32 => Variant::Int32(0),
        VariantType::Int64 => Variant::Int64(0),
        VariantType::Float32 => Variant::Float32(0.0),
        VariantType::Float64 => Variant::Float64(0.0),
        VariantType::String => Variant::String(String::new()),
        VariantType::BinaryString => Variant::BinaryString(Vec::new()),
        VariantType::ProtectedString => Variant::ProtectedString(ProtectedString(String::new())),
        VariantType::Content => Variant::Content(Content::None),
        VariantType::ContentId => Variant::ContentId(ContentId(String::new())),
        VariantType::Axes => Variant::Axes(Axes::default()),
        VariantType::Faces => Variant::Faces(Faces::default()),
        VariantType::BrickColor => return None,
        VariantType::CFrame => Variant::CFrame(CFrame::IDENTITY),
        VariantType::OptionalCFrame => Variant::OptionalCFrame(None),
        VariantType::Color3 => Variant::Color3(Color3::new(0.0, 0.0, 0.0)),
        VariantType::Color3uint8 => Variant::Color3uint8(Color3uint8::default()),
        VariantType::ColorSequence => Variant::ColorSequence(
            rbx_variant::ColorSequence::constant(Color3::new(0.0, 0.0, 0.0)).ok()?,
        ),
        VariantType::NumberSequence => {
            Variant::NumberSequence(rbx_variant::NumberSequence::constant(0.0))
        }
        VariantType::NumberRange => Variant::NumberRange(rbx_variant::NumberRange::new(0.0)),
        VariantType::Enum => return None,
        VariantType::Font => Variant::Font(Font::default()),
        VariantType::PhysicalProperties => Variant::PhysicalProperties(None),
        VariantType::Ray => return None,
        VariantType::Rect => Variant::Rect(Rect::from_corners(0.0, 0.0, 0.0, 0.0)),
        VariantType::Ref => Variant::Ref(None),
        VariantType::Region3 => Variant::Region3(Region3::new(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(0.0, 0.0, 0.0),
        )),
        VariantType::Region3int16 => Variant::Region3int16(Region3int16::new(
            Vector3int16::new(0, 0, 0),
            Vector3int16::new(0, 0, 0),
        )),
        VariantType::SharedString => Variant::SharedString(SharedString::new(Vec::<u8>::new())),
        VariantType::UDim => Variant::UDim(UDim::new(0.0, 0.0)),
        VariantType::UDim2 => Variant::UDim2(UDim2::new(0.0, 0.0, 0.0, 0.0)),
        VariantType::UniqueId => Variant::UniqueId(UniqueId::default()),
        VariantType::Vector2 => Variant::Vector2(Vector2::new(0.0, 0.0)),
        VariantType::Vector2int16 => Variant::Vector2int16(Vector2int16::new(0, 0)),
        VariantType::Vector3 => Variant::Vector3(Vector3::new(0.0, 0.0, 0.0)),
        VariantType::Vector3int16 => Variant::Vector3int16(Vector3int16::new(0, 0, 0)),
        VariantType::SecurityCapabilities => Variant::SecurityCapabilities(SecurityCapabilities(0)),
        VariantType::Tags => Variant::Tags(Tags(Vec::new())),
        VariantType::Attributes => Variant::Attributes(Attributes::new()),
        _ => return None,
    })
}
