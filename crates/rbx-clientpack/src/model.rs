//! Flattening a binary Roblox model into a script pack.

use std::collections::{BTreeMap, HashSet};

use rbx_variant::{Ref, Variant};

use crate::Error;
use crate::compiled::{self, Bytecode, COMPILED_SOURCE_MAGIC};

/// What kind of instance an entry is.
///
/// Only these classes occur in the 0.750 packs, but any other class name is
/// preserved in [`InstanceClass::Other`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstanceClass {
    /// An organisational folder.
    Folder,
    /// A `ModuleScript`.
    ModuleScript,
    /// A `LocalScript`.
    LocalScript,
    /// A server `Script`.
    Script,
    /// A `StringValue` (the core-script asset table).
    StringValue,
    /// A `LocalizationTable`.
    LocalizationTable,
    /// Any other class name.
    Other(String),
}

impl InstanceClass {
    /// Classifies a class name.
    pub fn from_name(name: &str) -> Self {
        match name {
            "Folder" => Self::Folder,
            "ModuleScript" => Self::ModuleScript,
            "LocalScript" => Self::LocalScript,
            "Script" => Self::Script,
            "StringValue" => Self::StringValue,
            "LocalizationTable" => Self::LocalizationTable,
            other => Self::Other(other.to_owned()),
        }
    }

    /// The class name.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Folder => "Folder",
            Self::ModuleScript => "ModuleScript",
            Self::LocalScript => "LocalScript",
            Self::Script => "Script",
            Self::StringValue => "StringValue",
            Self::LocalizationTable => "LocalizationTable",
            Self::Other(name) => name,
        }
    }

    /// Whether the class carries executable Luau.
    pub fn is_script(&self) -> bool {
        matches!(self, Self::ModuleScript | Self::LocalScript | Self::Script)
    }
}

/// A script's source as stored in the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// Plain Luau text.
    Text(String),
    /// A serialized Luau chunk behind [`COMPILED_SOURCE_MAGIC`].
    Bytecode(Bytecode),
}

impl Source {
    /// A short name for the encoding, for manifests and reports.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Text(_) => "text",
            Self::Bytecode(_) => "bytecode",
        }
    }

    /// The number of stored bytes, excluding the compiled-source signature.
    pub fn len(&self) -> usize {
        match self {
            Self::Text(text) => text.len(),
            Self::Bytecode(bytecode) => bytecode.payload.len(),
        }
    }

    /// Whether the source is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The bytecode version, when this is compiled source.
    pub fn bytecode_version(&self) -> Option<u8> {
        match self {
            Self::Text(_) => None,
            Self::Bytecode(bytecode) => Some(bytecode.version),
        }
    }
}

/// One instance in a script pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Destination path with the pack containers removed, joined by `/`.
    ///
    /// `PatchRoot/DataModelInstances/CoreGui/RobloxGui/Modules/X` becomes
    /// `CoreGui/RobloxGui/Modules/X`; `PatchRoot/CoreScripts/StarterScript`
    /// becomes `CoreScripts/StarterScript`.
    pub path: String,
    /// The instance path inside the model, including `PatchRoot`.
    pub raw_path: String,
    /// The instance class.
    pub class: InstanceClass,
    /// The script source, when the instance has one.
    pub source: Option<Source>,
    /// The raw `AttributesSerialize` payload, when non-empty.
    pub attributes: Option<Vec<u8>>,
}

/// A model's flattened script tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pack {
    /// A short name, which is the model's file stem for an archive entry.
    pub name: String,
    /// Where the model came from, for reports.
    pub origin: String,
    /// Whether the root is the engine's `PatchRoot` script-pack container.
    pub patch_root: bool,
    /// Instances in document order.
    pub entries: Vec<Entry>,
}

impl Pack {
    /// Counts instances, scripts, source encodings and source bytes.
    pub fn stats(&self) -> Stats {
        let mut stats = Stats::default();
        for entry in &self.entries {
            stats.instances += 1;
            if entry.class == InstanceClass::Folder {
                stats.folders += 1;
            }
            if entry.class.is_script() {
                stats.scripts += 1;
            }
            match &entry.source {
                Some(Source::Text(text)) => {
                    stats.text_sources += 1;
                    stats.source_bytes += text.len();
                }
                Some(Source::Bytecode(bytecode)) => {
                    stats.bytecode_sources += 1;
                    stats.source_bytes += bytecode.payload.len();
                    *stats.bytecode_versions.entry(bytecode.version).or_default() += 1;
                }
                None => {}
            }
        }
        stats
    }
}

/// Aggregate counts for one [`Pack`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stats {
    /// Every instance, including folders and values.
    pub instances: usize,
    /// Instances whose class is `Folder`.
    pub folders: usize,
    /// Instances whose class is a script.
    pub scripts: usize,
    /// Scripts carrying plain text.
    pub text_sources: usize,
    /// Scripts carrying compiled source.
    pub bytecode_sources: usize,
    /// Total stored source bytes after the eight-byte signature.
    pub source_bytes: usize,
    /// Compiled scripts by bytecode version.
    pub bytecode_versions: BTreeMap<u8, usize>,
}

/// Parses a binary Roblox model into a [`Pack`].
///
/// `name` is used as the pack name; [`crate::extract`] derives it from the
/// model's entry name.
pub fn pack_from_model(bytes: &[u8], name: impl Into<String>) -> Result<Pack, Error> {
    let tree = rbx_formats::binary::read(bytes).map_err(Error::Model)?;
    let name = name.into();
    let origin = format!("{name}.rbxm");
    let mut entries = Vec::new();
    let mut visited = HashSet::new();

    let patch_root = tree.roots.len() == 1
        && tree
            .items
            .get(&tree.roots[0])
            .is_some_and(|item| item.class == "Folder" && item_name(item) == "PatchRoot");

    for root in &tree.roots {
        walk(
            &tree,
            *root,
            &mut Vec::new(),
            patch_root,
            &mut visited,
            &mut entries,
        )?;
    }

    Ok(Pack {
        name,
        origin,
        patch_root,
        entries,
    })
}

fn walk(
    tree: &rbx_formats::Tree,
    reference: Ref,
    components: &mut Vec<String>,
    strip_containers: bool,
    visited: &mut HashSet<Ref>,
    entries: &mut Vec<Entry>,
) -> Result<(), Error> {
    if !visited.insert(reference) {
        return Ok(());
    }
    let Some(item) = tree.items.get(&reference) else {
        return Ok(());
    };
    let name = item_name(item);
    let container_root =
        strip_containers && components.is_empty() && item.class == "Folder" && name == "PatchRoot";
    components.push(name);
    if !container_root && let Some(destination) = destination_path(components, strip_containers) {
        let source = source_of(item).map_err(|error| error.with_path(&destination))?;
        entries.push(Entry {
            path: destination.join("/"),
            raw_path: components.join("/"),
            class: InstanceClass::from_name(&item.class),
            source,
            attributes: attributes_of(item),
        });
    }

    for child in &item.children {
        walk(tree, *child, components, strip_containers, visited, entries)?;
    }

    components.pop();
    Ok(())
}

fn destination_path(components: &[String], strip_containers: bool) -> Option<Vec<String>> {
    let mut destination: &[String] = components;
    if strip_containers {
        if destination.first().is_some_and(|part| part == "PatchRoot") {
            destination = &destination[1..];
        }
        if destination
            .first()
            .is_some_and(|part| part == "DataModelInstances")
        {
            destination = &destination[1..];
        }
    }
    if destination.is_empty() {
        None
    } else {
        Some(destination.to_vec())
    }
}

fn item_name(item: &rbx_formats::Item) -> String {
    match item.properties.get("Name") {
        Some(Variant::String(name)) => name.clone(),
        _ => String::new(),
    }
}

enum SourceError {
    UnsupportedEncoding,
    UnsupportedVersion(u8),
    UnsupportedTypesVersion(u8),
    Invalid(&'static str),
}

impl SourceError {
    fn with_path(self, path: &[String]) -> Error {
        let path = path.join("/");
        match self {
            Self::UnsupportedEncoding => Error::UnsupportedSourceEncoding { path },
            Self::UnsupportedVersion(version) => {
                Error::UnsupportedBytecodeVersion { path, version }
            }
            Self::UnsupportedTypesVersion(version) => {
                Error::UnsupportedTypesVersion { path, version }
            }
            Self::Invalid(reason) => Error::InvalidBytecode { path, reason },
        }
    }
}

fn source_of(item: &rbx_formats::Item) -> Result<Option<Source>, SourceError> {
    let Some(value) = item.properties.get("Source") else {
        return Ok(None);
    };
    match value {
        Variant::String(text) => Ok(Some(Source::Text(text.clone()))),
        Variant::BinaryString(bytes) => {
            if bytes.is_empty() {
                return Ok(Some(Source::Text(String::new())));
            }
            if bytes.starts_with(&COMPILED_SOURCE_MAGIC) {
                match compiled::decode(&bytes[COMPILED_SOURCE_MAGIC.len()..]) {
                    Ok(bytecode) => Ok(Some(Source::Bytecode(bytecode))),
                    Err(compiled::CompiledError::UnsupportedVersion(version)) => {
                        Err(SourceError::UnsupportedVersion(version))
                    }
                    Err(compiled::CompiledError::UnsupportedTypesVersion(version)) => {
                        Err(SourceError::UnsupportedTypesVersion(version))
                    }
                    Err(compiled::CompiledError::Truncated) => {
                        Err(SourceError::Invalid("truncated Luau container"))
                    }
                    Err(compiled::CompiledError::OutOfRange) => {
                        Err(SourceError::Invalid("out-of-range count or index"))
                    }
                    Err(compiled::CompiledError::MissingTrailer) => {
                        Err(SourceError::Invalid("missing signature trailer"))
                    }
                }
            } else {
                Err(SourceError::UnsupportedEncoding)
            }
        }
        _ => Err(SourceError::UnsupportedEncoding),
    }
}

fn attributes_of(item: &rbx_formats::Item) -> Option<Vec<u8>> {
    match item.properties.get("AttributesSerialize") {
        Some(Variant::String(text)) if !text.is_empty() => Some(text.as_bytes().to_vec()),
        Some(Variant::BinaryString(bytes)) if !bytes.is_empty() => Some(bytes.clone()),
        _ => None,
    }
}
