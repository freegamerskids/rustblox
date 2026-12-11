//! The crate-local value model used by the local service backends.
//!
//! [`Value`] is deliberately not `rbx_variant::Variant`: `rbx-services` sits
//! below the script host and does not depend on the dom or the Luau bridge.
//! The host converts its variant and Luau values into this model and converts
//! decoded values back.
//!
//! The model mirrors the JSON-shaped subset of a Luau value:
//!
//! - strings and table keys are raw UTF-8 byte strings, because Luau strings
//!   are byte strings and the canonical JSON encoder owns the UTF-8 check;
//! - tables keep their numeric and string keys separate so array-versus-object
//!   classification, holes and mixed tables follow `docs/spec/server-services.md`
//!   section 8.2 exactly;
//! - [`Value::Buffer`] is a separate kind and encodes with the buffer marker;
//! - [`Value::Unsupported`] and [`TableKey::Unsupported`] carry a host value
//!   that has no JSON representation. They exist so the canonical error texts
//!   for those values are produced here, not duplicated in the host.

use std::collections::BTreeMap;
use std::fmt;

/// A kind of host value that has no canonical JSON representation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsupportedType {
    /// A function value.
    Function,
    /// A coroutine or thread value.
    Thread,
    /// A userdata value without a JSON mapping.
    Userdata,
    /// An `Instance` reference.
    Instance,
    /// An `EnumItem`.
    EnumItem,
    /// An `RBXScriptSignal`.
    Signal,
    /// An `RBXScriptConnection`.
    Connection,
    /// A `Secret` value.
    Secret,
}

impl UnsupportedType {
    /// The canonical type name used in service error messages.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::Thread => "thread",
            Self::Userdata => "userdata",
            Self::Instance => "Instance",
            Self::EnumItem => "EnumItem",
            Self::Signal => "RBXScriptSignal",
            Self::Connection => "RBXScriptConnection",
            Self::Secret => "Secret",
        }
    }
}

impl fmt::Display for UnsupportedType {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// One key of a [`Table`].
///
/// A numeric key is compared by value, with `-0` equal to `0`, matching Luau
/// table keys. A string key is an arbitrary byte string; validation happens
/// when the table is encoded.
#[derive(Debug, Clone, PartialEq)]
pub enum TableKey {
    /// A numeric key.
    Number(f64),
    /// A byte-string key.
    String(Vec<u8>),
    /// A host key type that has no JSON representation.
    Unsupported,
}

impl TableKey {
    /// Creates a numeric key, normalising `-0` to `0`.
    pub fn number(value: f64) -> Self {
        if value == 0.0 {
            Self::Number(0.0)
        } else {
            Self::Number(value)
        }
    }

    /// Creates a string key from bytes.
    pub fn string(bytes: impl Into<Vec<u8>>) -> Self {
        Self::String(bytes.into())
    }

    /// Creates a string key from a Rust string.
    pub fn str(value: &str) -> Self {
        Self::String(value.as_bytes().to_vec())
    }

    /// The number when this is a numeric key.
    pub fn as_number(&self) -> Option<f64> {
        match self {
            Self::Number(value) => Some(*value),
            _ => None,
        }
    }

    /// The bytes when this is a string key.
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::String(bytes) => Some(bytes),
            _ => None,
        }
    }
}

impl Eq for TableKey {}

impl PartialOrd for TableKey {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for TableKey {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        // The table map's own order is only for deterministic storage; the
        // JSON encoder sorts object keys by their converted text separately.
        match (self, other) {
            (Self::Number(left), Self::Number(right)) => {
                let left = if *left == 0.0 { 0.0 } else { *left };
                let right = if *right == 0.0 { 0.0 } else { *right };
                left.total_cmp(&right)
            }
            (Self::String(left), Self::String(right)) => left.cmp(right),
            (Self::Number(_), _) => std::cmp::Ordering::Less,
            (Self::String(_), Self::Number(_)) => std::cmp::Ordering::Greater,
            (Self::String(_), Self::Unsupported) => std::cmp::Ordering::Less,
            (Self::Unsupported, Self::Unsupported) => std::cmp::Ordering::Equal,
            (Self::Unsupported, _) => std::cmp::Ordering::Greater,
        }
    }
}

/// A Luau-like table: string and numeric keys, no metatable, no identity.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Table {
    entries: BTreeMap<TableKey, Value>,
}

impl Table {
    /// Creates an empty table.
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts or replaces one entry.
    pub fn insert(&mut self, key: TableKey, value: Value) -> Option<Value> {
        self.entries.insert(key, value)
    }

    /// Inserts a string-keyed entry.
    pub fn insert_str(&mut self, key: &str, value: Value) -> Option<Value> {
        self.insert(TableKey::str(key), value)
    }

    /// Inserts a numeric entry.
    pub fn insert_number(&mut self, key: f64, value: Value) -> Option<Value> {
        self.insert(TableKey::number(key), value)
    }

    /// Looks an entry up.
    pub fn get(&self, key: &TableKey) -> Option<&Value> {
        self.entries.get(key)
    }

    /// Looks a string-keyed entry up.
    pub fn get_str(&self, key: &str) -> Option<&Value> {
        self.entries.get(&TableKey::str(key))
    }

    /// Looks a numeric entry up.
    pub fn get_number(&self, key: f64) -> Option<&Value> {
        self.entries.get(&TableKey::number(key))
    }

    /// Removes an entry.
    pub fn remove(&mut self, key: &TableKey) -> Option<Value> {
        self.entries.remove(key)
    }

    /// The number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the table has no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The entries in canonical key order.
    pub fn entries(&self) -> impl Iterator<Item = (&TableKey, &Value)> {
        self.entries.iter()
    }

    /// Builds a table from entries. A later duplicate key wins.
    pub fn from_entries(entries: impl IntoIterator<Item = (TableKey, Value)>) -> Self {
        let mut table = Self::new();
        for (key, value) in entries {
            table.insert(key, value);
        }
        table
    }
}

/// One JSON-shaped service value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// `nil`.
    Null,
    /// A boolean.
    Bool(bool),
    /// An IEEE-754 binary64 number.
    Number(f64),
    /// A byte string. It must be valid UTF-8 to be encoded.
    String(Vec<u8>),
    /// A binary buffer.
    Buffer(Vec<u8>),
    /// A table.
    Table(Table),
    /// A cycle marker produced by the host while it walks a Luau table.
    ///
    /// The model itself owns its children, so a real cycle cannot be built
    /// here. The Luau-to-model conversion inserts this marker at the point
    /// where it detects a repeated table, and the canonical encoder turns it
    /// into the documented `cyclic table` error.
    Cyclic,
    /// A host value with no JSON representation.
    Unsupported(UnsupportedType),
}

impl Value {
    /// Creates a string value from a Rust string.
    pub fn str(value: &str) -> Self {
        Self::String(value.as_bytes().to_vec())
    }

    /// Creates a string value from bytes.
    pub fn bytes(value: impl Into<Vec<u8>>) -> Self {
        Self::String(value.into())
    }

    /// Creates a contiguous array table from values, using keys `1..=n`.
    pub fn array(values: impl IntoIterator<Item = Value>) -> Self {
        let mut table = Table::new();
        for (index, value) in values.into_iter().enumerate() {
            table.insert(TableKey::Number(index as f64 + 1.0), value);
        }
        Self::Table(table)
    }

    /// Creates an object table from string-keyed entries.
    pub fn object(entries: impl IntoIterator<Item = (String, Value)>) -> Self {
        let mut table = Table::new();
        for (key, value) in entries {
            table.insert(TableKey::String(key.into_bytes()), value);
        }
        Self::Table(table)
    }

    /// The canonical type name for error messages.
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Null => "nil",
            Self::Bool(_) => "boolean",
            Self::Number(_) => "number",
            Self::String(_) => "string",
            Self::Buffer(_) => "buffer",
            Self::Table(_) | Self::Cyclic => "table",
            Self::Unsupported(kind) => kind.as_str(),
        }
    }

    /// The valid UTF-8 text of a string value, if it is one.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(bytes) => std::str::from_utf8(bytes).ok(),
            _ => None,
        }
    }

    /// The table inside this value, if it is one.
    pub fn as_table(&self) -> Option<&Table> {
        match self {
            Self::Table(table) => Some(table),
            _ => None,
        }
    }

    /// The number when this is a numeric value.
    pub fn as_number(&self) -> Option<f64> {
        match self {
            Self::Number(value) => Some(*value),
            _ => None,
        }
    }

    /// The boolean when this is a boolean value.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    /// Whether this is a numeric value with an integral finite value.
    pub fn as_integer(&self) -> Option<i64> {
        let value = self.as_number()?;
        if value.is_finite()
            && value.fract() == 0.0
            && value >= i64::MIN as f64
            && value <= i64::MAX as f64
        {
            Some(value as i64)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negative_zero_numeric_key_matches_zero() {
        let mut table = Table::new();
        table.insert_number(-0.0, Value::Number(1.0));
        assert_eq!(table.get_number(0.0), Some(&Value::Number(1.0)));
    }

    #[test]
    fn duplicate_keys_replace() {
        let mut table = Table::new();
        table.insert_str("a", Value::Number(1.0));
        table.insert_str("a", Value::Number(2.0));
        assert_eq!(table.len(), 1);
        assert_eq!(table.get_str("a"), Some(&Value::Number(2.0)));
    }

    #[test]
    fn array_helper_uses_one_based_keys() {
        let value = Value::array([Value::Bool(true), Value::Null]);
        let table = value.as_table().expect("table");
        assert_eq!(table.get_number(1.0), Some(&Value::Bool(true)));
        assert_eq!(table.get_number(2.0), Some(&Value::Null));
    }
}
