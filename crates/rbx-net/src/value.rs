//! The protocol value model and its codec.
//!
//! [`NetValue`] is the protocol's own value type. It is deliberately not
//! `rbx_variant::Variant`: it must also carry Luau tables, buffers, shared
//! sub-tables and values that become `nil` on the wire. Property replication
//! uses the same model so one codec serves both streams.
//!
//! Tables live in a [`NetGraph`]. A table is referenced through a [`TableId`]
//! and may point at other tables, which lets a host build shared sub-tables or
//! a cycle. Encoding preserves sharing and rejects cycles; decoding rebuilds
//! the same graph.

use std::collections::HashMap;
use std::fmt;

use rbx_math::{
    Axes, BrickColor, CFrame, Color3, ColorSequence, ColorSequenceKeypoint, Faces, NumberRange,
    NumberSequence, NumberSequenceKeypoint, Ray, Rect, Region3, Region3int16, UDim, UDim2, Vector2,
    Vector2int16, Vector3, Vector3int16,
};
use rbx_variant::{
    Color3uint8, Content, ContentId, CustomPhysicalProperties, EnumValue, Font, FontStyle,
    ProtectedString, Ref, SecurityCapabilities, SharedString, Variant, VariantType,
};

use crate::error::CodecError;
use crate::ids::NetId;
use crate::message::{PHYSICAL_PROPERTIES_ABSORPTION_MINOR, PROTOCOL_MINOR};
use crate::wire::{Reader, Writer};

/// The maximum number of tables one message may introduce.
pub const MAX_TABLES: usize = 65_536;
/// The maximum number of entries one table may carry.
pub const MAX_TABLE_ENTRIES: usize = 65_536;
/// The maximum table nesting depth one message may use.
pub const MAX_TABLE_DEPTH: usize = 128;

/// The identity of one table inside a [`NetGraph`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TableId(u32);

impl TableId {
    /// Wraps a raw index.
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    /// The raw index into the graph.
    pub const fn get(self) -> u32 {
        self.0
    }
}

impl fmt::Display for TableId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

/// A canonical table key: a number or a byte string.
#[derive(Debug, Clone, PartialEq)]
pub enum NetKey {
    /// A numeric key, compared by value.
    Number(f64),
    /// A string key, compared byte for byte.
    String(Vec<u8>),
}

impl NetKey {
    fn as_value(&self) -> NetValue {
        match self {
            Self::Number(value) => NetValue::Number(*value),
            Self::String(bytes) => NetValue::String(bytes.clone()),
        }
    }
}

/// One table of the value graph.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NetTable {
    entries: Vec<(NetKey, NetValue)>,
}

impl NetTable {
    /// The entries in insertion order.
    pub fn entries(&self) -> &[(NetKey, NetValue)] {
        &self.entries
    }

    /// The number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the table has no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Looks a key up.
    pub fn get(&self, key: &NetKey) -> Option<&NetValue> {
        self.entries
            .iter()
            .find(|(existing, _)| existing == key)
            .map(|(_, value)| value)
    }
}

/// The arena of tables a message's values may reference.
///
/// A graph is built explicitly so a host can represent a shared sub-table or a
/// cycle. Encoding a cycle returns [`CodecError::CyclicTable`]; sharing is
/// preserved.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NetGraph {
    tables: Vec<NetTable>,
}

impl NetGraph {
    /// Creates an empty graph.
    pub fn new() -> Self {
        Self::default()
    }

    /// The tables in the graph, in creation order.
    pub fn tables(&self) -> &[NetTable] {
        &self.tables
    }

    /// One table, if the id is in range.
    pub fn get_table(&self, id: TableId) -> Option<&NetTable> {
        self.tables.get(id.0 as usize)
    }

    pub(crate) fn table_mut(&mut self, id: TableId) -> Option<&mut NetTable> {
        self.tables.get_mut(id.0 as usize)
    }

    /// Whether the graph has no tables.
    pub fn is_empty(&self) -> bool {
        self.tables.is_empty()
    }

    /// Adds an empty table and returns its id.
    pub fn new_table(&mut self) -> TableId {
        let id = TableId::new(self.tables.len() as u32);
        self.tables.push(NetTable::default());
        id
    }

    /// A value that references `id`.
    pub fn value(&self, id: TableId) -> NetValue {
        NetValue::Table(id)
    }

    /// Adds a table and fills it from `entries`.
    ///
    /// Keys are converted with the script key rules described on
    /// [`NetGraph::insert`].
    pub fn add_table(
        &mut self,
        entries: impl IntoIterator<Item = (NetValue, NetValue)>,
    ) -> Result<NetValue, CodecError> {
        let id = self.new_table();
        for (key, value) in entries {
            self.insert(id, key, value)?;
        }
        Ok(NetValue::Table(id))
    }

    /// Inserts an entry, applying the script table rules.
    ///
    /// A number or string key is kept as-is. Any other non-`nil` key becomes a
    /// string (see the protocol spec). A `nil` value removes the entry; a
    /// `nil` key is an error.
    pub fn insert(
        &mut self,
        table: TableId,
        key: NetValue,
        value: NetValue,
    ) -> Result<(), CodecError> {
        let key = net_key(&key)?;
        let slot = self
            .tables
            .get_mut(table.0 as usize)
            .ok_or(CodecError::UnknownTable(table.0))?;
        let existing = slot.entries.iter().position(|(entry, _)| *entry == key);
        match (existing, value) {
            (Some(index), NetValue::Nil) => {
                slot.entries.remove(index);
            }
            (Some(index), value) => slot.entries[index].1 = value,
            (None, NetValue::Nil) => {}
            (None, value) => slot.entries.push((key, value)),
        }
        Ok(())
    }
}

/// Converts a script table key to a canonical key.
fn net_key(key: &NetValue) -> Result<NetKey, CodecError> {
    Ok(match key {
        NetValue::Nil | NetValue::Instance(None) => return Err(CodecError::NilTableKey),
        NetValue::Number(value) => NetKey::Number(*value),
        NetValue::Int32(value) => NetKey::Number(f64::from(*value)),
        NetValue::Int64(value) => NetKey::Number(*value as f64),
        NetValue::String(bytes) => NetKey::String(bytes.clone()),
        NetValue::Bool(value) => NetKey::String(if *value {
            b"true".to_vec()
        } else {
            b"false".to_vec()
        }),
        NetValue::Instance(Some(id)) => NetKey::String(format!("Instance:{id}").into_bytes()),
        NetValue::Enum { enumeration, value } => {
            NetKey::String(format!("Enum.{enumeration}.{value}").into_bytes())
        }
        NetValue::Buffer(_) => NetKey::String(b"buffer".to_vec()),
        NetValue::Table(_) => NetKey::String(b"table".to_vec()),
        NetValue::Unsupported(kind) => NetKey::String(kind.name().as_bytes().to_vec()),
        other => NetKey::String(other.type_name().as_bytes().to_vec()),
    })
}

impl ContentValue {
    fn into_net_value(self) -> NetValue {
        match self {
            Self::None => NetValue::Content(Self::None),
            other => NetValue::Content(other),
        }
    }
}

/// A content reference carried by the protocol.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ContentValue {
    /// No content.
    #[default]
    None,
    /// A URI such as `rbxassetid://123`.
    Uri(String),
    /// An in-memory object reference.
    Object(Option<NetId>),
}

/// Values the replication spec converts to `nil`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsupportedKind {
    /// A Luau function.
    Function,
    /// A Luau thread.
    Thread,
    /// Userdata that is neither an instance nor a supported datatype.
    Userdata,
    /// A native Luau `vector` value.
    Vector,
}

impl UnsupportedKind {
    /// The textual name used when the value is a table key.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::Thread => "thread",
            Self::Userdata => "userdata",
            Self::Vector => "vector",
        }
    }
}

/// A value carried by the protocol.
#[derive(Debug, Clone, PartialEq)]
pub enum NetValue {
    /// No value.
    Nil,
    /// A boolean.
    Bool(bool),
    /// A Luau number, stored as a double.
    Number(f64),
    /// A signed 32-bit integer; property state only.
    Int32(i32),
    /// A signed 64-bit integer; property state only.
    Int64(i64),
    /// Arbitrary bytes, as a Luau string.
    String(Vec<u8>),
    /// Arbitrary bytes, as a binary-string property.
    BinaryString(Vec<u8>),
    /// Script source; property state only.
    ProtectedString(String),
    /// A Luau buffer.
    Buffer(Vec<u8>),
    /// A reference to one table in the message graph.
    Table(TableId),
    /// An instance reference by net id; `None` is `nil`.
    Instance(Option<NetId>),
    /// An enum item, resolved by enumeration name and value.
    Enum {
        /// The enumeration name.
        enumeration: String,
        /// The item's numeric value.
        value: u32,
    },
    /// A Roblox datatype value.
    Datatype(Datatype),
    /// A content reference.
    Content(ContentValue),
    /// A legacy content URI.
    ContentId(String),
    /// A deduplicated blob.
    SharedString(Vec<u8>),
    /// Script capability bits.
    SecurityCapabilities(u64),
    /// An optional coordinate frame.
    OptionalCFrame(Option<CFrame>),
    /// Custom physical properties; `None` means material defaults.
    ///
    /// The acoustic-absorption field is carried only when the session
    /// negotiated [`PHYSICAL_PROPERTIES_ABSORPTION_MINOR`] or newer; an older
    /// session keeps the five-field body and reads the `1.0` default.
    PhysicalProperties(Option<CustomPhysicalProperties>),
    /// A font face.
    Font(Font),
    /// A value that becomes `nil` on the wire.
    Unsupported(UnsupportedKind),
}

impl NetValue {
    /// The name of this value's kind, used for diagnostics and table keys.
    pub const fn type_name(&self) -> &'static str {
        match self {
            Self::Nil => "nil",
            Self::Bool(_) => "boolean",
            Self::Number(_) => "number",
            Self::Int32(_) | Self::Int64(_) => "integer",
            Self::String(_) | Self::BinaryString(_) | Self::ProtectedString(_) => "string",
            Self::Buffer(_) => "buffer",
            Self::Table(_) => "table",
            Self::Instance(_) => "Instance",
            Self::Enum { .. } => "EnumItem",
            Self::Datatype(_) => "datatype",
            Self::Content(_) | Self::ContentId(_) => "Content",
            Self::SharedString(_) => "SharedString",
            Self::SecurityCapabilities(_) => "SecurityCapabilities",
            Self::OptionalCFrame(_) => "OptionalCFrame",
            Self::PhysicalProperties(_) => "PhysicalProperties",
            Self::Font(_) => "Font",
            Self::Unsupported(_) => "unsupported",
        }
    }

    /// Converts a `rbx_variant::Variant` to a wire value.
    ///
    /// `enumeration` names the property's enumeration when the value is an
    /// enum item; without it the conversion returns `None`. `map` turns a
    /// server instance handle into a net id when the instance has one.
    /// Unsupported variant kinds return `None`; callers skip those properties.
    pub fn from_variant(
        value: &Variant,
        enumeration: Option<&str>,
        map: &dyn Fn(Ref) -> Option<NetId>,
    ) -> Option<Self> {
        Some(match value {
            Variant::Bool(value) => Self::Bool(*value),
            Variant::Int32(value) => Self::Int32(*value),
            Variant::Int64(value) => Self::Int64(*value),
            Variant::Float32(value) => Self::Number(f64::from(*value)),
            Variant::Float64(value) => Self::Number(*value),
            Variant::String(value) => Self::String(value.as_bytes().to_vec()),
            Variant::BinaryString(value) => Self::BinaryString(value.clone()),
            Variant::ProtectedString(value) => Self::ProtectedString(value.0.clone()),
            Variant::Content(Content::None) => Self::Content(ContentValue::None),
            Variant::Content(Content::Uri(uri)) => Self::Content(ContentValue::Uri(uri.clone())),
            Variant::Content(Content::Object(referent)) => {
                ContentValue::Object(map(*referent)).into_net_value()
            }
            Variant::ContentId(value) => Self::ContentId(value.0.clone()),
            Variant::Axes(value) => Self::Datatype(Datatype::Axes(*value)),
            Variant::Faces(value) => Self::Datatype(Datatype::Faces(*value)),
            Variant::BrickColor(value) => Self::Datatype(Datatype::BrickColor(*value)),
            Variant::CFrame(value) => Self::Datatype(Datatype::CFrame(*value)),
            Variant::Color3(value) => Self::Datatype(Datatype::Color3(*value)),
            Variant::Color3uint8(value) => Self::Datatype(Datatype::Color3uint8(*value)),
            Variant::ColorSequence(value) => Self::Datatype(Datatype::ColorSequence(value.clone())),
            Variant::NumberSequence(value) => {
                Self::Datatype(Datatype::NumberSequence(value.clone()))
            }
            Variant::NumberRange(value) => Self::Datatype(Datatype::NumberRange(*value)),
            Variant::Ray(value) => Self::Datatype(Datatype::Ray(*value)),
            Variant::Rect(value) => Self::Datatype(Datatype::Rect(*value)),
            Variant::Region3(value) => Self::Datatype(Datatype::Region3(*value)),
            Variant::Region3int16(value) => Self::Datatype(Datatype::Region3int16(*value)),
            Variant::UDim(value) => Self::Datatype(Datatype::UDim(*value)),
            Variant::UDim2(value) => Self::Datatype(Datatype::UDim2(*value)),
            Variant::Vector2(value) => Self::Datatype(Datatype::Vector2(*value)),
            Variant::Vector2int16(value) => Self::Datatype(Datatype::Vector2int16(*value)),
            Variant::Vector3(value) => Self::Datatype(Datatype::Vector3(*value)),
            Variant::Vector3int16(value) => Self::Datatype(Datatype::Vector3int16(*value)),
            Variant::Enum(value) => Self::Enum {
                enumeration: enumeration?.to_owned(),
                value: value.0,
            },
            Variant::Font(value) => Self::Font(value.clone()),
            Variant::PhysicalProperties(value) => Self::PhysicalProperties(*value),
            Variant::OptionalCFrame(value) => Self::OptionalCFrame(*value),
            Variant::Ref(referent) => Self::Instance(referent.and_then(map)),
            Variant::SharedString(value) => Self::SharedString(value.as_bytes().to_vec()),
            Variant::SecurityCapabilities(value) => Self::SecurityCapabilities(value.0),
            _ => return None,
        })
    }

    /// Converts a wire value to a `rbx_variant::Variant` for a property write.
    ///
    /// `declared` is the property's declared value type, when the caller knows
    /// it; it decides whether a wire number becomes a `Float32`, `Float64`,
    /// `Int32` or `Int64`. `resolve` turns a net id into the receiver's
    /// instance handle, or `None` when the receiver has no replica.
    pub fn to_variant(
        &self,
        declared: Option<VariantType>,
        resolve: &dyn Fn(NetId) -> Option<Ref>,
    ) -> Result<Variant, CodecError> {
        Ok(match self {
            Self::Bool(value) => Variant::Bool(*value),
            Self::Number(value) => number_variant(*value, declared)?,
            Self::Int32(value) => int32_variant(*value, declared)?,
            Self::Int64(value) => integer_variant(*value, declared)?,
            Self::String(bytes) => Variant::String(
                String::from_utf8(bytes.clone()).map_err(|_| CodecError::InvalidUtf8)?,
            ),
            Self::BinaryString(bytes) => Variant::BinaryString(bytes.clone()),
            Self::ProtectedString(value) => {
                Variant::ProtectedString(ProtectedString(value.clone()))
            }
            Self::Content(ContentValue::None) => Variant::Content(Content::None),
            Self::Content(ContentValue::Uri(uri)) => Variant::Content(Content::Uri(uri.clone())),
            Self::Content(ContentValue::Object(referent)) => match referent.and_then(resolve) {
                Some(referent) => Variant::Content(Content::Object(referent)),
                None => Variant::Content(Content::None),
            },
            Self::ContentId(value) => Variant::ContentId(ContentId(value.clone())),
            Self::SharedString(bytes) => Variant::SharedString(SharedString::new(bytes.clone())),
            Self::SecurityCapabilities(value) => {
                Variant::SecurityCapabilities(SecurityCapabilities(*value))
            }
            Self::OptionalCFrame(value) => Variant::OptionalCFrame(*value),
            Self::PhysicalProperties(value) => Variant::PhysicalProperties(*value),
            Self::Font(value) => Variant::Font(value.clone()),
            Self::Datatype(value) => Variant::from(value.clone()),
            Self::Enum { value, .. } => Variant::Enum(EnumValue(*value)),
            Self::Instance(referent) => Variant::Ref(referent.and_then(resolve)),
            Self::Nil | Self::Buffer(_) | Self::Table(_) | Self::Unsupported(_) => {
                return Err(CodecError::NotAVariant(self.type_name()));
            }
        })
    }
}

fn number_variant(value: f64, declared: Option<VariantType>) -> Result<Variant, CodecError> {
    match declared {
        Some(VariantType::Float32) => Ok(Variant::Float32(value as f32)),
        Some(VariantType::Int32) => {
            if value.fract() != 0.0 || value < f64::from(i32::MIN) || value > f64::from(i32::MAX) {
                return Err(CodecError::OutOfRange { ty: "Int32" });
            }
            Ok(Variant::Int32(value as i32))
        }
        Some(VariantType::Int64) => integer_variant(value as i64, declared),
        Some(VariantType::Float64) | None => Ok(Variant::Float64(value)),
        Some(other) => Err(CodecError::NotAVariant(other_name(other))),
    }
}

fn int32_variant(value: i32, declared: Option<VariantType>) -> Result<Variant, CodecError> {
    match declared {
        Some(VariantType::Int32) | None => Ok(Variant::Int32(value)),
        Some(VariantType::Int64) => Ok(Variant::Int64(i64::from(value))),
        Some(VariantType::Float32) => Ok(Variant::Float32(value as f32)),
        Some(VariantType::Float64) => Ok(Variant::Float64(f64::from(value))),
        Some(other) => Err(CodecError::NotAVariant(other_name(other))),
    }
}

fn integer_variant(value: i64, declared: Option<VariantType>) -> Result<Variant, CodecError> {
    match declared {
        Some(VariantType::Int32) => i32::try_from(value)
            .map(Variant::Int32)
            .map_err(|_| CodecError::OutOfRange { ty: "Int32" }),
        Some(VariantType::Int64) | None => Ok(Variant::Int64(value)),
        Some(VariantType::Float32) => Ok(Variant::Float32(value as f32)),
        Some(VariantType::Float64) => Ok(Variant::Float64(value as f64)),
        Some(other) => Err(CodecError::NotAVariant(other_name(other))),
    }
}

fn other_name(value: VariantType) -> &'static str {
    match value {
        VariantType::Bool => "Bool",
        VariantType::Int32 => "Int32",
        VariantType::Int64 => "Int64",
        VariantType::Float32 => "Float32",
        VariantType::Float64 => "Float64",
        VariantType::String => "String",
        VariantType::Ref => "Ref",
        _ => "value",
    }
}

/// A value a script can pass to a remote and the receiver can reconstruct.
#[derive(Debug, Clone, PartialEq)]
pub enum Datatype {
    /// An axis set.
    Axes(Axes),
    /// A face set.
    Faces(Faces),
    /// A palette colour.
    BrickColor(BrickColor),
    /// A coordinate frame.
    CFrame(CFrame),
    /// A float colour.
    Color3(Color3),
    /// A byte colour.
    Color3uint8(Color3uint8),
    /// A colour gradient.
    ColorSequence(ColorSequence),
    /// A number gradient.
    NumberSequence(NumberSequence),
    /// A number interval.
    NumberRange(NumberRange),
    /// A ray.
    Ray(Ray),
    /// A 2D rectangle.
    Rect(Rect),
    /// A 3D float box.
    Region3(Region3),
    /// A 3D integer box.
    Region3int16(Region3int16),
    /// A UI dimension.
    UDim(UDim),
    /// A 2D UI dimension.
    UDim2(UDim2),
    /// A 2D vector.
    Vector2(Vector2),
    /// A 2D integer vector.
    Vector2int16(Vector2int16),
    /// A 3D vector.
    Vector3(Vector3),
    /// A 3D integer vector.
    Vector3int16(Vector3int16),
}

impl From<Datatype> for Variant {
    fn from(value: Datatype) -> Self {
        match value {
            Datatype::Axes(value) => Self::Axes(value),
            Datatype::Faces(value) => Self::Faces(value),
            Datatype::BrickColor(value) => Self::BrickColor(value),
            Datatype::CFrame(value) => Self::CFrame(value),
            Datatype::Color3(value) => Self::Color3(value),
            Datatype::Color3uint8(value) => Self::Color3uint8(value),
            Datatype::ColorSequence(value) => Self::ColorSequence(value),
            Datatype::NumberSequence(value) => Self::NumberSequence(value),
            Datatype::NumberRange(value) => Self::NumberRange(value),
            Datatype::Ray(value) => Self::Ray(value),
            Datatype::Rect(value) => Self::Rect(value),
            Datatype::Region3(value) => Self::Region3(value),
            Datatype::Region3int16(value) => Self::Region3int16(value),
            Datatype::UDim(value) => Self::UDim(value),
            Datatype::UDim2(value) => Self::UDim2(value),
            Datatype::Vector2(value) => Self::Vector2(value),
            Datatype::Vector2int16(value) => Self::Vector2int16(value),
            Datatype::Vector3(value) => Self::Vector3(value),
            Datatype::Vector3int16(value) => Self::Vector3int16(value),
        }
    }
}

/// Rewrites instance references a receiver cannot resolve into `nil`.
///
/// `exists` answers whether the receiver retains a replica for the net id.
/// The walk follows table entries once per table, so shared sub-tables are
/// visited once and a (malformed) cycle cannot loop forever.
pub(crate) fn resolve_instance_refs(args: &mut RemoteArgs, exists: &dyn Fn(NetId) -> bool) {
    let mut visited = std::collections::HashSet::new();
    let graph = &mut args.graph;
    for value in &mut args.values {
        resolve_value(value, graph, exists, &mut visited);
    }
}

fn resolve_value(
    value: &mut NetValue,
    graph: &mut NetGraph,
    exists: &dyn Fn(NetId) -> bool,
    visited: &mut std::collections::HashSet<TableId>,
) {
    match value {
        NetValue::Instance(Some(id)) if !exists(*id) => *value = NetValue::Nil,
        NetValue::Table(id) => {
            if !visited.insert(*id) {
                return;
            }
            let mut entries = match graph.table_mut(*id) {
                Some(table) => std::mem::take(&mut table.entries),
                None => return,
            };
            for (_, entry) in &mut entries {
                resolve_value(entry, graph, exists, visited);
            }
            if let Some(table) = graph.table_mut(*id) {
                table.entries = entries;
            }
        }
        _ => {}
    }
}

/// A decoded argument tuple together with the tables it references.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RemoteArgs {
    /// The table arena for `values`.
    pub graph: NetGraph,
    /// The tuple positions, in order.
    pub values: Vec<NetValue>,
}

impl RemoteArgs {
    /// Builds an argument tuple from an empty graph.
    pub fn plain(values: Vec<NetValue>) -> Self {
        Self {
            graph: NetGraph::new(),
            values,
        }
    }

    /// The encoded payload size in bytes at the current protocol minor.
    pub fn encoded_len(&self) -> Result<usize, CodecError> {
        self.encoded_len_for(PROTOCOL_MINOR)
    }

    /// The encoded payload size in bytes for a session that negotiated
    /// `minor`.
    pub(crate) fn encoded_len_for(&self, minor: u16) -> Result<usize, CodecError> {
        encode_tuple_with_minor(&self.graph, &self.values, minor).map(|bytes| bytes.len())
    }
}

// Value tags ---------------------------------------------------------------

const TAG_NIL: u8 = 0x00;
const TAG_BOOL: u8 = 0x01;
const TAG_NUMBER: u8 = 0x02;
const TAG_INT32: u8 = 0x03;
const TAG_INT64: u8 = 0x04;
const TAG_STRING: u8 = 0x05;
const TAG_BINARY_STRING: u8 = 0x06;
const TAG_PROTECTED_STRING: u8 = 0x07;
const TAG_BUFFER: u8 = 0x08;
const TAG_TABLE_NEW: u8 = 0x09;
const TAG_TABLE_REF: u8 = 0x0A;
const TAG_INSTANCE: u8 = 0x0B;
const TAG_ENUM: u8 = 0x0C;
const TAG_DATATYPE: u8 = 0x0D;
const TAG_CONTENT: u8 = 0x0E;
const TAG_CONTENT_ID: u8 = 0x0F;
const TAG_SHARED_STRING: u8 = 0x10;
const TAG_SECURITY_CAPABILITIES: u8 = 0x11;
const TAG_OPTIONAL_CFRAME: u8 = 0x12;
const TAG_PHYSICAL_PROPERTIES: u8 = 0x13;
const TAG_FONT: u8 = 0x14;
const TAG_UNSUPPORTED: u8 = 0x15;

// Datatype tags ------------------------------------------------------------

const DT_AXES: u8 = 0x00;
const DT_FACES: u8 = 0x01;
const DT_BRICK_COLOR: u8 = 0x02;
const DT_CFRAME: u8 = 0x03;
const DT_COLOR3: u8 = 0x04;
const DT_COLOR3UINT8: u8 = 0x05;
const DT_COLOR_SEQUENCE: u8 = 0x06;
const DT_NUMBER_SEQUENCE: u8 = 0x07;
const DT_NUMBER_RANGE: u8 = 0x08;
const DT_RAY: u8 = 0x09;
const DT_RECT: u8 = 0x0A;
const DT_REGION3: u8 = 0x0B;
const DT_REGION3INT16: u8 = 0x0C;
const DT_UDIM: u8 = 0x0D;
const DT_UDIM2: u8 = 0x0E;
const DT_VECTOR2: u8 = 0x0F;
const DT_VECTOR2INT16: u8 = 0x10;
const DT_VECTOR3: u8 = 0x11;
const DT_VECTOR3INT16: u8 = 0x12;

/// Encodes a tuple body: a `u32` count followed by each value.
pub(crate) fn encode_values_into(
    graph: &NetGraph,
    values: &[NetValue],
    writer: &mut Writer,
    minor: u16,
) -> Result<(), CodecError> {
    if values.len() > MAX_TABLE_ENTRIES {
        return Err(CodecError::LimitExceeded {
            limit: "tuple entries",
        });
    }
    writer.count(values.len())?;
    let mut encoder = Encoder::new(graph, writer, minor);
    for value in values {
        encoder.value(value, 0)?;
    }
    Ok(())
}

/// Encodes a tuple: a `u32` count followed by each value.
pub fn encode_tuple(graph: &NetGraph, values: &[NetValue]) -> Result<Vec<u8>, CodecError> {
    encode_tuple_with_minor(graph, values, PROTOCOL_MINOR)
}

fn encode_tuple_with_minor(
    graph: &NetGraph,
    values: &[NetValue],
    minor: u16,
) -> Result<Vec<u8>, CodecError> {
    let mut writer = Writer::new();
    encode_values_into(graph, values, &mut writer, minor)?;
    Ok(writer.into_inner())
}

/// Encodes one value without a tuple prefix.
pub fn encode_value(graph: &NetGraph, value: &NetValue) -> Result<Vec<u8>, CodecError> {
    encode_value_with_minor(graph, value, PROTOCOL_MINOR)
}

fn encode_value_with_minor(
    graph: &NetGraph,
    value: &NetValue,
    minor: u16,
) -> Result<Vec<u8>, CodecError> {
    let mut writer = Writer::new();
    Encoder::new(graph, &mut writer, minor).value(value, 0)?;
    Ok(writer.into_inner())
}

/// Decodes a tuple and the tables it references.
pub fn decode_tuple(bytes: &[u8]) -> Result<RemoteArgs, CodecError> {
    decode_tuple_with_minor(bytes, PROTOCOL_MINOR)
}

fn decode_tuple_with_minor(bytes: &[u8], minor: u16) -> Result<RemoteArgs, CodecError> {
    let mut reader = Reader::new(bytes);
    let mut decoder = Decoder::new(&mut reader, minor);
    let values = decoder.values()?;
    let graph = decoder.finish();
    reader.finish()?;
    Ok(RemoteArgs { graph, values })
}

/// Decodes one value and the tables it references.
pub fn decode_value(bytes: &[u8]) -> Result<(NetGraph, NetValue), CodecError> {
    decode_value_with_minor(bytes, PROTOCOL_MINOR)
}

fn decode_value_with_minor(bytes: &[u8], minor: u16) -> Result<(NetGraph, NetValue), CodecError> {
    let mut reader = Reader::new(bytes);
    let mut decoder = Decoder::new(&mut reader, minor);
    let value = decoder.value(0)?;
    let graph = decoder.finish();
    reader.finish()?;
    Ok((graph, value))
}

enum TableState {
    Visiting,
    Done(u32),
}

pub(crate) struct Encoder<'a, 'w> {
    graph: &'a NetGraph,
    writer: &'w mut Writer,
    tables: HashMap<TableId, TableState>,
    next_table: u32,
    minor: u16,
}

impl<'a, 'w> Encoder<'a, 'w> {
    /// Creates an encoder for a session that negotiated `minor`.
    pub(crate) fn new(graph: &'a NetGraph, writer: &'w mut Writer, minor: u16) -> Self {
        Self {
            graph,
            writer,
            tables: HashMap::new(),
            next_table: 0,
            minor,
        }
    }

    pub(crate) fn value(&mut self, value: &NetValue, depth: usize) -> Result<(), CodecError> {
        match value {
            NetValue::Nil | NetValue::Unsupported(_) => self.writer.u8(TAG_NIL),
            NetValue::Bool(value) => {
                self.writer.u8(TAG_BOOL);
                self.writer.bool(*value);
            }
            NetValue::Number(value) => {
                self.writer.u8(TAG_NUMBER);
                self.writer.f64(*value);
            }
            NetValue::Int32(value) => {
                self.writer.u8(TAG_INT32);
                self.writer.i32(*value);
            }
            NetValue::Int64(value) => {
                self.writer.u8(TAG_INT64);
                self.writer.i64(*value);
            }
            NetValue::String(bytes) => {
                self.writer.u8(TAG_STRING);
                self.writer.bytes(bytes)?;
            }
            NetValue::BinaryString(bytes) => {
                self.writer.u8(TAG_BINARY_STRING);
                self.writer.bytes(bytes)?;
            }
            NetValue::ProtectedString(value) => {
                self.writer.u8(TAG_PROTECTED_STRING);
                self.writer.string(value)?;
            }
            NetValue::Buffer(bytes) => {
                self.writer.u8(TAG_BUFFER);
                self.writer.bytes(bytes)?;
            }
            NetValue::Table(id) => self.table(*id, depth)?,
            NetValue::Instance(id) => {
                self.writer.u8(TAG_INSTANCE);
                match id {
                    Some(id) => {
                        self.writer.bool(true);
                        self.writer.u64(id.get());
                    }
                    None => self.writer.bool(false),
                }
            }
            NetValue::Enum { enumeration, value } => {
                self.writer.u8(TAG_ENUM);
                self.writer.string(enumeration)?;
                self.writer.u32(*value);
            }
            NetValue::Datatype(value) => {
                self.writer.u8(TAG_DATATYPE);
                encode_datatype(self.writer, value)?;
            }
            NetValue::Content(value) => {
                self.writer.u8(TAG_CONTENT);
                encode_content(self.writer, value)?;
            }
            NetValue::ContentId(value) => {
                self.writer.u8(TAG_CONTENT_ID);
                self.writer.string(value)?;
            }
            NetValue::SharedString(bytes) => {
                self.writer.u8(TAG_SHARED_STRING);
                self.writer.bytes(bytes)?;
            }
            NetValue::SecurityCapabilities(value) => {
                self.writer.u8(TAG_SECURITY_CAPABILITIES);
                self.writer.u64(*value);
            }
            NetValue::OptionalCFrame(value) => {
                self.writer.u8(TAG_OPTIONAL_CFRAME);
                match value {
                    Some(value) => {
                        self.writer.bool(true);
                        encode_cframe(self.writer, *value);
                    }
                    None => self.writer.bool(false),
                }
            }
            NetValue::PhysicalProperties(value) => {
                self.writer.u8(TAG_PHYSICAL_PROPERTIES);
                match value {
                    Some(value) => {
                        self.writer.bool(true);
                        self.writer.f32(value.density);
                        self.writer.f32(value.friction);
                        self.writer.f32(value.elasticity);
                        self.writer.f32(value.friction_weight);
                        self.writer.f32(value.elasticity_weight);
                        if self.minor >= PHYSICAL_PROPERTIES_ABSORPTION_MINOR {
                            self.writer.f32(value.acoustic_absorption);
                        }
                    }
                    None => self.writer.bool(false),
                }
            }
            NetValue::Font(value) => {
                self.writer.u8(TAG_FONT);
                self.writer.string(&value.family)?;
                self.writer.u16(value.weight);
                self.writer.u8(match value.style {
                    FontStyle::Normal => 0,
                    FontStyle::Italic => 1,
                });
                match &value.cached_face_id {
                    Some(face) => {
                        self.writer.bool(true);
                        self.writer.string(face)?;
                    }
                    None => self.writer.bool(false),
                }
            }
        }
        Ok(())
    }

    fn table(&mut self, id: TableId, depth: usize) -> Result<(), CodecError> {
        match self.tables.get(&id) {
            Some(TableState::Done(index)) => {
                self.writer.u8(TAG_TABLE_REF);
                self.writer.u32(*index);
                return Ok(());
            }
            Some(TableState::Visiting) => return Err(CodecError::CyclicTable),
            None => {}
        }
        if depth >= MAX_TABLE_DEPTH {
            return Err(CodecError::LimitExceeded { limit: "depth" });
        }
        let table = self
            .graph
            .get_table(id)
            .ok_or(CodecError::UnknownTable(id.get()))?;
        if table.entries.len() > MAX_TABLE_ENTRIES {
            return Err(CodecError::LimitExceeded {
                limit: "table entries",
            });
        }
        if self.next_table as usize >= MAX_TABLES {
            return Err(CodecError::LimitExceeded { limit: "tables" });
        }
        let index = self.next_table;
        self.next_table += 1;
        self.tables.insert(id, TableState::Visiting);
        self.writer.u8(TAG_TABLE_NEW);
        self.writer.u32(index);
        self.writer.count(table.entries.len())?;
        for (key, value) in &table.entries {
            self.value(&key.as_value(), depth + 1)?;
            self.value(value, depth + 1)?;
        }
        self.tables.insert(id, TableState::Done(index));
        Ok(())
    }
}

/// A value decoder sharing one table arena across every value it reads.
pub(crate) struct Decoder<'r, 'b> {
    reader: &'r mut Reader<'b>,
    tables: Vec<NetTable>,
    complete: usize,
    minor: u16,
}

impl<'r, 'b> Decoder<'r, 'b> {
    /// Creates a decoder for a session that negotiated `minor`.
    pub(crate) fn new(reader: &'r mut Reader<'b>, minor: u16) -> Self {
        Self {
            reader,
            tables: Vec::new(),
            complete: 0,
            minor,
        }
    }

    pub(crate) fn reader(&mut self) -> &mut Reader<'b> {
        self.reader
    }

    /// The protocol minor this decoder was created for.
    pub(crate) fn minor(&self) -> u16 {
        self.minor
    }

    pub(crate) fn values(&mut self) -> Result<Vec<NetValue>, CodecError> {
        let count = self.reader.count(MAX_TABLE_ENTRIES)?;
        let mut values = Vec::with_capacity(count.min(1024));
        for _ in 0..count {
            values.push(self.value(0)?);
        }
        Ok(values)
    }

    pub(crate) fn finish(self) -> NetGraph {
        NetGraph {
            tables: self.tables,
        }
    }

    pub(crate) fn value(&mut self, depth: usize) -> Result<NetValue, CodecError> {
        let tag = self.reader.u8()?;
        Ok(match tag {
            TAG_NIL | TAG_UNSUPPORTED => NetValue::Nil,
            TAG_BOOL => NetValue::Bool(self.reader.bool()?),
            TAG_NUMBER => NetValue::Number(self.reader.f64()?),
            TAG_INT32 => NetValue::Int32(self.reader.i32()?),
            TAG_INT64 => NetValue::Int64(self.reader.i64()?),
            TAG_STRING => NetValue::String(self.reader.bytes()?),
            TAG_BINARY_STRING => NetValue::BinaryString(self.reader.bytes()?),
            TAG_PROTECTED_STRING => NetValue::ProtectedString(self.reader.string()?),
            TAG_BUFFER => NetValue::Buffer(self.reader.bytes()?),
            TAG_TABLE_NEW => self.table(depth)?,
            TAG_TABLE_REF => {
                let index = self.reader.u32()? as usize;
                if index >= self.complete {
                    return Err(if index < self.tables.len() {
                        CodecError::CyclicTable
                    } else {
                        CodecError::UnknownTable(index as u32)
                    });
                }
                NetValue::Table(TableId::new(index as u32))
            }
            TAG_INSTANCE => {
                if self.reader.bool()? {
                    let raw = self.reader.u64()?;
                    NetValue::Instance(Some(
                        NetId::new(raw).ok_or(CodecError::OutOfRange { ty: "NetId" })?,
                    ))
                } else {
                    NetValue::Instance(None)
                }
            }
            TAG_ENUM => NetValue::Enum {
                enumeration: self.reader.string()?,
                value: self.reader.u32()?,
            },
            TAG_DATATYPE => NetValue::Datatype(decode_datatype(self.reader)?),
            TAG_CONTENT => NetValue::Content(decode_content(self.reader)?),
            TAG_CONTENT_ID => NetValue::ContentId(self.reader.string()?),
            TAG_SHARED_STRING => NetValue::SharedString(self.reader.bytes()?),
            TAG_SECURITY_CAPABILITIES => NetValue::SecurityCapabilities(self.reader.u64()?),
            TAG_OPTIONAL_CFRAME => {
                if self.reader.bool()? {
                    NetValue::OptionalCFrame(Some(decode_cframe(self.reader)?))
                } else {
                    NetValue::OptionalCFrame(None)
                }
            }
            TAG_PHYSICAL_PROPERTIES => {
                if self.reader.bool()? {
                    let density = self.reader.f32()?;
                    let friction = self.reader.f32()?;
                    let elasticity = self.reader.f32()?;
                    let friction_weight = self.reader.f32()?;
                    let elasticity_weight = self.reader.f32()?;
                    // Older minors carry the five documented physical values
                    // only; an absent acoustic field reads its file default.
                    let acoustic_absorption = if self.minor >= PHYSICAL_PROPERTIES_ABSORPTION_MINOR
                    {
                        self.reader.f32()?
                    } else {
                        1.0
                    };
                    NetValue::PhysicalProperties(Some(CustomPhysicalProperties {
                        density,
                        friction,
                        elasticity,
                        friction_weight,
                        elasticity_weight,
                        acoustic_absorption,
                    }))
                } else {
                    NetValue::PhysicalProperties(None)
                }
            }
            TAG_FONT => {
                let family = self.reader.string()?;
                let weight = self.reader.u16()?;
                let style = match self.reader.u8()? {
                    0 => FontStyle::Normal,
                    1 => FontStyle::Italic,
                    other => {
                        return Err(CodecError::InvalidTag {
                            kind: "font style",
                            tag: other,
                        });
                    }
                };
                let cached_face_id = if self.reader.bool()? {
                    Some(self.reader.string()?)
                } else {
                    None
                };
                NetValue::Font(Font {
                    family,
                    weight,
                    style,
                    cached_face_id,
                })
            }
            other => {
                return Err(CodecError::InvalidTag {
                    kind: "value",
                    tag: other,
                });
            }
        })
    }

    fn table(&mut self, depth: usize) -> Result<NetValue, CodecError> {
        if depth >= MAX_TABLE_DEPTH {
            return Err(CodecError::LimitExceeded { limit: "depth" });
        }
        let index = self.reader.u32()? as usize;
        if index != self.tables.len() || index >= MAX_TABLES {
            return Err(CodecError::UnknownTable(index as u32));
        }
        let count = self.reader.count(MAX_TABLE_ENTRIES)?;
        self.tables.push(NetTable::default());
        let mut entries = Vec::with_capacity(count.min(1024));
        for _ in 0..count {
            let key = match self.value(depth + 1)? {
                NetValue::Number(value) => NetKey::Number(value),
                NetValue::String(bytes) => NetKey::String(bytes),
                other => {
                    return Err(CodecError::InvalidTag {
                        kind: "table key",
                        tag: match other {
                            NetValue::Bool(_) => TAG_BOOL,
                            _ => TAG_NIL,
                        },
                    });
                }
            };
            let value = self.value(depth + 1)?;
            entries.push((key, value));
        }
        let slot = self
            .tables
            .get_mut(index)
            .ok_or(CodecError::UnknownTable(index as u32))?;
        slot.entries = entries;
        self.complete = self.tables.len();
        Ok(NetValue::Table(TableId::new(index as u32)))
    }
}

fn encode_cframe(writer: &mut Writer, value: CFrame) {
    for component in value.get_components() {
        writer.f32(component);
    }
}

fn decode_cframe(reader: &mut Reader<'_>) -> Result<CFrame, CodecError> {
    let mut components = [0.0_f32; 12];
    for component in &mut components {
        *component = reader.f32()?;
    }
    Ok(CFrame::from_components(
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
    ))
}

fn encode_content(writer: &mut Writer, value: &ContentValue) -> Result<(), CodecError> {
    match value {
        ContentValue::None => writer.u8(0),
        ContentValue::Uri(uri) => {
            writer.u8(1);
            writer.string(uri)?;
        }
        ContentValue::Object(referent) => {
            writer.u8(2);
            match referent {
                Some(id) => {
                    writer.bool(true);
                    writer.u64(id.get());
                }
                None => writer.bool(false),
            }
        }
    }
    Ok(())
}

fn decode_content(reader: &mut Reader<'_>) -> Result<ContentValue, CodecError> {
    Ok(match reader.u8()? {
        0 => ContentValue::None,
        1 => ContentValue::Uri(reader.string()?),
        2 => {
            if reader.bool()? {
                let raw = reader.u64()?;
                ContentValue::Object(Some(
                    NetId::new(raw).ok_or(CodecError::OutOfRange { ty: "NetId" })?,
                ))
            } else {
                ContentValue::Object(None)
            }
        }
        tag => {
            return Err(CodecError::InvalidTag {
                kind: "content kind",
                tag,
            });
        }
    })
}

fn encode_datatype(writer: &mut Writer, value: &Datatype) -> Result<(), CodecError> {
    match value {
        Datatype::Axes(value) => {
            writer.u8(DT_AXES);
            writer.bool(value.x);
            writer.bool(value.y);
            writer.bool(value.z);
        }
        Datatype::Faces(value) => {
            writer.u8(DT_FACES);
            writer.bool(value.right);
            writer.bool(value.top);
            writer.bool(value.back);
            writer.bool(value.left);
            writer.bool(value.bottom);
            writer.bool(value.front);
        }
        Datatype::BrickColor(value) => {
            writer.u8(DT_BRICK_COLOR);
            writer.u16(value.number);
        }
        Datatype::CFrame(value) => {
            writer.u8(DT_CFRAME);
            encode_cframe(writer, *value);
        }
        Datatype::Color3(value) => {
            writer.u8(DT_COLOR3);
            writer.f32(value.r);
            writer.f32(value.g);
            writer.f32(value.b);
        }
        Datatype::Color3uint8(value) => {
            writer.u8(DT_COLOR3UINT8);
            writer.u8(value.r);
            writer.u8(value.g);
            writer.u8(value.b);
        }
        Datatype::ColorSequence(value) => {
            writer.u8(DT_COLOR_SEQUENCE);
            writer.count(value.keypoints().len())?;
            for keypoint in value.keypoints() {
                writer.f32(keypoint.time());
                writer.f32(keypoint.value().r);
                writer.f32(keypoint.value().g);
                writer.f32(keypoint.value().b);
            }
        }
        Datatype::NumberSequence(value) => {
            writer.u8(DT_NUMBER_SEQUENCE);
            writer.count(value.keypoints().len())?;
            for keypoint in value.keypoints() {
                writer.f32(keypoint.time());
                writer.f32(keypoint.value());
                writer.f32(keypoint.envelope());
            }
        }
        Datatype::NumberRange(value) => {
            writer.u8(DT_NUMBER_RANGE);
            writer.f32(value.min());
            writer.f32(value.max());
        }
        Datatype::Ray(value) => {
            writer.u8(DT_RAY);
            encode_vector3(writer, value.origin);
            encode_vector3(writer, value.direction);
        }
        Datatype::Rect(value) => {
            writer.u8(DT_RECT);
            writer.f32(value.min().x);
            writer.f32(value.min().y);
            writer.f32(value.max().x);
            writer.f32(value.max().y);
        }
        Datatype::Region3(value) => {
            writer.u8(DT_REGION3);
            encode_vector3(writer, value.min);
            encode_vector3(writer, value.max);
        }
        Datatype::Region3int16(value) => {
            writer.u8(DT_REGION3INT16);
            encode_vector3int16(writer, value.min);
            encode_vector3int16(writer, value.max);
        }
        Datatype::UDim(value) => {
            writer.u8(DT_UDIM);
            writer.f32(value.scale);
            writer.i32(value.offset);
        }
        Datatype::UDim2(value) => {
            writer.u8(DT_UDIM2);
            writer.f32(value.x.scale);
            writer.i32(value.x.offset);
            writer.f32(value.y.scale);
            writer.i32(value.y.offset);
        }
        Datatype::Vector2(value) => {
            writer.u8(DT_VECTOR2);
            writer.f32(value.x);
            writer.f32(value.y);
        }
        Datatype::Vector2int16(value) => {
            writer.u8(DT_VECTOR2INT16);
            writer.i16(value.x);
            writer.i16(value.y);
        }
        Datatype::Vector3(value) => {
            writer.u8(DT_VECTOR3);
            encode_vector3(writer, *value);
        }
        Datatype::Vector3int16(value) => {
            writer.u8(DT_VECTOR3INT16);
            encode_vector3int16(writer, *value);
        }
    }
    Ok(())
}

fn encode_vector3(writer: &mut Writer, value: Vector3) {
    writer.f32(value.x);
    writer.f32(value.y);
    writer.f32(value.z);
}

fn encode_vector3int16(writer: &mut Writer, value: Vector3int16) {
    writer.i16(value.x);
    writer.i16(value.y);
    writer.i16(value.z);
}

fn decode_vector3(reader: &mut Reader<'_>) -> Result<Vector3, CodecError> {
    Ok(Vector3::new(reader.f32()?, reader.f32()?, reader.f32()?))
}

fn decode_vector3int16(reader: &mut Reader<'_>) -> Result<Vector3int16, CodecError> {
    Ok(Vector3int16::new(
        reader.i16()?,
        reader.i16()?,
        reader.i16()?,
    ))
}

fn decode_datatype(reader: &mut Reader<'_>) -> Result<Datatype, CodecError> {
    Ok(match reader.u8()? {
        DT_AXES => Datatype::Axes(Axes {
            x: reader.bool()?,
            y: reader.bool()?,
            z: reader.bool()?,
        }),
        DT_FACES => Datatype::Faces(Faces {
            right: reader.bool()?,
            top: reader.bool()?,
            back: reader.bool()?,
            left: reader.bool()?,
            bottom: reader.bool()?,
            front: reader.bool()?,
        }),
        DT_BRICK_COLOR => Datatype::BrickColor(BrickColor::from_number(reader.u16()?)),
        DT_CFRAME => Datatype::CFrame(decode_cframe(reader)?),
        DT_COLOR3 => Datatype::Color3(Color3::new(reader.f32()?, reader.f32()?, reader.f32()?)),
        DT_COLOR3UINT8 => Datatype::Color3uint8(Color3uint8 {
            r: reader.u8()?,
            g: reader.u8()?,
            b: reader.u8()?,
        }),
        DT_COLOR_SEQUENCE => {
            let count = reader.count(20)?;
            let mut keypoints = Vec::with_capacity(count);
            for _ in 0..count {
                let time = reader.f32()?;
                let color = Color3::new(reader.f32()?, reader.f32()?, reader.f32()?);
                keypoints.push(ColorSequenceKeypoint::new(time, color).map_err(|_| {
                    CodecError::OutOfRange {
                        ty: "ColorSequence",
                    }
                })?);
            }
            Datatype::ColorSequence(ColorSequence::from_keypoints(keypoints).map_err(|_| {
                CodecError::OutOfRange {
                    ty: "ColorSequence",
                }
            })?)
        }
        DT_NUMBER_SEQUENCE => {
            let count = reader.count(20)?;
            let mut keypoints = Vec::with_capacity(count);
            for _ in 0..count {
                keypoints.push(
                    NumberSequenceKeypoint::new_with_envelope(
                        reader.f32()?,
                        reader.f32()?,
                        reader.f32()?,
                    )
                    .map_err(|_| CodecError::OutOfRange {
                        ty: "NumberSequence",
                    })?,
                );
            }
            Datatype::NumberSequence(NumberSequence::from_keypoints(keypoints).map_err(|_| {
                CodecError::OutOfRange {
                    ty: "NumberSequence",
                }
            })?)
        }
        DT_NUMBER_RANGE => Datatype::NumberRange(
            NumberRange::try_new(reader.f32()?, reader.f32()?)
                .map_err(|_| CodecError::OutOfRange { ty: "NumberRange" })?,
        ),
        DT_RAY => Datatype::Ray(Ray {
            origin: decode_vector3(reader)?,
            direction: decode_vector3(reader)?,
        }),
        DT_RECT => Datatype::Rect(Rect::from_corners(
            reader.f32()?,
            reader.f32()?,
            reader.f32()?,
            reader.f32()?,
        )),
        DT_REGION3 => Datatype::Region3(Region3 {
            min: decode_vector3(reader)?,
            max: decode_vector3(reader)?,
        }),
        DT_REGION3INT16 => Datatype::Region3int16(Region3int16 {
            min: decode_vector3int16(reader)?,
            max: decode_vector3int16(reader)?,
        }),
        DT_UDIM => Datatype::UDim(UDim {
            scale: reader.f32()?,
            offset: reader.i32()?,
        }),
        DT_UDIM2 => {
            let x = UDim {
                scale: reader.f32()?,
                offset: reader.i32()?,
            };
            let y = UDim {
                scale: reader.f32()?,
                offset: reader.i32()?,
            };
            Datatype::UDim2(UDim2::from_udims(x, y))
        }
        DT_VECTOR2 => Datatype::Vector2(Vector2::new(reader.f32()?, reader.f32()?)),
        DT_VECTOR2INT16 => Datatype::Vector2int16(Vector2int16::new(reader.i16()?, reader.i16()?)),
        DT_VECTOR3 => Datatype::Vector3(decode_vector3(reader)?),
        DT_VECTOR3INT16 => Datatype::Vector3int16(decode_vector3int16(reader)?),
        tag => {
            return Err(CodecError::InvalidTag {
                kind: "datatype",
                tag,
            });
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_scalars() {
        let values = vec![
            NetValue::Nil,
            NetValue::Bool(true),
            NetValue::Number(0.1 + 0.2),
            NetValue::Int32(-7),
            NetValue::Int64(i64::MAX),
            NetValue::String(b"hello".to_vec()),
            NetValue::Instance(None),
            NetValue::Instance(Some(NetId::new(42).expect("nonzero"))),
            NetValue::Enum {
                enumeration: "Material".to_owned(),
                value: 256,
            },
        ];
        let bytes = encode_tuple(&NetGraph::new(), &values).expect("encode");
        let decoded = decode_tuple(&bytes).expect("decode");
        assert_eq!(decoded.values, values);
        assert!(decoded.graph.is_empty());
    }

    #[test]
    fn shared_tables_are_alias_preserving() {
        let mut graph = NetGraph::new();
        let shared = graph.new_table();
        graph
            .insert(
                shared,
                NetValue::String(b"v".to_vec()),
                NetValue::Number(1.0),
            )
            .expect("insert");
        let outer = graph
            .add_table([
                (NetValue::String(b"a".to_vec()), NetValue::Table(shared)),
                (NetValue::String(b"b".to_vec()), NetValue::Table(shared)),
            ])
            .expect("outer");
        let bytes = encode_tuple(&graph, &[outer]).expect("encode");
        let decoded = decode_tuple(&bytes).expect("decode");
        let NetValue::Table(outer_id) = decoded.values[0] else {
            panic!("outer is a table");
        };
        let outer = decoded.graph.get_table(outer_id).expect("outer table");
        let a = outer.get(&NetKey::String(b"a".to_vec())).expect("a");
        let b = outer.get(&NetKey::String(b"b".to_vec())).expect("b");
        assert_eq!(a, b);
    }

    #[test]
    fn cycles_are_rejected() {
        let mut graph = NetGraph::new();
        let table = graph.new_table();
        graph
            .insert(
                table,
                NetValue::String(b"self".to_vec()),
                NetValue::Table(table),
            )
            .expect("insert");
        let error = encode_tuple(&graph, &[NetValue::Table(table)]).expect_err("cycle rejected");
        assert_eq!(error, CodecError::CyclicTable);
    }

    #[test]
    fn keys_follow_the_script_rules() {
        let mut graph = NetGraph::new();
        let instance = NetValue::Instance(Some(NetId::new(9).expect("nonzero")));
        let outer = graph
            .add_table([
                (instance, NetValue::Bool(true)),
                (NetValue::Bool(false), NetValue::String(b"no".to_vec())),
                (NetValue::Number(1.0), NetValue::String(b"number".to_vec())),
                (NetValue::String(b"k".to_vec()), NetValue::Nil),
            ])
            .expect("outer");
        let bytes = encode_tuple(&graph, &[outer]).expect("encode");
        let decoded = decode_tuple(&bytes).expect("decode");
        let NetValue::Table(id) = decoded.values[0] else {
            panic!("table");
        };
        let table = decoded.graph.get_table(id).expect("table");
        let keys: Vec<_> = table.entries().iter().map(|(key, _)| key.clone()).collect();
        assert!(keys.contains(&NetKey::String(b"Instance:9".to_vec())));
        assert!(keys.contains(&NetKey::String(b"false".to_vec())));
        assert!(keys.contains(&NetKey::Number(1.0)));
        assert_eq!(table.len(), 3, "a nil value is not stored");
    }

    #[test]
    fn unsupported_values_become_nil() {
        let values = vec![
            NetValue::Unsupported(UnsupportedKind::Function),
            NetValue::Unsupported(UnsupportedKind::Thread),
        ];
        let bytes = encode_tuple(&NetGraph::new(), &values).expect("encode");
        let decoded = decode_tuple(&bytes).expect("decode");
        assert_eq!(decoded.values, vec![NetValue::Nil, NetValue::Nil]);
    }

    #[test]
    fn every_datatype_round_trips() {
        let values = vec![
            NetValue::Datatype(Datatype::Axes(Axes {
                x: true,
                y: false,
                z: true,
            })),
            NetValue::Datatype(Datatype::Faces(Faces {
                right: true,
                ..Faces::default()
            })),
            NetValue::Datatype(Datatype::BrickColor(BrickColor::from_number(194))),
            NetValue::Datatype(Datatype::CFrame(CFrame::new(1.0, 2.0, 3.0))),
            NetValue::Datatype(Datatype::Color3(Color3::new(0.1, 0.2, 0.3))),
            NetValue::Datatype(Datatype::Color3uint8(Color3uint8 { r: 1, g: 2, b: 3 })),
            NetValue::Datatype(Datatype::ColorSequence(
                ColorSequence::constant(Color3::new(0.5, 0.25, 0.125)).expect("constant"),
            )),
            NetValue::Datatype(Datatype::NumberSequence(NumberSequence::linear(0.0, 1.0))),
            NetValue::Datatype(Datatype::NumberRange(
                NumberRange::try_new(1.0, 2.0).expect("range"),
            )),
            NetValue::Datatype(Datatype::Ray(Ray::new(
                Vector3::new(1.0, 0.0, 0.0),
                Vector3::new(0.0, 1.0, 0.0),
            ))),
            NetValue::Datatype(Datatype::Rect(Rect::from_corners(0.0, 1.0, 2.0, 3.0))),
            NetValue::Datatype(Datatype::Region3(Region3::new(Vector3::ZERO, Vector3::ONE))),
            NetValue::Datatype(Datatype::Region3int16(Region3int16::new(
                Vector3int16::new(-1, 0, 1),
                Vector3int16::new(2, 3, 4),
            ))),
            NetValue::Datatype(Datatype::UDim(UDim {
                scale: 0.5,
                offset: 4,
            })),
            NetValue::Datatype(Datatype::UDim2(UDim2::from_udims(
                UDim {
                    scale: 0.5,
                    offset: 4,
                },
                UDim {
                    scale: 1.5,
                    offset: -2,
                },
            ))),
            NetValue::Datatype(Datatype::Vector2(Vector2::new(1.0, 2.0))),
            NetValue::Datatype(Datatype::Vector2int16(Vector2int16::new(-1, 2))),
            NetValue::Datatype(Datatype::Vector3(Vector3::new(1.0, 2.0, 3.0))),
            NetValue::Datatype(Datatype::Vector3int16(Vector3int16::new(1, -2, 3))),
        ];
        let bytes = encode_tuple(&NetGraph::new(), &values).expect("encode");
        let decoded = decode_tuple(&bytes).expect("decode");
        assert_eq!(decoded.values.len(), values.len());
        for (decoded, original) in decoded.values.iter().zip(&values) {
            match (decoded, original) {
                (
                    NetValue::Datatype(Datatype::ColorSequence(a)),
                    NetValue::Datatype(Datatype::ColorSequence(b)),
                ) => {
                    assert_eq!(a.keypoints().len(), b.keypoints().len());
                    for (a, b) in a.keypoints().iter().zip(b.keypoints()) {
                        assert_eq!(a.time(), b.time());
                        assert_eq!(a.value(), b.value());
                    }
                }
                _ => assert_eq!(decoded, original),
            }
        }
    }

    #[test]
    fn property_values_convert_both_ways() {
        let map = |referent: Ref| (referent.get() == 5).then(|| NetId::new(7).expect("nonzero"));
        let resolve = |id: NetId| (id.get() == 7).then(|| Ref::new(5).expect("nonzero"));
        let values = [
            Variant::Bool(true),
            Variant::Int32(3),
            Variant::Int64(4),
            Variant::Float32(0.5),
            Variant::Float64(0.25),
            Variant::String("text".to_owned()),
            Variant::Ref(Ref::new(5)),
            Variant::Ref(None),
            Variant::Enum(EnumValue(17)),
        ];
        for value in values {
            let enumeration = matches!(value, Variant::Enum(_)).then_some("Material");
            let encoded = NetValue::from_variant(&value, enumeration, &map).expect("convert");
            let decoded = encoded
                .to_variant(Some(value.ty()), &resolve)
                .expect("back");
            match (value, decoded) {
                (Variant::Float32(a), Variant::Float32(b)) => assert_eq!(a, b),
                (a, b) => assert_eq!(a, b),
            }
        }
    }
}
