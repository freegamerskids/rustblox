//! Fast flags, engine features and the `settings()` lookup table.
//!
//! Core scripts define their own Lua defaults with `DefineFastFlag` and read
//! them back with `GetFastFlag`, while the engine may answer a value from the
//! platform's client settings. The store keeps the Lua default and the engine
//! override apart, so a definition never overwrites a value the local settings
//! or command line supplied.

use std::collections::{HashMap, HashSet};

use rbx_variant::Variant;

/// A typed fast-flag value.
#[derive(Debug, Clone, PartialEq)]
pub enum FlagValue {
    /// `FFlag<Name>`.
    Bool(bool),
    /// `FInt<Name>`.
    Int(i64),
    /// `FString<Name>`.
    String(String),
}

impl FlagValue {
    /// Converts from a reflected property value, ignoring other types.
    pub fn from_variant(value: &Variant) -> Option<Self> {
        match value {
            Variant::Bool(value) => Some(Self::Bool(*value)),
            Variant::Int32(value) => Some(Self::Int(i64::from(*value))),
            Variant::Int64(value) => Some(Self::Int(*value)),
            Variant::Float32(value) => Some(Self::Int(*value as i64)),
            Variant::Float64(value) => Some(Self::Int(*value as i64)),
            Variant::String(value) => Some(Self::String(value.clone())),
            _ => None,
        }
    }
}

/// The process-local flag and engine-feature table of one script context.
#[derive(Debug, Default)]
pub(crate) struct FastFlags {
    defined: HashMap<String, FlagValue>,
    overrides: HashMap<String, FlagValue>,
    features: HashSet<String>,
    loaded: bool,
    reported: HashSet<String>,
}

impl FastFlags {
    /// Stores a Lua definition without replacing an existing engine override.
    pub(crate) fn define(&mut self, name: String, default: FlagValue) -> FlagValue {
        self.defined
            .entry(name.clone())
            .or_insert_with(|| default.clone());
        self.effective(&name).unwrap_or(default)
    }

    /// Returns the value a script should observe.
    pub(crate) fn effective(&self, name: &str) -> Option<FlagValue> {
        self.overrides
            .get(name)
            .or_else(|| self.defined.get(name))
            .cloned()
    }

    /// Answers one engine feature.
    pub(crate) fn engine_feature(&self, name: &str) -> bool {
        self.features.contains(name)
    }

    /// Sets an engine-provided override.
    pub(crate) fn set_override(&mut self, name: String, value: FlagValue) {
        self.overrides.insert(name, value);
    }

    /// Sets an engine feature.
    pub(crate) fn set_engine_feature(&mut self, name: String, enabled: bool) {
        if enabled {
            self.features.insert(name);
        } else {
            self.features.remove(&name);
        }
    }

    /// Whether the local settings were applied.
    pub(crate) fn loaded(&self) -> bool {
        self.loaded
    }

    /// Marks the local settings as applied.
    pub(crate) fn set_loaded(&mut self, loaded: bool) {
        self.loaded = loaded;
    }

    /// Records the first read of an undefined flag and returns the
    /// diagnostic text, if this read is the first.
    pub(crate) fn report_missing(&mut self, name: &str) -> Option<String> {
        if self.defined.contains_key(name) || self.overrides.contains_key(name) {
            return None;
        }
        if self.reported.insert(name.to_owned()) {
            Some(format!(
                "Fast flag {name} was referenced from Lua but is not defined"
            ))
        } else {
            None
        }
    }
}
