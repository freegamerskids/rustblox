//! Host support for the rustblox core user interface.
//!
//! The core UI is Luau, not native drawing. This crate installs the
//! client-only `CoreGui` service, creates the protected core scripts and runs
//! them before place scripts, and owns the registry behind
//! `StarterGui:SetCore`, `StarterGui:SetCoreGuiEnabled`,
//! `GuiService.TopbarInset` and `GuiService:GetGuiInset`.
//!
//! # Script sets
//!
//! By default the embedded original modules from `rbx-corescripts` are used.
//! [`CoreScriptConfig::directory`] replaces the whole set with user-supplied
//! `*.luau` files. A directory may contain a `corescripts.manifest` file: each
//! non-empty, non-`#` line names one file in boot order. Without a manifest,
//! the direct `*.luau` children are loaded in file-name order. A file that
//! fails to compile is reported once and skipped; if no external file
//! compiles, the embedded set is used with a warning.
//!
//! The loader never downloads or vendors Roblox's CoreScripts. A user-supplied
//! directory is an explicit override and runs only as far as rustblox's
//! script-visible API matches the scripts it contains.
//!
//! # Draw order
//!
//! `CoreGui`'s `ScreenGui` children are ordinary layers. The player marks them
//! with a higher paint band, so they paint above every `PlayerGui` layer
//! regardless of either layer's `DisplayOrder`, while keeping their relative
//! order inside the band.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use rbx_dom::{DomError, Instance};
use rbx_math::{Rect, Vector2};
use rbx_script::{CoreGuiService, CoreGuiType, CoreNotification, ScriptContext, ScriptContextKind};
use rbx_variant::{ProtectedString, Variant};

pub mod app;
pub mod player_scripts;
pub mod source;

/// The topbar height before the topbar module reports its own inset.
///
/// The embedded topbar uses the same value. A place `ScreenGui` that does not
/// set `IgnoreGuiInset` is pushed down by this many logical pixels from boot.
/// The GUI inset reserved for the top bar before the core UI reports one.
///
/// The modern `TopBarApp` pill sits at an 8 px margin and is 50 px tall, so
/// content placed below the inset must start at 58 px; the legacy 40 px bar
/// left chat and notifications underneath the pill. Overridden whenever the
/// core UI reports `GuiService.TopbarInset` itself.
pub const DEFAULT_TOPBAR_HEIGHT: f32 = 58.0;

/// The file name a directory may use to state its boot order.
pub const MANIFEST_FILE: &str = "corescripts.manifest";

/// The folder inside `CoreGui` holding the running core scripts.
pub const CORE_SCRIPTS_FOLDER: &str = "CoreScripts";

/// The maximum number of queued `SendNotification` payloads.
const MAX_QUEUED_NOTIFICATIONS: usize = 32;

/// Which source supplies the modules the Studio package does not ship.
///
/// The player's `InExperience` patch carries the in-experience `CoreGui` and
/// `CorePackages` trees as compiled bytecode. The Studio package carries the
/// same code as source text for most modules and a pre-extracted supplement
/// for the rest. The origin chooses what fills the gap.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CoreScriptOrigin {
    /// Use the compiled `InExperience` patch when the version cache has it,
    /// otherwise fall back to the Studio package's supplements.
    #[default]
    Auto,
    /// Use only the Studio source package and its pre-extracted supplements.
    Studio,
    /// Require the compiled `InExperience` patch and report its absence.
    Compiled,
}

/// How the core script set is chosen.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CoreScriptConfig {
    /// A user-supplied directory that replaces the embedded modules.
    ///
    /// `None` uses the embedded original modules.
    pub directory: Option<PathBuf>,
    /// A Roblox Studio source-package root (`CoreScripts`, `LuaPackages`,
    /// `CorePackages` and `PlayerScripts`).
    ///
    /// When set, the loader builds the real `RobloxGui` and `CorePackages`
    /// trees and registers the core-script sources instead of starting the
    /// rustblox fallback modules.
    pub source_root: Option<PathBuf>,
    /// The module source for the trees the Studio package omits.
    pub origin: CoreScriptOrigin,
    /// The directory for the translated-bytecode pack.
    ///
    /// The pack makes a warm boot skip translation of the compiled patch. A
    /// missing or unwritable directory is not an error.
    pub bytecode_cache: Option<PathBuf>,
}

impl CoreScriptConfig {
    /// Builds the embedded configuration.
    pub fn embedded() -> Self {
        Self::default()
    }

    /// Builds a configuration that loads `directory` instead of the embedded
    /// modules.
    pub fn from_directory(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: Some(directory.into()),
            source_root: None,
            origin: CoreScriptOrigin::default(),
            bytecode_cache: None,
        }
    }

    /// Builds a configuration that runs Roblox's own Studio source packages
    /// from `root`.
    pub fn from_source_root(root: impl Into<PathBuf>) -> Self {
        Self {
            directory: None,
            source_root: Some(root.into()),
            origin: CoreScriptOrigin::default(),
            bytecode_cache: None,
        }
    }

    /// Selects where the modules the Studio package omits come from.
    #[must_use]
    pub fn with_origin(mut self, origin: CoreScriptOrigin) -> Self {
        self.origin = origin;
        self
    }

    /// Selects the translated-bytecode cache directory.
    #[must_use]
    pub fn with_bytecode_cache(mut self, directory: Option<PathBuf>) -> Self {
        self.bytecode_cache = directory;
        self
    }
}

/// A failure to install the core UI.
#[derive(Debug)]
pub enum CoreGuiError {
    /// Core UI is only available in a client script context.
    NotClient,
    /// The Roblox source tree could not be read.
    Source(source::SourceError),
    /// This context already owns an installed core UI set.
    AlreadyInstalled,
    /// The instance tree did not expose a `CoreGui` service.
    Unavailable,
    /// Creating the service, folder or script instances failed.
    Dom(DomError),
    /// The `UniversalApp` patch could not be read or installed.
    App(String),
}

impl fmt::Display for CoreGuiError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotClient => formatter.write_str("CoreGui is only available on the client"),
            Self::Source(error) => write!(formatter, "core script source: {error}"),
            Self::AlreadyInstalled => formatter.write_str("CoreGui is already installed"),
            Self::Unavailable => formatter.write_str("the CoreGui service is unavailable"),
            Self::Dom(error) => write!(formatter, "CoreGui instance error: {error}"),
            Self::App(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for CoreGuiError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Dom(error) => Some(error),
            Self::Source(error) => Some(error),
            Self::NotClient | Self::AlreadyInstalled | Self::Unavailable | Self::App(_) => None,
        }
    }
}

impl From<DomError> for CoreGuiError {
    fn from(error: DomError) -> Self {
        Self::Dom(error)
    }
}

impl From<source::SourceError> for CoreGuiError {
    fn from(error: source::SourceError) -> Self {
        Self::Source(error)
    }
}

/// One installed core UI runtime.
#[derive(Debug, Clone)]
pub struct CoreGui {
    root: Instance,
    state: Rc<CoreGuiState>,
    warnings: Vec<String>,
    source: Option<source::RobloxSource>,
}

impl CoreGui {
    /// The `CoreGui` service instance.
    pub fn root(&self) -> &Instance {
        &self.root
    }

    /// The warnings produced while loading the script set.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// The Roblox source tree that was installed, when this is the real
    /// CoreScripts path rather than the embedded fallback.
    pub fn roblox_source(&self) -> Option<&source::RobloxSource> {
        self.source.as_ref()
    }

    /// The top-left GUI inset the topbar currently reserves.
    pub fn gui_inset(&self) -> Vector2 {
        self.state.gui_inset()
    }

    /// The current `GuiService.TopbarInset` rectangle.
    pub fn topbar_inset(&self) -> Rect {
        self.state.topbar_inset()
    }

    /// The value of one `CoreGui` attribute.
    pub fn attribute(&self, name: &str) -> Option<Variant> {
        self.root.get_attribute(name)
    }

    /// Wraps an app-patch installation.
    pub(crate) fn from_app(root: Instance, state: Rc<CoreGuiState>, warnings: Vec<String>) -> Self {
        Self {
            root,
            state,
            warnings,
            source: None,
        }
    }
}

/// Creates the registry behind `StarterGui` for an app-patch installation.
pub(crate) fn new_core_gui_state() -> Rc<CoreGuiState> {
    Rc::new(CoreGuiState::new())
}

/// The `CoreGui` service in `dom`, if it has been created.
pub fn core_gui_root(dom: &rbx_dom::Dom) -> Option<Instance> {
    dom.root().find_service("CoreGui").ok().flatten()
}

/// Whether the core UI is installed in `dom`.
pub fn is_installed(dom: &rbx_dom::Dom) -> bool {
    core_gui_root(dom)
        .and_then(|root| root.find_first_child(CORE_SCRIPTS_FOLDER, false))
        .is_some()
}

/// Whether `layer` is a `ScreenGui` below the `CoreGui` service.
pub fn is_core_gui_layer(layer: &Instance) -> bool {
    let mut current = Some(layer.clone());
    while let Some(node) = current {
        if node.class_name() == "CoreGui" {
            return true;
        }
        current = node.parent();
    }
    false
}

/// Installs the protected `CoreGui` service and its script set on a client
/// context.
///
/// The scripts are created but not started; the caller's subsequent
/// [`ScriptContext::boot`] starts them before place scripts. Compile failures
/// and fallbacks are returned in [`CoreGui::warnings`].
pub fn install(
    context: &mut ScriptContext,
    config: &CoreScriptConfig,
) -> Result<CoreGui, CoreGuiError> {
    install_profiled(context, config, None)
}

/// Wall-clock cost of installing the real Roblox core UI.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CoreInstallTimings {
    /// Reading, caching and normalising the Studio source tree.
    pub source_load: std::time::Duration,
    /// Creating the `RobloxGui` and `CorePackages` instances.
    pub tree_install: std::time::Duration,
}

/// [`install`] with optional phase timings.
pub fn install_profiled(
    context: &mut ScriptContext,
    config: &CoreScriptConfig,
    timings: Option<&mut CoreInstallTimings>,
) -> Result<CoreGui, CoreGuiError> {
    if context.kind() != ScriptContextKind::Client {
        return Err(CoreGuiError::NotClient);
    }
    let dom = context.dom();
    let data_model = dom.root();
    let root = data_model
        .get_service("CoreGui")?
        .ok_or(CoreGuiError::Unavailable)?;
    if root.find_first_child(CORE_SCRIPTS_FOLDER, false).is_some() {
        return Err(CoreGuiError::AlreadyInstalled);
    }

    if let Some(source_root) = &config.source_root {
        return install_roblox(
            context,
            source_root,
            config.origin,
            root,
            config.bytecode_cache.as_deref(),
            timings,
        );
    }

    let (scripts, warnings) = resolve_scripts(context, config);
    let folder = dom.new_instance_with_parent("Folder", Some(&root))?;
    folder.set_name(CORE_SCRIPTS_FOLDER)?;

    for script in scripts {
        let instance = dom.new_instance_with_parent("LocalScript", Some(&folder))?;
        instance.set_name(&script.name)?;
        instance.load_property(
            "Source",
            Variant::ProtectedString(ProtectedString(script.source)),
        )?;
        instance.load_property("Disabled", Variant::Bool(false))?;
        instance.load_property("Archivable", Variant::Bool(false))?;
        context.mark_core_script(&instance);
    }

    let state = Rc::new(CoreGuiState::new());
    context.set_core_gui_service(state.clone());
    context.protect_subtree(&root);
    Ok(CoreGui {
        root,
        state,
        warnings,
        source: None,
    })
}

/// Installs the real Roblox source tree.
fn install_roblox(
    context: &mut ScriptContext,
    source_root: &Path,
    origin: CoreScriptOrigin,
    root: Instance,
    bytecode_cache: Option<&Path>,
    mut timings: Option<&mut CoreInstallTimings>,
) -> Result<CoreGui, CoreGuiError> {
    let load_start = std::time::Instant::now();
    let loaded = source::load_with_cache(source_root, origin, bytecode_cache)?;
    if let Some(timings) = timings.as_deref_mut() {
        timings.source_load += load_start.elapsed();
    }
    let install_start = std::time::Instant::now();
    let dom = Rc::clone(&context.dom());
    let data_model = dom.root();
    let core_packages = data_model
        .get_service("CorePackages")?
        .ok_or(CoreGuiError::Unavailable)?;
    let roblox_gui = match root.find_first_child("RobloxGui", false) {
        Some(existing) => existing,
        None => {
            let folder = dom.new_instance_with_parent("ScreenGui", Some(&root))?;
            folder.set_name("RobloxGui")?;
            folder
        }
    };
    roblox_gui.load_property("Archivable", Variant::Bool(false))?;
    let scripts_folder = dom.new_instance_with_parent("Folder", Some(&root))?;
    scripts_folder.set_name(CORE_SCRIPTS_FOLDER)?;
    scripts_folder.load_property("Archivable", Variant::Bool(false))?;

    let starters = source::install_tree(
        context,
        &loaded,
        &scripts_folder,
        &roblox_gui,
        &core_packages,
    )?;
    if let Some(timings) = timings {
        timings.tree_install += install_start.elapsed();
    }
    let state = Rc::new(CoreGuiState::new());
    context.set_core_gui_service(state.clone());
    context.protect_subtree(&root);
    context.protect_subtree(&core_packages);
    let _ = starters;
    Ok(CoreGui {
        root,
        state,
        warnings: loaded.warnings().to_vec(),
        source: Some(loaded),
    })
}

struct LoadedScript {
    name: String,
    source: String,
}

struct ExternalFile {
    file_name: String,
    stem: String,
    source: String,
}

fn resolve_scripts(
    context: &ScriptContext,
    config: &CoreScriptConfig,
) -> (Vec<LoadedScript>, Vec<String>) {
    let mut warnings = Vec::new();
    if let Some(directory) = &config.directory {
        let (files, mut read_warnings) = load_external(directory);
        warnings.append(&mut read_warnings);
        let mut compiled = Vec::new();
        for file in files {
            match context.compile_source(&file.file_name, &file.source) {
                Ok(()) => compiled.push(LoadedScript {
                    name: file.stem,
                    source: file.source,
                }),
                Err(error) => warnings.push(format!("core scripts: {}: {error}", file.file_name)),
            }
        }
        if !compiled.is_empty() {
            return (compiled, warnings);
        }
        warnings.push(format!(
            "core scripts: {directory:?} produced no compilable script; using the embedded set"
        ));
    }
    (embedded(), warnings)
}

fn embedded() -> Vec<LoadedScript> {
    rbx_corescripts::scripts()
        .iter()
        .map(|script| LoadedScript {
            name: script.name.to_owned(),
            source: script.source.to_owned(),
        })
        .collect()
}

/// Reads every external module in the documented order.
fn load_external(directory: &Path) -> (Vec<ExternalFile>, Vec<String>) {
    let mut warnings = Vec::new();
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) => {
            warnings.push(format!("core scripts: {}: {error}", directory.display()));
            return (Vec::new(), warnings);
        }
    };

    let manifest = directory.join(MANIFEST_FILE);
    let names: Vec<String> = if manifest.is_file() {
        match std::fs::read_to_string(&manifest) {
            Ok(text) => text
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty() && !line.starts_with('#'))
                .map(str::to_owned)
                .collect(),
            Err(error) => {
                warnings.push(format!("core scripts: {}: {error}", manifest.display()));
                Vec::new()
            }
        }
    } else {
        let mut names = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file()
                && path
                    .extension()
                    .is_some_and(|extension| extension == "luau")
            {
                names.push(entry.file_name().to_string_lossy().into_owned());
            }
        }
        names.sort();
        names
    };

    let mut files = Vec::new();
    for name in names {
        let relative = Path::new(&name);
        if relative.is_absolute() || relative.components().count() != 1 {
            warnings.push(format!("core scripts: {name}: expected a direct file name"));
            continue;
        }
        if relative
            .extension()
            .is_none_or(|extension| extension != "luau")
        {
            warnings.push(format!("core scripts: {name}: expected a .luau file"));
            continue;
        }
        let path = directory.join(&name);
        if !path.is_file() {
            warnings.push(format!("core scripts: {name}: file not found"));
            continue;
        }
        match std::fs::read_to_string(&path) {
            Ok(source) => files.push(ExternalFile {
                stem: path
                    .file_stem()
                    .map_or_else(|| name.clone(), |stem| stem.to_string_lossy().into_owned()),
                file_name: name,
                source,
            }),
            Err(error) => warnings.push(format!("core scripts: {name}: {error}")),
        }
    }
    (files, warnings)
}

/// The registry behind `StarterGui` and `GuiService`'s core members.
#[derive(Debug)]
struct CoreGuiState {
    enabled: RefCell<[bool; 10]>,
    topbar: Cell<Rect>,
    menu_open: Cell<bool>,
    inspect_menu_enabled: Cell<bool>,
    emotes_menu_open: Cell<bool>,
    notifications: RefCell<VecDeque<CoreNotification>>,
}

impl CoreGuiState {
    fn new() -> Self {
        Self {
            enabled: RefCell::new([true; 10]),
            topbar: Cell::new(Rect::new(
                Vector2::ZERO,
                Vector2::new(0.0, DEFAULT_TOPBAR_HEIGHT),
            )),
            menu_open: Cell::new(false),
            inspect_menu_enabled: Cell::new(true),
            emotes_menu_open: Cell::new(false),
            notifications: RefCell::new(VecDeque::new()),
        }
    }

    fn gui_inset(&self) -> Vector2 {
        Vector2::new(0.0, self.topbar.get().height().max(0.0))
    }
}

impl CoreGuiService for CoreGuiState {
    fn set_enabled(&self, kind: CoreGuiType, enabled: bool) {
        let mut settings = self.enabled.borrow_mut();
        if kind == CoreGuiType::All {
            settings.fill(enabled);
        } else {
            settings[kind.value() as usize] = enabled;
        }
    }

    fn enabled(&self, kind: CoreGuiType) -> bool {
        self.enabled.borrow()[kind.value() as usize]
    }

    fn topbar_inset(&self) -> Rect {
        self.topbar.get()
    }

    fn set_topbar_inset(&self, inset: Rect) {
        self.topbar.set(inset);
    }

    fn menu_is_open(&self) -> bool {
        self.menu_open.get()
    }

    fn set_menu_is_open(&self, open: bool, _menu: Option<String>) {
        self.menu_open.set(open);
    }

    fn inspect_menu_enabled(&self) -> bool {
        self.inspect_menu_enabled.get()
    }

    fn set_inspect_menu_enabled(&self, enabled: bool) {
        self.inspect_menu_enabled.set(enabled);
    }

    fn emotes_menu_open(&self) -> bool {
        self.emotes_menu_open.get()
    }

    fn set_emotes_menu_open(&self, open: bool) {
        self.emotes_menu_open.set(open);
    }

    fn send_notification(&self, notification: CoreNotification) {
        let mut queue = self.notifications.borrow_mut();
        if queue.len() >= MAX_QUEUED_NOTIFICATIONS {
            queue.pop_front();
        }
        queue.push_back(notification);
    }

    fn take_notification(&self) -> Option<CoreNotification> {
        self.notifications.borrow_mut().pop_front()
    }

    fn core_version(&self) -> String {
        format!("rustblox {}", env!("CARGO_PKG_VERSION"))
    }
}
