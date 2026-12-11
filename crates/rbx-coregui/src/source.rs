//! Loading Roblox's Studio source packages into the DataModel.
//!
//! The Studio source package is a plain directory tree, not a model:
//! `CoreScripts/` holds the starters, the core module library, the server
//! modules and the `RobloxGui.Modules` tree; `LuaPackages/Packages/` holds the
//! rotriever package links and their `_Index` implementations;
//! `PlayerScripts/` holds the default player scripts. The official patch packs
//! the same modules into instances. This module reconstructs the instance
//! tree from the directory form:
//!
//! - a directory becomes a `Folder`, unless it has an `init.lua` (or a sibling
//!   `Name.lua`/`Name.luau.bc`), in which case it becomes a `ModuleScript` and
//!   keeps the other files as children;
//! - `*.lua` becomes a `ModuleScript` holding source text;
//! - `*.luau.bc` becomes a `ModuleScript` holding a precompiled chunk;
//! - `_Index/<package>/<link>.lua` stays a link module, and `(<pkg>)/init.lua`
//!   folds into the package's own module exactly as in the other trees.
//!
//! No Roblox bytes are embedded here; the caller supplies the extracted
//! directory that lives in the git-ignored cache.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use rbx_clientpack::{Entry, InstanceClass, Source as PackSource};
use rbx_script::{CoreScriptSource, ScriptContext};

/// A source module's payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModuleSource {
    /// Luau source text.
    Text(String),
    /// A precompiled Luau chunk (the Studio packages carry these for
    /// `CorePackages/Workspace`).
    Bytecode(Vec<u8>),
}

impl ModuleSource {
    fn text(&self) -> String {
        match self {
            Self::Text(text) => text.clone(),
            Self::Bytecode(_) => String::new(),
        }
    }
}

/// One node of the reconstructed tree.
#[derive(Debug, Clone)]
pub struct SourceNode {
    /// Instance name.
    pub name: String,
    /// Module payload when this node is a `ModuleScript`; `None` makes it a
    /// `Folder`.
    pub source: Option<ModuleSource>,
    /// Children, sorted by name.
    pub children: Vec<SourceNode>,
}

/// One resolved source tree.
#[derive(Debug, Clone, Default)]
pub struct RobloxSource {
    root: PathBuf,
    /// `RobloxGui` children, normally a single `Modules` node.
    gui: Vec<SourceNode>,
    /// `CorePackages` children: `Packages`, `Workspace`, ...
    packages: Vec<SourceNode>,
    /// The engine-held core-script registry, keyed by patch-relative name.
    registry: BTreeMap<String, CoreScriptSource>,
    /// The player-script template, loaded for later use.
    player_scripts: Vec<SourceNode>,
}

impl RobloxSource {
    /// The source root this tree was loaded from.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The number of registered core scripts.
    pub fn registry_len(&self) -> usize {
        self.registry.len()
    }

    /// The `RobloxGui` children.
    pub fn gui(&self) -> &[SourceNode] {
        &self.gui
    }

    /// The `CorePackages` children.
    pub fn packages(&self) -> &[SourceNode] {
        &self.packages
    }

    /// The player-script template.
    pub fn player_scripts(&self) -> &[SourceNode] {
        &self.player_scripts
    }

    /// Whether a starter with `name` exists in the registry.
    pub fn has_starter(&self, name: &str) -> bool {
        self.registry.contains_key(name)
    }
}

/// A failure to read a Studio source package.
#[derive(Debug)]
pub enum SourceError {
    /// The root or a required subtree is missing.
    Missing(PathBuf),
    /// A directory could not be read.
    Io {
        /// The path that failed.
        path: PathBuf,
        /// The underlying error.
        message: String,
    },
    /// The tree has no `StarterScript`.
    NoStarter,
}

impl fmt::Display for SourceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(path) => write!(formatter, "missing source path {}", path.display()),
            Self::Io { path, message } => write!(formatter, "{}: {message}", path.display()),
            Self::NoStarter => formatter.write_str("the source tree has no StarterScript"),
        }
    }
}

impl std::error::Error for SourceError {}

/// Loads the source tree rooted at `root`.
pub fn load(root: &Path) -> Result<RobloxSource, SourceError> {
    let core = root.join("CoreScripts");
    if !core.is_dir() {
        return Err(SourceError::Missing(core));
    }
    let core_tree = read_tree(&core, "")?;

    let mut registry = BTreeMap::new();
    let mut gui = Vec::new();
    for node in core_tree {
        match node.name.as_str() {
            "Modules" => gui = vec![node],
            "CoreScripts" => {
                for child in &node.children {
                    collect_registry(child, "CoreScripts", &mut registry);
                }
            }
            "ServerCoreScripts" => {
                for child in &node.children {
                    collect_registry(child, "ServerCoreScripts", &mut registry);
                }
            }
            _ => collect_registry(&node, "", &mut registry),
        }
    }
    if !registry.contains_key("StarterScript") {
        return Err(SourceError::NoStarter);
    }
    // The compiled RobloxGui tree fills files the Studio source package omits
    // (notably the `jest.config` children the test-aware modules index).
    let extra_gui = root.join("CoreGui").join("RobloxGui");
    if extra_gui.is_dir() {
        let mut map: BTreeMap<String, SourceNode> = read_tree(&extra_gui, "")?
            .into_iter()
            .map(|node| (node.name.clone(), node))
            .collect();
        for node in gui.drain(..) {
            merge_node(&mut map, node);
        }
        gui = map.into_values().collect();
    }

    let mut packages = Vec::new();
    let lua_packages = root.join("LuaPackages").join("Packages");
    if lua_packages.is_dir() {
        packages.push(SourceNode {
            name: "Packages".to_owned(),
            source: None,
            children: read_tree(&lua_packages, "")?,
        });
    }
    let core_packages = root.join("CorePackages");
    if core_packages.is_dir() {
        let mut map: BTreeMap<String, SourceNode> = packages
            .drain(..)
            .map(|node| (node.name.clone(), node))
            .collect();
        for node in read_tree(&core_packages, "")? {
            merge_node(&mut map, node);
        }
        packages = map.into_values().collect();
    }

    let player_root = root.join("PlayerScripts");
    let player_scripts = if player_root.is_dir() {
        read_tree(&player_root, "")?
    } else {
        Vec::new()
    };

    // The Studio package omits the player's `Workspace/Packages` universe and
    // some `RobloxGui` modules. The compiled InExperience patch in the same
    // version cache fills them in; the Studio source keeps precedence, so a
    // module with both forms stays debuggable.
    if std::env::var_os("RUSTBLOX_COMPILED_SUPPLEMENT").is_some()
        && let Some(compiled) = load_compiled(root)
    {
        let mut gui_map: BTreeMap<String, SourceNode> = gui
            .drain(..)
            .map(|node| (node.name.clone(), node))
            .collect();
        for node in compiled.gui {
            merge_node(&mut gui_map, node);
        }
        gui = gui_map.into_values().collect();
        let mut package_map: BTreeMap<String, SourceNode> = packages
            .drain(..)
            .map(|node| (node.name.clone(), node))
            .collect();
        for node in compiled.packages {
            merge_node(&mut package_map, node);
        }
        packages = package_map.into_values().collect();
        for (path, source) in compiled.registry {
            registry.entry(path).or_insert(source);
        }
    }

    Ok(RobloxSource {
        root: root.to_path_buf(),
        gui,
        packages,
        registry,
        player_scripts,
    })
}

/// The compiled supplements one cache version can provide.
struct CompiledTrees {
    gui: Vec<SourceNode>,
    packages: Vec<SourceNode>,
    registry: BTreeMap<String, CoreScriptSource>,
}

/// A tree node being assembled from instance paths.
#[derive(Default)]
struct TreeBuilder {
    source: Option<ModuleSource>,
    children: BTreeMap<String, TreeBuilder>,
}

impl TreeBuilder {
    fn insert(&mut self, components: &[&str], source: Option<ModuleSource>) {
        let Some((head, rest)) = components.split_first() else {
            if source.is_some() {
                self.source = source;
            }
            return;
        };
        let child = self.children.entry((*head).to_owned()).or_default();
        if rest.is_empty() {
            if source.is_some() {
                child.source = source;
            }
        } else {
            child.insert(rest, source);
        }
    }

    fn into_nodes(self) -> Vec<SourceNode> {
        self.children
            .into_iter()
            .map(|(name, builder)| {
                let TreeBuilder { source, children } = builder;
                SourceNode {
                    name,
                    source,
                    children: TreeBuilder {
                        source: None,
                        children,
                    }
                    .into_nodes(),
                }
            })
            .collect()
    }
}

/// Reads the compiled InExperience patch from the version cache.
///
/// The model lives in `dl/extracontent-models.zip` in the pinned cache, or in
/// an unpacked `ExtraContent/models` directory. A missing patch is normal for
/// a source-only checkout.
fn load_compiled(root: &Path) -> Option<CompiledTrees> {
    let entries = compiled_entries(root)?;
    let mut gui = TreeBuilder::default();
    let mut packages = TreeBuilder::default();
    let mut registry = BTreeMap::new();
    for entry in entries {
        let path = entry.path.replace('\\', "/");
        if let Some(rest) = path.strip_prefix("CoreGui/RobloxGui/") {
            if !rest.is_empty() {
                gui.insert(&rest.split('/').collect::<Vec<_>>(), entry_module(&entry));
            }
        } else if let Some(rest) = path.strip_prefix("CorePackages/") {
            if !rest.is_empty() {
                packages.insert(&rest.split('/').collect::<Vec<_>>(), entry_module(&entry));
            }
        } else if let Some(rest) = path.strip_prefix("CoreScripts/")
            && matches!(
                entry.class,
                InstanceClass::ModuleScript | InstanceClass::LocalScript | InstanceClass::Script
            )
            && let Some(source) = entry_module(&entry)
        {
            let source = match source {
                ModuleSource::Text(text) => CoreScriptSource::text(text),
                ModuleSource::Bytecode(bytes) => CoreScriptSource::bytecode(bytes),
            };
            registry.insert(rest.to_owned(), source);
        }
    }
    Some(CompiledTrees {
        gui: gui.into_nodes(),
        packages: packages.into_nodes(),
        registry,
    })
}

/// Reads the compiled pack entries from the version cache.
fn compiled_entries(root: &Path) -> Option<Vec<Entry>> {
    let version = root.parent()?;
    for directory in [
        version.join("ExtraContent").join("models"),
        version.join("content").join("models"),
    ] {
        let path = directory.join("InExperience.rbxm");
        if path.is_file() {
            let bytes = fs::read(&path).ok()?;
            return rbx_clientpack::pack_from_model(&bytes, "InExperience")
                .ok()
                .map(|pack| pack.entries);
        }
    }
    let zip = version.join("dl").join("extracontent-models.zip");
    let bytes = fs::read(zip).ok()?;
    let archive = rbx_clientpack::ZipArchive::parse(&bytes).ok()?;
    let entry = archive.entries().iter().find(|entry| {
        entry
            .name()
            .replace('\\', "/")
            .ends_with("InExperience.rbxm")
    })?;
    let data = archive.read(entry).ok()?;
    rbx_clientpack::pack_from_model(&data, "InExperience")
        .ok()
        .map(|pack| pack.entries)
}

/// Converts one compiled source into a loadable module payload.
fn entry_module(entry: &Entry) -> Option<ModuleSource> {
    match &entry.source {
        Some(PackSource::Text(text)) => Some(ModuleSource::Text(text.clone())),
        Some(PackSource::Bytecode(bytecode)) => rbx_bytecode::v14::translate(&bytecode.payload)
            .ok()
            .map(ModuleSource::Bytecode),
        None => None,
    }
}

/// Merges a registry subtree into the path map.
fn collect_registry(
    node: &SourceNode,
    prefix: &str,
    registry: &mut BTreeMap<String, CoreScriptSource>,
) {
    let path = if prefix.is_empty() {
        node.name.clone()
    } else {
        format!("{prefix}/{}", node.name)
    };
    if let Some(source) = &node.source {
        registry.insert(
            path.clone(),
            match source {
                ModuleSource::Text(text) => CoreScriptSource::text(text.clone()),
                ModuleSource::Bytecode(bytes) => CoreScriptSource::bytecode(bytes.clone()),
            },
        );
    }
    for child in &node.children {
        collect_registry(child, &path, registry);
    }
}

/// Reads one directory into nodes.
fn read_tree(directory: &Path, _name: &str) -> Result<Vec<SourceNode>, SourceError> {
    let mut nodes: BTreeMap<String, SourceNode> = BTreeMap::new();
    let entries = fs::read_dir(directory).map_err(|error| SourceError::Io {
        path: directory.to_path_buf(),
        message: error.to_string(),
    })?;
    let mut dirs = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| SourceError::Io {
            path: directory.to_path_buf(),
            message: error.to_string(),
        })?;
        let path = entry.path();
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            dirs.push((file_name, path));
            continue;
        }
        let Some(kind) = module_extension(&file_name) else {
            continue;
        };
        let stem = module_stem(&file_name, kind);
        if stem == "init" {
            continue;
        }
        let source = read_source(&path, kind)?;
        let name = stem;
        merge_node(
            &mut nodes,
            SourceNode {
                name,
                source: Some(source),
                children: Vec::new(),
            },
        );
    }
    for (name, path) in dirs {
        let mut children = read_tree(&path, &name)?;
        let init = init_source(&path)?;
        let mut node = SourceNode {
            name,
            source: init,
            children: Vec::new(),
        };
        node.children.append(&mut children);
        merge_node(&mut nodes, node);
    }
    nodes.into_values().map(normalise_node).collect()
}

/// Reads the `init` file of a directory, if any.
fn init_source(directory: &Path) -> Result<Option<ModuleSource>, SourceError> {
    for (file, kind) in [
        ("init.lua", "lua"),
        ("init.luau", "lua"),
        ("init.luau.bc", "bc"),
        ("init.bc", "bc"),
    ] {
        let path = directory.join(file);
        if path.is_file() {
            return Ok(Some(read_source(&path, kind)?));
        }
    }
    Ok(None)
}

/// Recursively sorts children and folds a self-named `init` child into the
/// parent module when one was read as a folder.
fn normalise_node(mut node: SourceNode) -> Result<SourceNode, SourceError> {
    node.children = node
        .children
        .into_iter()
        .map(normalise_node)
        .collect::<Result<Vec<_>, _>>()?;
    node.children
        .sort_by(|left, right| left.name.cmp(&right.name));
    Ok(node)
}

/// Merges two nodes with the same name. A module payload wins; children are
/// concatenated so `Foo.lua` plus `Foo/bar.lua` become one module with a
/// child, which is the shape the official pack uses for link modules.
fn merge_node(nodes: &mut BTreeMap<String, SourceNode>, node: SourceNode) {
    match nodes.get_mut(&node.name) {
        Some(existing) => {
            if existing.source.is_none() {
                existing.source = node.source;
            }
            let mut map: BTreeMap<String, SourceNode> = existing
                .children
                .drain(..)
                .map(|child| (child.name.clone(), child))
                .collect();
            for child in node.children {
                merge_node(&mut map, child);
            }
            existing.children = map.into_values().collect();
        }
        None => {
            nodes.insert(node.name.clone(), node);
        }
    }
}

fn module_extension(file_name: &str) -> Option<&'static str> {
    if file_name.ends_with(".luau.bc")
        || file_name.ends_with(".lua.bc")
        || file_name.ends_with(".bc")
    {
        Some("bc")
    } else if file_name.ends_with(".lua") || file_name.ends_with(".luau") {
        Some("lua")
    } else {
        None
    }
}

fn module_stem(file_name: &str, kind: &str) -> String {
    let suffix = if kind == "bc" {
        if file_name.ends_with(".luau.bc") {
            ".luau.bc"
        } else if file_name.ends_with(".lua.bc") {
            ".lua.bc"
        } else {
            ".bc"
        }
    } else if file_name.ends_with(".luau") {
        ".luau"
    } else {
        ".lua"
    };
    file_name
        .strip_suffix(suffix)
        .unwrap_or(file_name)
        .to_owned()
}

fn read_source(path: &Path, kind: &str) -> Result<ModuleSource, SourceError> {
    if kind == "bc" {
        fs::read(path)
            .map(ModuleSource::Bytecode)
            .map_err(|error| SourceError::Io {
                path: path.to_path_buf(),
                message: error.to_string(),
            })
    } else {
        fs::read_to_string(path)
            .map(ModuleSource::Text)
            .map_err(|error| SourceError::Io {
                path: path.to_path_buf(),
                message: error.to_string(),
            })
    }
}

/// Creates the GUI and package instances from `source` and returns the
/// registry plus the starters to queue.
pub(crate) fn install_tree(
    context: &mut ScriptContext,
    source: &RobloxSource,
    core_root: &rbx_dom::Instance,
    roblox_gui: &rbx_dom::Instance,
    core_packages: &rbx_dom::Instance,
) -> Result<Vec<rbx_dom::Instance>, crate::CoreGuiError> {
    let dom = context.dom();
    for node in &source.gui {
        create_node(context, &dom, roblox_gui, node)?;
    }
    for node in &source.packages {
        create_node(context, &dom, core_packages, node)?;
    }
    ensure_locales(&dom, roblox_gui)?;
    context.set_core_script_registry(source.registry.clone());

    let mut starters = Vec::new();
    if let Some(source) = source.registry.get("StarterScript") {
        let script = dom.new_instance_with_parent("ModuleScript", Some(core_root))?;
        script.set_name("StarterScript")?;
        script.load_property(
            "Source",
            rbx_variant::Variant::ProtectedString(rbx_variant::ProtectedString(match source {
                CoreScriptSource::Text(text) => text.clone(),
                CoreScriptSource::Bytecode(_) => String::new(),
            })),
        )?;
        script.load_property("Archivable", rbx_variant::Variant::Bool(false))?;
        if let CoreScriptSource::Bytecode(bytes) = source {
            context.set_module_bytecode(&script, bytes.clone());
        }
        context.queue_core_script_start(&script);
        starters.push(script);
    }
    Ok(starters)
}

/// Creates the `Modules/Common/Locales` tables the in-experience localization
/// library expects. The source package ships the code but not the generated
/// translation tables; an empty English table keeps key lookup working and
/// leaves the real translations to the translations package.
fn ensure_locales(
    dom: &rbx_dom::Dom,
    roblox_gui: &rbx_dom::Instance,
) -> Result<(), crate::CoreGuiError> {
    let Some(modules) = roblox_gui.find_first_child("Modules", false) else {
        return Ok(());
    };
    let Some(common) = modules.find_first_child("Common", false) else {
        return Ok(());
    };
    if common.find_first_child("Locales", false).is_some() {
        return Ok(());
    }
    let locales = dom.new_instance_with_parent("Folder", Some(&common))?;
    locales.set_name("Locales")?;
    locales.load_property("Archivable", rbx_variant::Variant::Bool(false))?;
    let english = dom.new_instance_with_parent("ModuleScript", Some(&locales))?;
    english.set_name("en-us")?;
    english.load_property(
        "Source",
        rbx_variant::Variant::ProtectedString(rbx_variant::ProtectedString("return {}".to_owned())),
    )?;
    english.load_property("Archivable", rbx_variant::Variant::Bool(false))?;
    Ok(())
}

fn create_node(
    context: &mut ScriptContext,
    dom: &rbx_dom::Dom,
    parent: &rbx_dom::Instance,
    node: &SourceNode,
) -> Result<rbx_dom::Instance, crate::CoreGuiError> {
    let class = if node.source.is_some() {
        "ModuleScript"
    } else {
        "Folder"
    };
    let instance = dom.new_instance_with_parent(class, Some(parent))?;
    instance.set_name(&node.name)?;
    if std::env::var_os("RUSTBLOX_DEBUG_SOURCE").is_some() && node.name.contains("jest") {
        eprintln!(
            "[source] {} class={class} parent={}",
            node.name,
            parent.get_full_name()
        );
    }
    instance.load_property("Archivable", rbx_variant::Variant::Bool(false))?;
    if let Some(source) = &node.source {
        instance.load_property(
            "Source",
            rbx_variant::Variant::ProtectedString(rbx_variant::ProtectedString(source.text())),
        )?;
        if let ModuleSource::Bytecode(bytes) = source {
            context.set_module_bytecode(&instance, bytes.clone());
        }
    }
    for child in &node.children {
        create_node(context, dom, &instance, child)?;
    }
    Ok(instance)
}
