//! Loading the Studio `PlayerScripts` source package into instances.
//!
//! The Studio source tree carries the default player scripts as ordinary
//! Luau files plus the Rojo-style `*.rbxp` project files that map them onto a
//! `StarterPlayer` instance tree. This module reads those project files and
//! the files they name, builds a class-aware node tree, and creates the same
//! instances in a live [`Dom`].
//!
//! The loader never embeds or vendors Roblox's Lua. The caller supplies the
//! extracted source root that lives in the git-ignored cache; a host without
//! it keeps the original fallback modules in `rbx-corescripts`.
//!
//! Only the project files that describe the shipped default player scripts are
//! read: `default.rbxp`, `PlayerScriptsLoader.rbxp` and
//! `PlayerScriptsCommon.rbxp`. The other files in the package map the obsolete
//! pre-2018 camera/control scripts and the package's own lint layout.

use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};

use rbx_dom::{Dom, DomError, Instance};
use rbx_variant::{ProtectedString, Variant};

/// The project files that map the default player scripts.
pub const DEFAULT_PROJECT: &str = "default.rbxp";
/// The project file that maps `PlayerScriptsLoader`.
pub const LOADER_PROJECT: &str = "PlayerScriptsLoader.rbxp";
/// The project file that maps `RbxCharacterSounds`.
pub const SOUNDS_PROJECT: &str = "PlayerScriptsCommon.rbxp";

/// One script payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlayerScriptPayload {
    /// Luau source text.
    Text(String),
}

/// One instance of the default player-script tree.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerScriptNode {
    /// The instance name.
    pub name: String,
    /// The instance class, for example `ModuleScript` or `LocalScript`.
    pub class: String,
    /// The script payload for a script class.
    pub payload: Option<PlayerScriptPayload>,
    /// Serialized properties from `$properties`.
    pub properties: Vec<(String, Variant)>,
    /// Children.
    pub children: Vec<PlayerScriptNode>,
}

/// The default `StarterPlayerScripts` contents read from a Studio package.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlayerScriptsSource {
    root: PathBuf,
    nodes: Vec<PlayerScriptNode>,
    warnings: Vec<String>,
}

impl PlayerScriptsSource {
    /// The source root this tree was read from.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The `StarterPlayerScripts` children.
    pub fn nodes(&self) -> &[PlayerScriptNode] {
        &self.nodes
    }

    /// Non-fatal problems met while reading the package.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// Whether the loaded tree carries `name`.
    pub fn contains(&self, name: &str) -> bool {
        self.nodes.iter().any(|node| node.name == name)
    }

    /// Creates every node below `parent`.
    ///
    /// The created instances keep their names and classes, receive their
    /// `Source` and serialized properties, and are parented in source order.
    /// Returns the top-level instances in source order.
    pub fn install(
        &self,
        dom: &Dom,
        parent: &Instance,
    ) -> Result<Vec<Instance>, PlayerScriptsError> {
        install_nodes(dom, parent, &self.nodes)
    }
}

/// A failure reading or installing the default player scripts.
#[derive(Debug)]
pub enum PlayerScriptsError {
    /// A required project file is missing.
    Missing(PathBuf),
    /// A file could not be read.
    Io {
        /// The path that failed.
        path: PathBuf,
        /// The operating-system reason.
        message: String,
    },
    /// A project file is not valid JSON after comment and trailing-comma
    /// removal.
    Json {
        /// The project file.
        path: PathBuf,
        /// The parse failure.
        message: String,
    },
    /// A project path is absolute, contains `..`, or does not exist.
    Path {
        /// The project that named the path.
        project: PathBuf,
        /// The offending value.
        value: String,
    },
    /// Creating or writing an instance failed.
    Dom(DomError),
}

impl fmt::Display for PlayerScriptsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(path) => {
                write!(
                    formatter,
                    "missing player-scripts project {}",
                    path.display()
                )
            }
            Self::Io { path, message } => write!(formatter, "{}: {message}", path.display()),
            Self::Json { path, message } => {
                write!(
                    formatter,
                    "{}: invalid project JSON: {message}",
                    path.display()
                )
            }
            Self::Path { project, value } => write!(
                formatter,
                "{}: unsafe or missing project path {value:?}",
                project.display()
            ),
            Self::Dom(error) => write!(formatter, "player-scripts instance error: {error}"),
        }
    }
}

impl std::error::Error for PlayerScriptsError {}

impl From<DomError> for PlayerScriptsError {
    fn from(error: DomError) -> Self {
        Self::Dom(error)
    }
}

/// Reads the default player-script project files below `root`.
///
/// `root` is the `PlayerScripts` directory of a Studio source package. The
/// default project file is required; the loader and sounds projects are
/// optional so a partial synthetic fixture can test the module tree alone.
pub fn load(root: &Path) -> Result<PlayerScriptsSource, PlayerScriptsError> {
    let mut source = PlayerScriptsSource {
        root: root.to_path_buf(),
        ..PlayerScriptsSource::default()
    };
    let mut merged: Vec<PlayerScriptNode> = Vec::new();
    for file in [DEFAULT_PROJECT, LOADER_PROJECT, SOUNDS_PROJECT] {
        let path = root.join(file);
        if !path.is_file() {
            if file == DEFAULT_PROJECT {
                return Err(PlayerScriptsError::Missing(path));
            }
            continue;
        }
        let nodes = read_project(root, &path, &mut source.warnings)?;
        merge_nodes(&mut merged, nodes);
    }
    source.nodes = merged;
    Ok(source)
}

/// Installs one node list below `parent`.
pub fn install_nodes(
    dom: &Dom,
    parent: &Instance,
    nodes: &[PlayerScriptNode],
) -> Result<Vec<Instance>, PlayerScriptsError> {
    let mut installed = Vec::with_capacity(nodes.len());
    for node in nodes {
        installed.push(install_node(dom, parent, node)?);
    }
    Ok(installed)
}

fn install_node(
    dom: &Dom,
    parent: &Instance,
    node: &PlayerScriptNode,
) -> Result<Instance, PlayerScriptsError> {
    let instance = dom.create_for_load(&node.class)?;
    instance.set_name(&node.name)?;
    if let Some(PlayerScriptPayload::Text(text)) = &node.payload {
        instance.load_property(
            "Source",
            Variant::ProtectedString(ProtectedString(text.clone())),
        )?;
    }
    if node.class == "LocalScript" && instance.get_property("Disabled").is_none() {
        instance.load_property("Disabled", Variant::Bool(false))?;
    }
    for (name, value) in &node.properties {
        instance.load_property(name, value.clone())?;
    }
    instance.set_parent(Some(parent))?;
    for child in &node.children {
        install_node(dom, &instance, child)?;
    }
    Ok(instance)
}

fn merge_nodes(target: &mut Vec<PlayerScriptNode>, incoming: Vec<PlayerScriptNode>) {
    for node in incoming {
        if let Some(existing) = target
            .iter_mut()
            .find(|candidate| candidate.name == node.name)
        {
            merge_node(existing, node);
        } else {
            target.push(node);
        }
    }
}

fn merge_node(existing: &mut PlayerScriptNode, incoming: PlayerScriptNode) {
    if existing.payload.is_none() {
        existing.payload = incoming.payload;
    }
    if existing.class == "Folder" && incoming.class != "Folder" {
        existing.class = incoming.class;
    }
    for (name, value) in incoming.properties {
        if let Some(slot) = existing.properties.iter_mut().find(|(key, _)| *key == name) {
            slot.1 = value;
        } else {
            existing.properties.push((name, value));
        }
    }
    merge_nodes(&mut existing.children, incoming.children);
}

fn read_project(
    root: &Path,
    path: &Path,
    warnings: &mut Vec<String>,
) -> Result<Vec<PlayerScriptNode>, PlayerScriptsError> {
    let bytes = fs::read(path).map_err(|error| PlayerScriptsError::Io {
        path: path.to_path_buf(),
        message: error.to_string(),
    })?;
    let text = String::from_utf8_lossy(&bytes);
    let cleaned = strip_jsonc(&text);
    let value: serde_json::Value =
        serde_json::from_str(&cleaned).map_err(|error| PlayerScriptsError::Json {
            path: path.to_path_buf(),
            message: error.to_string(),
        })?;
    let tree = value
        .get("instanceHierarchy")
        .and_then(|hierarchy| hierarchy.get("tree"))
        .ok_or_else(|| PlayerScriptsError::Json {
            path: path.to_path_buf(),
            message: "no instanceHierarchy.tree".to_owned(),
        })?;
    let starter_scripts = tree
        .get("StarterPlayer")
        .and_then(|starter| starter.get("StarterPlayerScripts"))
        .or_else(|| tree.get("StarterPlayerScripts"));
    let Some(starter_scripts) = starter_scripts else {
        return Ok(Vec::new());
    };
    let mut nodes = Vec::new();
    read_children(root, path, starter_scripts, &mut nodes, warnings)?;
    Ok(nodes)
}

fn read_children(
    root: &Path,
    project: &Path,
    object: &serde_json::Value,
    nodes: &mut Vec<PlayerScriptNode>,
    warnings: &mut Vec<String>,
) -> Result<(), PlayerScriptsError> {
    let Some(map) = object.as_object() else {
        return Ok(());
    };
    for (name, value) in map {
        if name.starts_with('$') {
            continue;
        }
        let Some(child) = read_node(root, project, name, value, warnings)? else {
            continue;
        };
        nodes.push(child);
    }
    Ok(())
}

fn read_node(
    root: &Path,
    project: &Path,
    name: &str,
    value: &serde_json::Value,
    warnings: &mut Vec<String>,
) -> Result<Option<PlayerScriptNode>, PlayerScriptsError> {
    let Some(map) = value.as_object() else {
        warnings.push(format!(
            "{}: {name} is not an instance mapping; skipped",
            project.display()
        ));
        return Ok(None);
    };
    let explicit_class = map
        .get("$className")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let mut payload = None;
    let mut inferred_children = Vec::new();
    let mut path_resolved = true;
    if let Some(path_value) = map.get("$path") {
        path_resolved = read_path(
            root,
            project,
            name,
            path_value,
            &mut payload,
            &mut inferred_children,
            warnings,
        )?;
    }
    if !path_resolved && payload.is_none() && inferred_children.is_empty() {
        // A project entry pointing outside the source package has no
        // instances to create.
        return Ok(None);
    }
    let class = explicit_class.unwrap_or_else(|| {
        if payload.is_some() {
            "ModuleScript".to_owned()
        } else {
            "Folder".to_owned()
        }
    });
    let mut children = inferred_children;
    if map.contains_key("$properties") {
        let properties = read_properties(project, name, map.get("$properties"), warnings);
        let mut node = PlayerScriptNode {
            name: name.to_owned(),
            class,
            payload,
            properties,
            children: Vec::new(),
        };
        read_children(root, project, value, &mut node.children, warnings)?;
        merge_nodes(&mut children, node.children);
        node.children = children;
        return Ok(Some(node));
    }
    let mut node = PlayerScriptNode {
        name: name.to_owned(),
        class,
        payload,
        properties: Vec::new(),
        children: Vec::new(),
    };
    read_children(root, project, value, &mut node.children, warnings)?;
    merge_nodes(&mut children, node.children);
    node.children = children;
    Ok(Some(node))
}

fn read_properties(
    project: &Path,
    name: &str,
    value: Option<&serde_json::Value>,
    warnings: &mut Vec<String>,
) -> Vec<(String, Variant)> {
    let Some(map) = value.and_then(serde_json::Value::as_object) else {
        return Vec::new();
    };
    let mut properties = Vec::with_capacity(map.len());
    for (key, value) in map {
        let variant = match value {
            serde_json::Value::Bool(value) => Some(Variant::Bool(*value)),
            serde_json::Value::String(value) => Some(Variant::String(value.clone())),
            serde_json::Value::Number(value) => value.as_f64().map(Variant::Float64),
            _ => None,
        };
        match variant {
            Some(variant) => properties.push((key.clone(), variant)),
            None => warnings.push(format!(
                "{}: {name}.{key} uses an unsupported property value; skipped",
                project.display()
            )),
        }
    }
    properties
}

#[allow(clippy::too_many_arguments)]
fn read_path(
    root: &Path,
    project: &Path,
    name: &str,
    value: &serde_json::Value,
    payload: &mut Option<PlayerScriptPayload>,
    children: &mut Vec<PlayerScriptNode>,
    warnings: &mut Vec<String>,
) -> Result<bool, PlayerScriptsError> {
    let mut resolved_any = false;
    match value {
        serde_json::Value::String(path) => {
            let resolved = resolve(root, project, path)?;
            if resolved.is_dir() {
                resolved_any = true;
                children.extend(read_directory(&resolved)?);
                if let Some(init) = directory_init(&resolved) {
                    *payload = Some(PlayerScriptPayload::Text(read_text(&init)?));
                }
            } else if resolved.is_file() {
                resolved_any = true;
                *payload = Some(PlayerScriptPayload::Text(read_text(&resolved)?));
            } else {
                warnings.push(format!(
                    "{}: {name} path {path:?} does not exist; skipped",
                    project.display()
                ));
            }
        }
        serde_json::Value::Array(parts) => {
            for part in parts {
                let Some(path) = part.as_str() else {
                    warnings.push(format!(
                        "{}: {name} has a non-string $path entry; skipped",
                        project.display()
                    ));
                    continue;
                };
                let resolved = resolve(root, project, path)?;
                if resolved.is_dir() {
                    resolved_any = true;
                    children.extend(read_directory(&resolved)?);
                } else if resolved.is_file() {
                    resolved_any = true;
                    *payload = Some(PlayerScriptPayload::Text(read_text(&resolved)?));
                } else {
                    warnings.push(format!(
                        "{}: {name} path {path:?} does not exist; skipped",
                        project.display()
                    ));
                }
            }
        }
        _ => warnings.push(format!(
            "{}: {name} has an unsupported $path; skipped",
            project.display()
        )),
    }
    Ok(resolved_any)
}

fn resolve(root: &Path, project: &Path, value: &str) -> Result<PathBuf, PlayerScriptsError> {
    let normalised = value.replace('\\', "/");
    let path = Path::new(&normalised);
    if path.is_absolute()
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_) | Component::CurDir))
    {
        return Err(PlayerScriptsError::Path {
            project: project.to_path_buf(),
            value: value.to_owned(),
        });
    }
    Ok(root.join(path))
}

fn read_text(path: &Path) -> Result<String, PlayerScriptsError> {
    let bytes = fs::read(path).map_err(|error| PlayerScriptsError::Io {
        path: path.to_path_buf(),
        message: error.to_string(),
    })?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn directory_init(directory: &Path) -> Option<PathBuf> {
    for file in ["init.lua", "init.luau"] {
        let path = directory.join(file);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

fn read_directory(directory: &Path) -> Result<Vec<PlayerScriptNode>, PlayerScriptsError> {
    let entries = fs::read_dir(directory).map_err(|error| PlayerScriptsError::Io {
        path: directory.to_path_buf(),
        message: error.to_string(),
    })?;
    let mut nodes = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| PlayerScriptsError::Io {
            path: directory.to_path_buf(),
            message: error.to_string(),
        })?;
        let path = entry.path();
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            let children = read_directory(&path)?;
            let payload = match directory_init(&path) {
                Some(init) => Some(PlayerScriptPayload::Text(read_text(&init)?)),
                None => None,
            };
            nodes.push(PlayerScriptNode {
                name: file_name,
                class: if payload.is_some() {
                    "ModuleScript".to_owned()
                } else {
                    "Folder".to_owned()
                },
                payload,
                properties: Vec::new(),
                children,
            });
            continue;
        }
        let Some((name, class)) = script_file(&file_name) else {
            continue;
        };
        if name == "init" {
            continue;
        }
        let payload = PlayerScriptPayload::Text(read_text(&path)?);
        nodes.push(PlayerScriptNode {
            name,
            class: class.to_owned(),
            payload: Some(payload),
            properties: Vec::new(),
            children: Vec::new(),
        });
    }
    nodes.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(nodes)
}

fn script_file(file_name: &str) -> Option<(String, &'static str)> {
    let stem = file_name
        .strip_suffix(".lua")
        .or_else(|| file_name.strip_suffix(".luau"))?;
    if let Some(stem) = stem.strip_suffix(".client") {
        return Some((stem.to_owned(), "LocalScript"));
    }
    if let Some(stem) = stem.strip_suffix(".server") {
        return Some((stem.to_owned(), "Script"));
    }
    Some((stem.to_owned(), "ModuleScript"))
}

/// Removes `//` and `/* */` comments and trailing commas outside strings.
///
/// The project files are JSON with comments; this keeps the parser dependency
/// small and avoids accepting arbitrary JSON5.
pub fn strip_jsonc(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    let mut in_string = false;
    let mut escaped = false;
    while index < bytes.len() {
        let byte = bytes[index];
        if in_string {
            out.push(byte);
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            index += 1;
            continue;
        }
        if byte == b'"' {
            in_string = true;
            out.push(byte);
            index += 1;
            continue;
        }
        if byte == b'/' && bytes.get(index + 1) == Some(&b'/') {
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
            continue;
        }
        if byte == b'/' && bytes.get(index + 1) == Some(&b'*') {
            index += 2;
            while index + 1 < bytes.len() && !(bytes[index] == b'*' && bytes[index + 1] == b'/') {
                index += 1;
            }
            index = (index + 2).min(bytes.len());
            continue;
        }
        out.push(byte);
        index += 1;
    }
    // Drop a comma whose next non-whitespace byte closes an object or array.
    let mut cleaned = Vec::with_capacity(out.len());
    let mut index = 0;
    while index < out.len() {
        let byte = out[index];
        if byte == b',' {
            let mut lookahead = index + 1;
            while lookahead < out.len() && out[lookahead].is_ascii_whitespace() {
                lookahead += 1;
            }
            if matches!(out.get(lookahead), Some(b'}' | b']')) {
                index += 1;
                continue;
            }
        }
        cleaned.push(byte);
        index += 1;
    }
    String::from_utf8_lossy(&cleaned).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_comments_and_trailing_commas() {
        let text = r#"{
            // comment
            "a": "http://example.com//x", /* block */
            "b": [1, 2,],
        }"#;
        let cleaned = strip_jsonc(text);
        let value: serde_json::Value = serde_json::from_str(&cleaned).expect("valid JSON");
        assert_eq!(value["a"], "http://example.com//x");
        assert_eq!(value["b"][1], 2);
    }

    #[test]
    fn script_file_selects_the_instance_class() {
        assert_eq!(
            script_file("Keyboard.lua"),
            Some(("Keyboard".to_owned(), "ModuleScript"))
        );
        assert_eq!(
            script_file("PlayerScriptsLoader.lua"),
            Some(("PlayerScriptsLoader".to_owned(), "ModuleScript"))
        );
        assert_eq!(
            script_file("Loader.client.lua"),
            Some(("Loader".to_owned(), "LocalScript"))
        );
    }
}
