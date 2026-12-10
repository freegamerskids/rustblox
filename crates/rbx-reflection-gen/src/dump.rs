//! Serde model of the pinned `Full-API-Dump.json` schema (version 1).
//!
//! Only the fields the database needs are read. Description text does not
//! exist in this export and no other tracker file is consulted.

use serde::Deserialize;

/// The top-level dump object.
#[derive(Debug, Deserialize)]
pub struct Dump {
    /// Dump schema version; the generator requires version 1.
    #[serde(rename = "Version")]
    pub version: u32,
    /// Every class in the dump.
    #[serde(rename = "Classes")]
    pub classes: Vec<DumpClass>,
    /// Every enumeration in the dump.
    #[serde(rename = "Enums")]
    pub enums: Vec<DumpEnum>,
}

/// One class entry.
#[derive(Debug, Deserialize)]
pub struct DumpClass {
    /// Class name.
    #[serde(rename = "Name")]
    pub name: String,
    /// Immediate superclass; the root uses the `<<<ROOT>>>` sentinel.
    #[serde(rename = "Superclass", default)]
    pub superclass: Option<String>,
    /// Class tags; the dump mixes strings and descriptive objects.
    #[serde(rename = "Tags", default)]
    pub tags: Option<Vec<serde_json::Value>>,
    /// Members declared on this class.
    #[serde(rename = "Members", default)]
    pub members: Vec<DumpMember>,
}

/// A member type discriminator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum DumpMemberType {
    /// A property.
    Property,
    /// A function.
    Function,
    /// An event.
    Event,
    /// A callback.
    Callback,
    /// A member type this generator does not know.
    #[serde(other)]
    Unknown,
}

/// One member entry.
#[derive(Debug, Deserialize)]
pub struct DumpMember {
    /// Kind of member.
    #[serde(rename = "MemberType")]
    pub member_type: DumpMemberType,
    /// Member name.
    #[serde(rename = "Name")]
    pub name: String,
    /// Property display category.
    #[serde(rename = "Category", default)]
    pub category: Option<String>,
    /// Source default expression, or an `__api_dump_*` sentinel.
    #[serde(rename = "Default", default)]
    pub default: Option<String>,
    /// Property read/write security or callable security.
    #[serde(rename = "Security", default)]
    pub security: Option<DumpSecurity>,
    /// Property serialization flags.
    #[serde(rename = "Serialization", default)]
    pub serialization: Option<DumpSerialization>,
    /// Access and serialization tags; strings mixed with descriptive objects.
    #[serde(rename = "Tags", default)]
    pub tags: Option<Vec<serde_json::Value>>,
    /// Property value type.
    #[serde(rename = "ValueType", default)]
    pub value_type: Option<DumpType>,
    /// Callable parameters.
    #[serde(rename = "Parameters", default)]
    pub parameters: Vec<DumpParameter>,
    /// Function or callback return type; events omit it. A single type is
    /// encoded as an object, multiple returns as an array.
    #[serde(rename = "ReturnType", default)]
    pub return_type: Option<DumpReturnType>,
}

/// A callable's return type list.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum DumpReturnType {
    /// One return value.
    Single(DumpType),
    /// Several return values.
    Multiple(Vec<DumpType>),
}

/// A security label or a property read/write pair.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum DumpSecurity {
    /// Property security with separate read and write labels.
    Split {
        /// Read label.
        #[serde(rename = "Read")]
        read: String,
        /// Write label.
        #[serde(rename = "Write")]
        write: String,
    },
    /// Callable security with a single label.
    Single(String),
}

/// Property serialization flags.
#[derive(Debug, Deserialize)]
pub struct DumpSerialization {
    /// The canonical name can be loaded.
    #[serde(rename = "CanLoad", default)]
    pub can_load: bool,
    /// The canonical name is written on save.
    #[serde(rename = "CanSave", default)]
    pub can_save: bool,
}

/// A type reference.
#[derive(Debug, Clone, Deserialize)]
pub struct DumpType {
    /// Source category: `Primitive`, `DataType`, `Enum`, `Class` or `Group`.
    #[serde(rename = "Category")]
    pub category: String,
    /// Source type name.
    #[serde(rename = "Name")]
    pub name: String,
}

/// One callable parameter.
#[derive(Debug, Deserialize)]
pub struct DumpParameter {
    /// Parameter name.
    #[serde(rename = "Name")]
    pub name: String,
    /// Parameter type.
    #[serde(rename = "Type")]
    pub ty: DumpType,
    /// Default expression, marking the parameter optional.
    #[serde(rename = "Default", default)]
    pub default: Option<String>,
}

/// One enumeration entry.
#[derive(Debug, Deserialize)]
pub struct DumpEnum {
    /// Enumeration name.
    #[serde(rename = "Name")]
    pub name: String,
    /// Enumeration items.
    #[serde(rename = "Items", default)]
    pub items: Vec<DumpEnumItem>,
    /// Enumeration tags.
    #[serde(rename = "Tags", default)]
    pub tags: Option<Vec<serde_json::Value>>,
}

/// One enumeration item.
#[derive(Debug, Deserialize)]
pub struct DumpEnumItem {
    /// Item name.
    #[serde(rename = "Name")]
    pub name: String,
    /// Numeric value.
    #[serde(rename = "Value")]
    pub value: u32,
    /// Item tags.
    #[serde(rename = "Tags", default)]
    pub tags: Option<Vec<serde_json::Value>>,
}
