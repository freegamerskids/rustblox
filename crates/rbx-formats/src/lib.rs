//! Place and model files: binary and XML rbxl/rbxm readers and writers.
//!
//! Readers produce, and writers consume, a [`Tree`]: plain serialized data, independent of the live
//! instance tree in `rbx-dom`. The [`dom`] module converts between the two.

pub mod binary;
mod property_types;
pub mod xml;

use std::collections::{BTreeMap, HashMap};

use rbx_variant::{Ref, Variant};

pub mod dom;

pub use property_types::{NoPropertyTypes, PropertyType, PropertyTypes};

/// One serialized instance.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// This instance's identity within the tree.
    pub referent: Ref,
    /// Class name, e.g. `Part`.
    pub class: String,
    /// Serialized properties by serialized name, including `Name`.
    pub properties: BTreeMap<String, Variant>,
    /// Children in file order.
    pub children: Vec<Ref>,
    /// Parent, `None` for a root.
    pub parent: Option<Ref>,
}

/// A serialized place or model: a forest of [`Item`]s.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Tree {
    /// Root items in file order.
    pub roots: Vec<Ref>,
    /// Every item by referent.
    pub items: HashMap<Ref, Item>,
    /// File-level metadata entries.
    pub metadata: BTreeMap<String, String>,
}
