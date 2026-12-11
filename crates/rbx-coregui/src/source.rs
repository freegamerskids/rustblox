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

use crate::CoreScriptOrigin;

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
    /// Modules translated from the compiled patch, and modules that failed
    /// translation or verification and were therefore not installed.
    warnings: Vec<String>,
    /// How many modules the compiled patch supplied.
    compiled_modules: usize,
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

    /// Warnings accumulated while loading, including every compiled module
    /// whose bytecode was rejected.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// How many modules the compiled `InExperience` patch supplied.
    pub fn compiled_modules(&self) -> usize {
        self.compiled_modules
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
    /// The compiled patch was required but the version cache has no
    /// `InExperience.rbxm`.
    MissingCompiled(PathBuf),
    /// The compiled patch exists but could not be read or parsed.
    Compiled(String),
}

impl fmt::Display for SourceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(path) => write!(formatter, "missing source path {}", path.display()),
            Self::Io { path, message } => write!(formatter, "{}: {message}", path.display()),
            Self::NoStarter => formatter.write_str("the source tree has no StarterScript"),
            Self::MissingCompiled(root) => write!(
                formatter,
                "the compiled InExperience patch is required but missing under {}",
                root.display()
            ),
            Self::Compiled(message) => write!(formatter, "compiled InExperience patch: {message}"),
        }
    }
}

impl std::error::Error for SourceError {}

/// Loads the source tree rooted at `root`.
///
/// `origin` chooses what supplies the `CoreGui` and `CorePackages` modules the
/// Studio package does not carry: the player's compiled `InExperience` patch,
/// the pre-extracted supplements under `root`, or, with
/// [`CoreScriptOrigin::Auto`], the patch when the version cache has it.
/// Precedence is Studio source text, then the compiled patch, then the
/// pre-extracted supplements. A compiled module whose bytecode cannot be
/// translated or verified is reported in [`RobloxSource::warnings`] and is
/// never installed.
pub fn load(root: &Path, origin: CoreScriptOrigin) -> Result<RobloxSource, SourceError> {
    load_with_cache(root, origin, None)
}

/// Loads the source tree and caches translated compiled modules under
/// `bytecode_cache`.
///
/// The cache is keyed by module path, source hash and translator version; see
/// [`rbx_bytecode::TranslationCache`]. `None` translates every compiled
/// module, as [`load`] does.
pub fn load_with_cache(
    root: &Path,
    origin: CoreScriptOrigin,
    bytecode_cache: Option<&Path>,
) -> Result<RobloxSource, SourceError> {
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

    let mut packages = Vec::new();
    let lua_packages = root.join("LuaPackages").join("Packages");
    if lua_packages.is_dir() {
        packages.push(SourceNode {
            name: "Packages".to_owned(),
            source: None,
            children: read_tree(&lua_packages, "")?,
        });
    }

    let player_root = root.join("PlayerScripts");
    let player_scripts = if player_root.is_dir() {
        read_tree(&player_root, "")?
    } else {
        Vec::new()
    };

    // Pre-extracted supplements: the cache producer's earlier translation of
    // the same patch. They are the fallback when no compiled patch is present.
    let extra_gui = {
        let directory = root.join("CoreGui").join("RobloxGui");
        if directory.is_dir() {
            read_tree(&directory, "")?
        } else {
            Vec::new()
        }
    };
    let extra_packages = {
        let directory = root.join("CorePackages");
        if directory.is_dir() {
            read_tree(&directory, "")?
        } else {
            Vec::new()
        }
    };

    let mut warnings = Vec::new();
    let compiled = match origin {
        CoreScriptOrigin::Studio => None,
        CoreScriptOrigin::Compiled => load_compiled(root, bytecode_cache)?,
        CoreScriptOrigin::Auto => load_compiled(root, bytecode_cache).unwrap_or_else(|error| {
            // A cache with an unreadable patch falls back to the supplements
            // rather than failing the boot; the failure is still reported.
            warnings.push(error.to_string());
            None
        }),
    };
    if matches!(origin, CoreScriptOrigin::Compiled) && compiled.is_none() {
        return Err(SourceError::MissingCompiled(root.to_path_buf()));
    }
    let mut compiled_modules = 0;
    let (compiled_gui, compiled_packages) = if let Some(compiled) = compiled {
        warnings.extend(compiled.warnings);
        compiled_modules = compiled.modules;
        for (path, source) in compiled.registry {
            registry.entry(path).or_insert(source);
        }
        (compiled.gui, compiled.packages)
    } else {
        (Vec::new(), Vec::new())
    };

    // The Studio package's `CoreScripts/Modules/Common/Locales/en-us.lua` is
    // the engine's core translation table, not the generated in-experience UI
    // table: it has a key-for-key fallback and omits hundreds of keys the UI
    // uses. The compiled patch (or the pre-extracted supplement) carries the
    // generated per-locale tables, so those replace the Studio one.
    let generated_locales = locale_tree(&compiled_gui).or_else(|| locale_tree(&extra_gui));
    let mut gui = merge_trees(gui, compiled_gui, extra_gui);
    if let Some(locales) = generated_locales {
        replace_locales(&mut gui, locales);
    }

    Ok(RobloxSource {
        root: root.to_path_buf(),
        gui,
        packages: merge_trees(packages, compiled_packages, extra_packages),
        registry,
        player_scripts,
        warnings,
        compiled_modules,
    })
}

/// Finds the `Modules/Common/Locales` node of a `RobloxGui` tree.
fn locale_tree(nodes: &[SourceNode]) -> Option<SourceNode> {
    let modules = nodes.iter().find(|node| node.name == "Modules")?;
    let common = modules.children.iter().find(|node| node.name == "Common")?;
    common
        .children
        .iter()
        .find(|node| node.name == "Locales")
        .cloned()
}

/// Replaces the `Modules/Common/Locales` node with `locales`, when the tree
/// has one. The tree is the `RobloxGui` child list.
fn replace_locales(nodes: &mut [SourceNode], locales: SourceNode) -> bool {
    let Some(modules) = nodes.iter_mut().find(|node| node.name == "Modules") else {
        return false;
    };
    let Some(common) = modules
        .children
        .iter_mut()
        .find(|node| node.name == "Common")
    else {
        return false;
    };
    match common
        .children
        .iter_mut()
        .find(|node| node.name == "Locales")
    {
        Some(existing) => *existing = locales,
        None => common.children.push(locales),
    }
    true
}

/// Merges trees in descending precedence: the first list wins.
fn merge_trees(
    highest: Vec<SourceNode>,
    middle: Vec<SourceNode>,
    lowest: Vec<SourceNode>,
) -> Vec<SourceNode> {
    let mut map: BTreeMap<String, SourceNode> = BTreeMap::new();
    for node in highest {
        merge_node(&mut map, node);
    }
    for node in middle {
        merge_node(&mut map, node);
    }
    for node in lowest {
        merge_node(&mut map, node);
    }
    map.into_values().collect()
}

/// The compiled modules one cache version can provide.
struct CompiledTrees {
    gui: Vec<SourceNode>,
    packages: Vec<SourceNode>,
    registry: BTreeMap<String, CoreScriptSource>,
    /// Modules that failed translation or verification.
    warnings: Vec<String>,
    /// Modules the patch supplied.
    modules: usize,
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
fn load_compiled(
    root: &Path,
    bytecode_cache: Option<&Path>,
) -> Result<Option<CompiledTrees>, SourceError> {
    let Some(entries) = compiled_entries(root)? else {
        return Ok(None);
    };
    let mut cache = bytecode_cache.map(rbx_bytecode::TranslationCache::open);
    let mut gui = TreeBuilder::default();
    let mut packages = TreeBuilder::default();
    let mut registry = BTreeMap::new();
    let mut warnings = Vec::new();
    let mut modules = 0usize;
    for entry in entries {
        let path = entry.path.replace('\\', "/");
        let module = match entry_module(&entry, cache.as_mut(), &path) {
            Ok(Some(module)) => {
                modules += 1;
                Some(module)
            }
            Ok(None) => None,
            Err(error) => {
                // A module that fails translation or structural verification
                // is reported and skipped; it never reaches the VM.
                warnings.push(format!("compiled core module {path}: {error}"));
                None
            }
        };
        if let Some(rest) = path.strip_prefix("CoreGui/RobloxGui/") {
            if !rest.is_empty() {
                gui.insert(&rest.split('/').collect::<Vec<_>>(), module);
            }
        } else if let Some(rest) = path.strip_prefix("CorePackages/") {
            if !rest.is_empty() {
                packages.insert(&rest.split('/').collect::<Vec<_>>(), module);
            }
        } else if let Some(rest) = path.strip_prefix("CoreScripts/")
            && matches!(
                entry.class,
                InstanceClass::ModuleScript | InstanceClass::LocalScript | InstanceClass::Script
            )
            && let Some(module) = module
        {
            let source = match module {
                ModuleSource::Text(text) => CoreScriptSource::text(text),
                ModuleSource::Bytecode(bytes) => CoreScriptSource::bytecode(bytes),
            };
            registry.insert(rest.to_owned(), source);
        }
    }
    if let Some(cache) = cache.as_mut() {
        // A cache write failure is not a boot failure.
        let _ = cache.flush();
    }
    Ok(Some(CompiledTrees {
        gui: gui.into_nodes(),
        packages: packages.into_nodes(),
        registry,
        warnings,
        modules,
    }))
}

/// Reads the compiled pack entries from the version cache.
///
/// `Ok(None)` means the cache has no compiled patch. A patch that exists but
/// cannot be read or parsed is an error.
fn compiled_entries(root: &Path) -> Result<Option<Vec<Entry>>, SourceError> {
    let Some(version) = root.parent() else {
        return Ok(None);
    };
    for directory in [
        version.join("ExtraContent").join("models"),
        version.join("content").join("models"),
    ] {
        let path = directory.join("InExperience.rbxm");
        if path.is_file() {
            let bytes = fs::read(&path)
                .map_err(|error| SourceError::Compiled(format!("{}: {error}", path.display())))?;
            let pack = rbx_clientpack::pack_from_model(&bytes, "InExperience")
                .map_err(|error| SourceError::Compiled(format!("{}: {error}", path.display())))?;
            return Ok(Some(pack.entries));
        }
    }
    let zip = version.join("dl").join("extracontent-models.zip");
    let bytes = match fs::read(&zip) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(SourceError::Compiled(format!("{}: {error}", zip.display())));
        }
    };
    let archive = rbx_clientpack::ZipArchive::parse(&bytes)
        .map_err(|error| SourceError::Compiled(format!("{}: {error}", zip.display())))?;
    let Some(entry) = archive.entries().iter().find(|entry| {
        entry
            .name()
            .replace('\\', "/")
            .ends_with("InExperience.rbxm")
    }) else {
        return Ok(None);
    };
    let data = archive
        .read(entry)
        .map_err(|error| SourceError::Compiled(format!("{}: {error}", zip.display())))?;
    let pack = rbx_clientpack::pack_from_model(&data, "InExperience")
        .map_err(|error| SourceError::Compiled(format!("{}: {error}", zip.display())))?;
    Ok(Some(pack.entries))
}

/// Converts one compiled source into a loadable module payload.
///
/// Translation verifies the decoded instruction stream; a module that fails
/// is returned as an error so the caller can report it and skip it.
fn entry_module(
    entry: &Entry,
    cache: Option<&mut rbx_bytecode::TranslationCache>,
    path: &str,
) -> Result<Option<ModuleSource>, String> {
    match &entry.source {
        Some(PackSource::Text(text)) => Ok(Some(ModuleSource::Text(text.clone()))),
        Some(PackSource::Bytecode(bytecode)) => {
            let mut cache = cache;
            if let Some(cache) = cache.as_deref_mut()
                && let Some(cached) = cache.get(path, &bytecode.payload)
            {
                return match cached {
                    rbx_bytecode::CachedTranslation::Ready(bytes) => {
                        Ok(Some(ModuleSource::Bytecode(bytes)))
                    }
                    rbx_bytecode::CachedTranslation::Failed(message) => Err(message),
                };
            }
            match rbx_bytecode::v14::translate(&bytecode.payload) {
                Ok(translated) => {
                    if let Some(cache) = cache {
                        cache.insert(path, &bytecode.payload, translated.clone());
                    }
                    Ok(Some(ModuleSource::Bytecode(translated)))
                }
                Err(error) => {
                    let message = error.to_string();
                    if let Some(cache) = cache {
                        cache.insert_failure(path, &bytecode.payload, &message);
                    }
                    Err(message)
                }
            }
        }
        None => Ok(None),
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
