//! The host-neutral remote value model.
//!
//! `rbx-script` converts Luau values to a graph before it reaches this layer,
//! so the script host never sees a wire tag. [`RemoteValue`] mirrors that
//! contract: nil, booleans, numbers, strings, buffers, tables, instance
//! references, enum items and Roblox datatypes cross; every other observable
//! value has already become `nil` (`docs/spec/net-replication.md` section
//! 3.10).
//!
//! Tables live in a [`RemoteGraph`] arena so one message can share a sub-table
//! when the host built one. The public wire format has no back-reference tag
//! (application spec section 9.5, open question 12), so the codec emits a
//! separate copy for every reference. Aliasing is therefore lost across the
//! wire; that is the only shape the published tuples and dictionaries allow.

use std::fmt;

use rbx_variant::{Ref, Variant, VariantType};

use crate::roblox::join::wire_type_for_variant;

/// The identity of one table in a [`RemoteGraph`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RemoteTableId(u32);

impl RemoteTableId {
    /// Wraps a raw table index.
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    /// The raw table index.
    pub const fn get(self) -> u32 {
        self.0
    }
}

impl fmt::Display for RemoteTableId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

/// One value that crosses a remote boundary.
///
/// Values the replication rules turn into `nil` (functions, threads,
/// unsupported userdata and native vectors) are never represented; the host
/// conversion produces [`RemoteValue::Nil`] for them.
#[derive(Debug, Clone, PartialEq)]
pub enum RemoteValue {
    /// Lua `nil`, including a tuple position that must stay significant.
    Nil,
    /// A boolean.
    Bool(bool),
    /// A Luau number, stored as a double.
    Number(f64),
    /// A byte string.
    String(Vec<u8>),
    /// A Luau buffer.
    Buffer(Vec<u8>),
    /// A table reference into the enclosing [`RemoteGraph`].
    Table(RemoteTableId),
    /// An instance reference by tree handle.
    Instance(Ref),
    /// An enum item, identified by enumeration name and numeric value.
    Enum {
        /// The enumeration name, for example `"Material"`.
        enumeration: String,
        /// The item's numeric value.
        value: u32,
    },
    /// A Roblox datatype value such as `Vector3` or `CFrame`.
    Datatype(Variant),
}

impl RemoteValue {
    /// The value's kind, for diagnostics and table-key conversion.
    pub const fn type_name(&self) -> &'static str {
        match self {
            Self::Nil => "nil",
            Self::Bool(_) => "boolean",
            Self::Number(_) => "number",
            Self::String(_) => "string",
            Self::Buffer(_) => "buffer",
            Self::Table(_) => "table",
            Self::Instance(_) => "Instance",
            Self::Enum { .. } => "EnumItem",
            Self::Datatype(_) => "datatype",
        }
    }

    /// Converts a live value into its remote form.
    ///
    /// `enumeration` names the enum when `value` is a `Variant::Enum`; script
    /// enum items carry the name separately, so a host supplies it. Values the
    /// replication rules do not send become [`RemoteValue::Nil`].
    pub fn from_variant(value: &Variant, enumeration: Option<&str>) -> Self {
        match value {
            Variant::Bool(value) => Self::Bool(*value),
            Variant::Int32(value) => Self::Number(f64::from(*value)),
            Variant::Int64(value) => Self::Number(*value as f64),
            Variant::Float32(value) => Self::Number(f64::from(*value)),
            Variant::Float64(value) => Self::Number(*value),
            Variant::String(value) => Self::String(value.as_bytes().to_vec()),
            Variant::BinaryString(value) => Self::Buffer(value.clone()),
            Variant::Enum(value) => Self::Enum {
                enumeration: enumeration.unwrap_or_default().to_owned(),
                value: value.0,
            },
            Variant::Ref(Some(reference)) => Self::Instance(*reference),
            Variant::Ref(None) => Self::Nil,
            other => {
                if has_wire_encoding(other.ty()) {
                    Self::Datatype(other.clone())
                } else {
                    Self::Nil
                }
            }
        }
    }
}

/// Whether a live value kind has a documented section 9 wire body.
fn has_wire_encoding(ty: VariantType) -> bool {
    match ty {
        VariantType::OptionalCFrame
        | VariantType::Font
        | VariantType::NetAssetRef
        | VariantType::AssetContentMap
        | VariantType::UniqueId
        | VariantType::Attributes
        | VariantType::Tags => false,
        other => wire_type_for_variant(other).is_some(),
    }
}

/// One table of a [`RemoteGraph`], with its entries in insertion order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RemoteTable {
    entries: Vec<(RemoteValue, RemoteValue)>,
}

impl RemoteTable {
    /// The entries in insertion order.
    pub fn entries(&self) -> &[(RemoteValue, RemoteValue)] {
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
    pub fn get(&self, key: &RemoteValue) -> Option<&RemoteValue> {
        self.entries
            .iter()
            .find(|(existing, _)| existing == key)
            .map(|(_, value)| value)
    }
}

/// The arena of tables one remote message's values may reference.
///
/// A graph is built explicitly so a sender can share a sub-table or detect a
/// cycle before the message leaves.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RemoteGraph {
    tables: Vec<RemoteTable>,
}

impl RemoteGraph {
    /// Creates an empty graph.
    pub fn new() -> Self {
        Self::default()
    }

    /// The tables in the graph, in creation order.
    pub fn tables(&self) -> &[RemoteTable] {
        &self.tables
    }

    /// One table, if the id is in range.
    pub fn get_table(&self, id: RemoteTableId) -> Option<&RemoteTable> {
        self.tables.get(id.0 as usize)
    }

    /// The table count.
    pub fn len(&self) -> usize {
        self.tables.len()
    }

    /// Whether the graph has no tables.
    pub fn is_empty(&self) -> bool {
        self.tables.is_empty()
    }

    /// Adds an empty table and returns its id.
    pub fn new_table(&mut self) -> RemoteTableId {
        let id = RemoteTableId::new(self.tables.len() as u32);
        self.tables.push(RemoteTable::default());
        id
    }

    /// Inserts an entry, replacing an existing key.
    ///
    /// A `nil` key is rejected, and a `nil` value removes the entry, matching
    /// the Lua table semantics the replication rules describe.
    pub fn insert(
        &mut self,
        table: RemoteTableId,
        key: RemoteValue,
        value: RemoteValue,
    ) -> Result<(), crate::roblox::remote::RemoteError> {
        if matches!(key, RemoteValue::Nil) {
            return Err(crate::roblox::remote::RemoteError::NilTableKey);
        }
        let slot = self
            .tables
            .get_mut(table.0 as usize)
            .ok_or(crate::roblox::remote::RemoteError::UnknownTable(table))?;
        let existing = slot
            .entries
            .iter()
            .position(|(existing, _)| *existing == key);
        match (existing, value) {
            (Some(index), RemoteValue::Nil) => {
                slot.entries.remove(index);
            }
            (Some(index), value) => slot.entries[index].1 = value,
            (None, RemoteValue::Nil) => {}
            (None, value) => slot.entries.push((key, value)),
        }
        Ok(())
    }
}

/// One remote argument tuple together with its table arena.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RemoteArgs {
    /// The table arena for [`Self::values`].
    pub graph: RemoteGraph,
    /// The tuple positions, in order.
    pub values: Vec<RemoteValue>,
}

impl RemoteArgs {
    /// Builds a tuple with an empty table arena.
    pub fn plain(values: Vec<RemoteValue>) -> Self {
        Self {
            graph: RemoteGraph::new(),
            values,
        }
    }

    /// Splits the tuple into its graph and values.
    pub fn into_parts(self) -> (RemoteGraph, Vec<RemoteValue>) {
        (self.graph, self.values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nil_values_are_removed_and_nil_keys_rejected() {
        let mut graph = RemoteGraph::new();
        let table = graph.new_table();
        graph
            .insert(
                table,
                RemoteValue::String(b"k".to_vec()),
                RemoteValue::Number(1.0),
            )
            .unwrap();
        graph
            .insert(table, RemoteValue::String(b"k".to_vec()), RemoteValue::Nil)
            .unwrap();
        assert!(graph.get_table(table).unwrap().is_empty());
        assert!(
            graph
                .insert(table, RemoteValue::Nil, RemoteValue::Bool(true))
                .is_err()
        );
    }

    #[test]
    fn unsupported_variants_become_nil() {
        let unique_id = Variant::UniqueId(rbx_variant::UniqueId::default());
        assert_eq!(
            RemoteValue::from_variant(&unique_id, None),
            RemoteValue::Nil
        );
        let vector = Variant::Vector2(rbx_math::Vector2::ZERO);
        assert_eq!(
            RemoteValue::from_variant(&vector, None),
            RemoteValue::Datatype(vector)
        );
    }
}
