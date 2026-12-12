//! Reusable engine wiring: place loading and the deterministic script runner.
//!
//! [`load_place`] turns serialized bytes into a reflection-backed
//! [`Dom`] whose properties are validated against the compiled-in
//! reflection database. [`Engine`] wraps a [`ScriptContext`] over that tree and
//! exposes captured output incrementally, so a front end can stream `print`,
//! `warn` and uncaught-error records as it boots and advances frames.
//!
//! The module is deliberately independent of the command line: the `player`
//! binary, tests and later GUI work all drive the same [`Engine`].

mod anim;
mod assets;
mod audio;
pub mod auth;
pub mod avatar;
mod avatar_clothing;
mod camera;
mod character;
mod character_scripts;
mod client_flags;
mod controls;
mod effects;
pub mod font;
mod gui;
mod gui_events;
mod humanoid;
mod input;
pub mod live;
mod metadata;
mod net;
mod physics;
mod player_module;
mod procedural_anim;
mod scene;
mod services;
mod style;
mod terrain;

pub use assets::{
    ClientPackageConfig, ContentConfig, ContentError, ContentHost, ContextContentService,
    RemoteConfig, SharedContentHost, UreqPackageTransport, UreqRemoteSource, open_shared,
};
pub use audio::{
    AudioHost, CHANNELS as AUDIO_CHANNELS, SAMPLE_RATE as AUDIO_SAMPLE_RATE,
    STEREO_CHANNELS as AUDIO_STEREO_CHANNELS, SoundAssetProbe,
};
pub use avatar::{
    AVATAR_API_BASE, AVATAR_PACKAGE, AvatarApi, AvatarAppearance, AvatarAsset, AvatarConfig,
    AvatarError, AvatarHost, R6_RIG_PATH, R15_RIG_PATH, UreqAvatarApi, asset_reference,
    native_r6_rig, native_r15_rig, parse_appearance, rewrite_asset_references,
};
pub use camera::{CameraBounds, CameraConfig, CameraController};
pub use character::{CharacterConfig, build_default_character, build_default_character_at};
pub use character_scripts::CharacterScriptsSource;
pub use client_flags::{ClientFlagOptions, bytecode_cache_dir, load_client_flags};
pub use controls::{ControlConfig, PlayerController};
pub use effects::EffectsHost;
pub use font::{PackageFontSource, PackageFonts};
pub use gui::{
    DeliveredGuiAction, GuiActionKind, GuiScene, MonospaceFontMetrics, PlayerGuiHitTest,
    collect_screen_guis, player_gui_roots,
};
pub(crate) use gui::{GuiSceneCache, GuiScenePhases};
pub use humanoid::CharacterSystem;
pub use input::{FocusedTextBoxState, WindowInputState};
pub use live::{LiveClient, LiveError, PendingJoin};
pub use metadata::ReflectionMetadata;
pub use net::{Session, SessionError, SessionErrorRecord, SessionOutput};
pub use physics::PhysicsWorldProvider;
pub use player_module::{install_player_module_template, install_player_scripts_template};

/// Where the default player scripts come from for a client boot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PlayerScriptsMode {
    /// Roblox's Studio `PlayerScripts` source when the version cache has it,
    /// otherwise the original rustblox `PlayerModule`.
    #[default]
    Auto,
    /// Roblox's Studio `PlayerScripts` source; a missing cache is an error.
    Roblox,
    /// The original rustblox `PlayerModule` in `rbx-corescripts`.
    Rustblox,
}

/// Reads the default `Animate`/`Health` models below a content
/// `avatar/scripts` root.
pub fn load_character_scripts(root: &std::path::Path) -> Option<CharacterScriptsSource> {
    character_scripts::load(root)
}

impl PlayerScriptsMode {
    /// Parses the `--playerscripts` value.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "roblox" => Some(Self::Roblox),
            "rustblox" => Some(Self::Rustblox),
            "auto" => Some(Self::Auto),
            _ => None,
        }
    }
}
pub use procedural_anim::{AnimationConfig, CharacterPose, ProceduralAnimator};
pub use scene::{
    SceneSettings, build_frame_input, build_frame_input_with_content,
    build_frame_input_with_content_and_terrain, build_frame_input_with_content_terrain_effects,
    build_frame_input_with_terrain, build_snapshot, build_snapshot_with_content,
    build_snapshot_with_terrain,
};
pub use services::{ServicesConfig, ServicesHost, reset_data_root};
pub use terrain::{TerrainEligibility, TerrainEngine};

use std::cell::RefCell;
use std::fmt;
use std::io::{self, Write};
use std::path::Path;
use std::rc::Rc;

use rbx_dom::{ClassRegistry, Dom, Instance, PropertyRegistry, ReflectionClasses};
use rbx_formats::Tree;
use rbx_formats::dom::{ImportNote, ImportReport, ImportSkip, tree_to_dom};
use rbx_formats::xml::{Diagnostic, XmlReader};
use rbx_reflection::PropertyDescriptor;
use rbx_reflection::ReflectionDatabase;
use rbx_script::{
    AnimProvider, AudioService, ContentService, EffectService, ErrorRecord, OutputKind,
    OutputRecord, PhysicsStep, ScriptContext, ScriptContextKind, ScriptError, ScriptMetadata,
    SoundAssetResolver, WorldQueries,
};
use rbx_variant::{Ref, Variant};

/// The leading bytes of every binary place or model file.
const BINARY_MAGIC: &[u8] = b"<roblox!";
/// The UTF-8 byte-order mark an XML document may start with.
const UTF8_BOM: &[u8] = b"\xEF\xBB\xBF";

/// The container format of a place or model file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlaceFormat {
    /// Binary rbxl/rbxm.
    Binary,
    /// XML rbxlx/rbxmx.
    Xml,
}

impl PlaceFormat {
    /// Recognises the container format from the file's leading bytes.
    ///
    /// Binary files start with the `<roblox!` magic and XML documents with a
    /// `<roblox` root element, optionally preceded by a byte-order mark, an
    /// XML declaration or whitespace. Returns `None` for anything else.
    pub fn sniff(bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(BINARY_MAGIC) {
            return Some(Self::Binary);
        }
        let bytes = bytes.strip_prefix(UTF8_BOM).unwrap_or(bytes);
        let bytes = trim_leading_whitespace(bytes);
        if bytes.starts_with(b"<roblox") || bytes.starts_with(b"<?xml") {
            Some(Self::Xml)
        } else {
            None
        }
    }
}

/// Skips leading ASCII whitespace.
fn trim_leading_whitespace(mut bytes: &[u8]) -> &[u8] {
    while let [first, rest @ ..] = bytes {
        if !first.is_ascii_whitespace() {
            break;
        }
        bytes = rest;
    }
    bytes
}

/// Class metadata used while materializing a serialized place or model.
///
/// It answers everything from reflection except creatability: a file reader
/// may construct classes the engine marks `NotCreatable` (for example
/// `Terrain`, which is saved as a child of `Workspace`), because place files
/// legitimately contain them. The script-facing constructor still follows the
/// strict reflection answer through [`ReflectionMetadata`].
#[derive(Debug, Clone, Copy, Default)]
pub struct PlaceClasses {
    classes: ReflectionClasses,
}

impl PlaceClasses {
    /// Wraps a reflection database.
    pub fn new(database: &'static ReflectionDatabase) -> Self {
        Self {
            classes: ReflectionClasses::new(database),
        }
    }

    /// The reflection registry this loader delegates to.
    pub fn reflection(&self) -> ReflectionClasses {
        self.classes
    }
}

impl ClassRegistry for PlaceClasses {
    fn is_known(&self, class: &str) -> bool {
        self.classes.is_known(class)
    }

    fn inherits(&self, class: &str, base: &str) -> bool {
        self.classes.inherits(class, base)
    }

    fn is_creatable(&self, class: &str) -> bool {
        self.classes.is_known(class) && class != "DataModel" && !self.classes.is_service(class)
    }

    fn is_service(&self, class: &str) -> bool {
        self.classes.is_service(class)
    }

    fn default_name(&self, class: &str) -> String {
        self.classes.default_name(class)
    }

    fn property_registry(&self) -> Option<&dyn PropertyRegistry> {
        Some(self)
    }
}

impl PropertyRegistry for PlaceClasses {
    fn property(&self, class: &str, name: &str) -> Option<&PropertyDescriptor> {
        self.classes.property(class, name)
    }

    fn property_names(&self, class: &str) -> Vec<&str> {
        self.classes.property_names(class)
    }

    fn default_value(&self, class: &str, name: &str) -> Option<Variant> {
        self.classes.default_value(class, name)
    }

    fn enum_has_item(&self, name: &str, value: u32) -> bool {
        self.classes.enum_has_item(name, value)
    }
}

/// A serialized place or model materialized into the live instance tree.
#[derive(Debug)]
pub struct LoadedPlace {
    /// The reflection-backed live tree.
    pub dom: Dom,
    /// Which items and properties the import skipped or rewrote.
    pub report: ImportReport,
    /// The container format the source bytes used.
    pub format: PlaceFormat,
    /// Non-fatal XML reader diagnostics; empty for binary sources.
    pub diagnostics: Vec<Diagnostic>,
}

/// A failure to load a place or create the script host.
#[derive(Debug)]
pub enum EngineError {
    /// The file could not be read.
    Io(io::Error),
    /// The bytes are neither a binary place nor an XML document.
    UnrecognizedFormat,
    /// The binary container is malformed.
    Binary(rbx_formats::binary::BinaryError),
    /// The XML document is malformed.
    Xml(rbx_formats::xml::XmlError),
    /// The instance tree rejected a host operation.
    Dom(rbx_dom::DomError),
    /// The terrain subsystem rejected an operation.
    Terrain(String),
    /// The script host rejected the instance tree or a host operation.
    Script(ScriptError),
    /// Building or driving an in-process network session failed.
    Session(Box<SessionError>),
    /// The content directory or its manifest could not be opened.
    Content(ContentError),
    /// A local service backend could not be opened.
    Service(rbx_services::ServiceError),
    /// The native core UI could not be installed.
    CoreGui(rbx_coregui::CoreGuiError),
    /// The app shell could not install one of its host pieces.
    App(String),
    /// The default player scripts could not be installed.
    PlayerModule(String),
    /// The host configuration or a host-owned tree operation is invalid.
    Config(String),
    /// The default character scripts could not be loaded or installed.
    CharacterScripts(String),
}

impl fmt::Display for EngineError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "could not read place: {error}"),
            Self::UnrecognizedFormat => formatter.write_str(
                "unrecognized place format: expected the binary `<roblox!` magic or an XML document",
            ),
            Self::Binary(error) => write!(formatter, "binary place error: {error}"),
            Self::Xml(error) => write!(formatter, "XML place error: {error}"),
            Self::Dom(error) => write!(formatter, "instance tree error: {error}"),
            Self::Terrain(message) => write!(formatter, "terrain error: {message}"),
            Self::Script(error) => write!(formatter, "script host error: {error}"),
            Self::Session(error) => write!(formatter, "session error: {error}"),
            Self::Content(error) => write!(formatter, "{error}"),
            Self::Service(error) => write!(formatter, "service backend error: {error}"),
            Self::CoreGui(error) => write!(formatter, "core UI error: {error}"),
            Self::App(message) => write!(formatter, "app host error: {message}"),
            Self::PlayerModule(message) => write!(formatter, "player module error: {message}"),
            Self::Config(message) => formatter.write_str(message),
            Self::CharacterScripts(message) => {
                write!(formatter, "character scripts error: {message}")
            }
        }
    }
}

impl std::error::Error for EngineError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Binary(error) => Some(error),
            Self::Xml(error) => Some(error),
            Self::Dom(error) => Some(error),
            Self::Terrain(_) => None,
            Self::Script(error) => Some(error),
            Self::Session(error) => Some(error.as_ref()),
            Self::Content(error) => Some(error),
            Self::Service(error) => Some(error),
            Self::CoreGui(error) => Some(error),
            Self::App(_) | Self::PlayerModule(_) | Self::CharacterScripts(_) => None,
            Self::Config(_) => None,
            Self::UnrecognizedFormat => None,
        }
    }
}

impl From<io::Error> for EngineError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<rbx_formats::binary::BinaryError> for EngineError {
    fn from(error: rbx_formats::binary::BinaryError) -> Self {
        Self::Binary(error)
    }
}

impl From<rbx_formats::xml::XmlError> for EngineError {
    fn from(error: rbx_formats::xml::XmlError) -> Self {
        Self::Xml(error)
    }
}

impl From<rbx_script::TerrainApiError> for EngineError {
    fn from(error: rbx_script::TerrainApiError) -> Self {
        Self::Terrain(error.message)
    }
}

impl From<rbx_dom::DomError> for EngineError {
    fn from(error: rbx_dom::DomError) -> Self {
        Self::Dom(error)
    }
}

impl From<ScriptError> for EngineError {
    fn from(error: ScriptError) -> Self {
        Self::Script(error)
    }
}

impl From<SessionError> for EngineError {
    fn from(error: SessionError) -> Self {
        Self::Session(Box::new(error))
    }
}

impl From<ContentError> for EngineError {
    fn from(error: ContentError) -> Self {
        Self::Content(error)
    }
}

impl From<rbx_services::ServiceError> for EngineError {
    fn from(error: rbx_services::ServiceError) -> Self {
        Self::Service(error)
    }
}

impl From<rbx_coregui::CoreGuiError> for EngineError {
    fn from(error: rbx_coregui::CoreGuiError) -> Self {
        Self::CoreGui(error)
    }
}

/// Reads and materializes a place or model from a file.
///
/// The format is decided by the file's leading bytes, not by its extension.
pub fn load_place_file(path: &Path) -> Result<LoadedPlace, EngineError> {
    load_place(&std::fs::read(path)?)
}

/// Materializes a place or model from bytes.
///
/// The bytes are decoded into a plain [`Tree`] with the
/// binary or XML reader, then imported under the live `DataModel` with
/// [`tree_to_dom`]. Unknown classes and properties are skipped and recorded in
/// [`LoadedPlace::report`] instead of failing the load.
pub fn load_place(bytes: &[u8]) -> Result<LoadedPlace, EngineError> {
    let format = PlaceFormat::sniff(bytes).ok_or(EngineError::UnrecognizedFormat)?;
    let metadata = ReflectionMetadata::default();
    let (tree, diagnostics) = match format {
        PlaceFormat::Binary => (rbx_formats::binary::read(bytes)?, Vec::new()),
        PlaceFormat::Xml => {
            let (tree, diagnostics) = XmlReader::new()
                .with_property_types(&metadata)
                .read_with_diagnostics(bytes)?;
            (tree, diagnostics)
        }
    };
    Ok(import_tree(&tree, format).with_diagnostics(diagnostics))
}

/// Imports an already decoded serialized tree into a reflection-backed
/// `DataModel`.
pub fn import_tree(tree: &Tree, format: PlaceFormat) -> LoadedPlace {
    let dom = Dom::new(PlaceClasses::default());
    let report = tree_to_dom(tree, &dom, Some(&dom.root()));
    // Old files carry only the deprecated `FontSize`/`Font` views; resolve
    // them into the authoritative `TextSize`/`FontFace` before scripts run.
    rbx_script::normalize_loaded_font_aliases(&ReflectionMetadata::default(), &dom.root());
    LoadedPlace {
        dom,
        report,
        format,
        diagnostics: Vec::new(),
    }
}

impl LoadedPlace {
    /// Attaches non-fatal XML reader diagnostics.
    fn with_diagnostics(mut self, diagnostics: Vec<Diagnostic>) -> Self {
        self.diagnostics = diagnostics;
        self
    }
}

/// Formats every import skip and note as one human-readable diagnostic line.
///
/// The lines are ordered as the import recorded them: skipped instances first,
/// then property-level notes.
pub fn import_report_lines(report: &ImportReport) -> Vec<String> {
    let mut lines = Vec::with_capacity(report.skipped.len() + report.notes.len());
    for skip in &report.skipped {
        lines.push(match skip {
            ImportSkip::MissingItem { referent } => {
                format!("skipped missing item referent {}", referent.get())
            }
            ImportSkip::Duplicate { referent } => {
                format!("skipped duplicate referent {}", referent.get())
            }
            ImportSkip::Class {
                referent,
                class,
                error,
            } => format!(
                "skipped class {class} (referent {}): {error}",
                referent.get()
            ),
            ImportSkip::Parent {
                referent,
                class,
                error,
            } => format!(
                "skipped {class} (referent {}): parent rejected: {error}",
                referent.get()
            ),
        });
    }
    for note in &report.notes {
        lines.push(match note {
            ImportNote::UnknownProperty {
                referent,
                class,
                property,
            } => format!(
                "note: unknown property {property} on {class} (referent {})",
                referent.get()
            ),
            ImportNote::PropertyRejected {
                referent,
                class,
                property,
                error,
            } => format!(
                "note: rejected property {property} on {class} (referent {}): {error}",
                referent.get()
            ),
            ImportNote::ConversionFailed { referent, property } => format!(
                "note: could not convert property {property} (referent {})",
                referent.get()
            ),
            ImportNote::ForeignParent { parent } => format!(
                "note: parent referent {} belongs to another tree; roots were imported detached",
                parent.get()
            ),
            ImportNote::MalformedBlob { referent, property } => format!(
                "note: malformed {property} blob (referent {})",
                referent.get()
            ),
        });
    }
    lines
}

/// Formats XML reader diagnostics as one line each.
pub fn diagnostic_lines(diagnostics: &[Diagnostic]) -> Vec<String> {
    diagnostics
        .iter()
        .map(|diagnostic| format!("xml {}: {}", diagnostic.position, diagnostic.message))
        .collect()
}

/// Writes one captured `print` or `warn` record to its host stream.
///
/// `print` text goes to `stdout` unchanged; `warn` text goes to `stderr` with a
/// `warning: ` prefix.
pub fn write_output(
    record: &OutputRecord,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<()> {
    match record.kind {
        OutputKind::Print => writeln!(stdout, "{}", record.text),
        OutputKind::Warn => writeln!(stderr, "warning: {}", record.text),
    }
}

/// Writes one uncaught-error record to `stderr`.
///
/// The message is prefixed with `error: `; the stack trace, when present,
/// follows on its own lines.
pub fn write_error(record: &ErrorRecord, stderr: &mut impl Write) -> io::Result<()> {
    writeln!(stderr, "error: {}", record.message)?;
    let trace = record.trace.trim_end();
    if !trace.is_empty() {
        writeln!(stderr, "{trace}")?;
    }
    Ok(())
}

/// Wall-clock cost of the engine phases of one client frame.
///
/// Filled only when a host asks for profiling through
/// [`Engine::advance_profiled`]; the frame loop skips every clock read
/// otherwise.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct EngineFramePhases {
    /// The script host's scheduler frame, including its signals and
    /// resumption points.
    pub script: rbx_script::ScriptFramePhases,
    /// The whole script scheduler frame.
    pub scheduler: std::time::Duration,
    /// Content-phase work (package loads and image-consumer sync).
    pub content: std::time::Duration,
    /// The visual effects phase.
    pub effects: std::time::Duration,
    /// Delivering pending GUI interaction signals.
    pub gui_events: std::time::Duration,
    /// Character finish actions.
    pub characters: std::time::Duration,
    /// The native camera, control and animation controller.
    pub controller: std::time::Duration,
    /// The engine-side GUI layout and computed-property write-back.
    pub gui_sync: std::time::Duration,
    /// Style resolution inside [`EngineFramePhases::gui_sync`].
    pub gui_style: std::time::Duration,
    /// Mapping the GUI tree into plain nodes inside
    /// [`EngineFramePhases::gui_sync`].
    pub gui_map: std::time::Duration,
    /// Laying the GUI out inside [`EngineFramePhases::gui_sync`].
    pub gui_layout: std::time::Duration,
    /// Writing computed properties back to the tree inside
    /// [`EngineFramePhases::gui_sync`].
    pub gui_write: std::time::Duration,
    /// Work the host did outside the displayed engine, such as advancing an
    /// in-process server and the other clients of a session.
    pub host_extra: std::time::Duration,
    /// The whole engine advance.
    pub total: std::time::Duration,
}

/// Wall-clock cost of one engine boot.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct EngineBootPhases {
    /// Installing or finding the player module pair.
    pub player_module: std::time::Duration,
    /// Installing core localization tables.
    pub localizations: std::time::Duration,
    /// Installing the core script instances (source read, compile, create).
    pub core_scripts: std::time::Duration,
    /// Reading and normalising the source tree inside the core-script install.
    pub core_source_load: std::time::Duration,
    /// Creating the GUI and package instances inside the core-script install.
    pub core_tree_install: std::time::Duration,
    /// Running the initial script resumption point.
    pub scripts: std::time::Duration,
}

/// Wall-clock cost of one in-process session construction.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SessionBootPhases {
    /// Booting the server context.
    pub server_boot: EngineBootPhases,
    /// Decoding initial snapshots.
    pub snapshots: std::time::Duration,
    /// Building client replicas.
    pub replicas: std::time::Duration,
    /// Creating the client engines and their network services.
    pub clients: std::time::Duration,
    /// Booting each client context.
    pub client_boot: EngineBootPhases,
}

/// Wall-clock cost of building one play session.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct BootPhases {
    /// Reading and importing the place file.
    pub place_load: std::time::Duration,
    /// Installing the player module template.
    pub player_module: std::time::Duration,
    /// Creating the content host.
    pub content: std::time::Duration,
    /// Loading core localization tables.
    pub localizations: std::time::Duration,
    /// Loading client flags.
    pub client_flags: std::time::Duration,
    /// The session constructor, including both boots.
    pub session: std::time::Duration,
    /// Session internals.
    pub session_detail: SessionBootPhases,
    /// Installing package-backed fonts.
    pub fonts: std::time::Duration,
}

/// Mutable borrows of the GUI-sync sub-phase slots of [`EngineFramePhases`].
struct GuiSyncPhases<'a> {
    total: &'a mut std::time::Duration,
    style: &'a mut std::time::Duration,
    map: &'a mut std::time::Duration,
    layout: &'a mut std::time::Duration,
    write: &'a mut std::time::Duration,
}

/// Times `run` into `slot` when profiling is enabled.
fn time_into<T>(slot: Option<&mut std::time::Duration>, run: impl FnOnce() -> T) -> T {
    let start = slot.as_ref().map(|_| std::time::Instant::now());
    let output = run();
    if let (Some(slot), Some(start)) = (slot, start) {
        *slot += start.elapsed();
    }
    output
}

/// A booted script host over a loaded place.
///
/// The engine never reads a wall clock. [`Engine::boot`] runs the initial
/// resumption point and [`Engine::advance`] runs one scheduler frame of
/// simulated time, following `docs/spec/script-host.md` and
/// `docs/spec/frame-pipeline.md`.
pub struct Engine {
    context: ScriptContext,
    content: Option<SharedContentHost>,
    context_content: Option<Rc<RefCell<ContextContentService>>>,
    audio: Rc<RefCell<AudioHost>>,
    /// The persisted `UserGameSettings` shared with the script context.
    user_settings: Rc<RefCell<rbx_services::settings::SettingsStore>>,
    /// Problems reading the settings document at startup.
    settings_warnings: Vec<String>,
    /// The persisted per-place settings behind `PlaceSettings`.
    place_settings: Rc<RefCell<rbx_services::place_settings::PlaceSettingsStore>>,
    /// Problems reading the place settings document at startup.
    place_settings_warnings: Vec<String>,
    input: Option<Rc<input::InputRuntime>>,
    characters: Rc<RefCell<CharacterSystem>>,
    physics: Rc<RefCell<PhysicsWorldProvider>>,
    terrain: Rc<RefCell<TerrainEngine>>,
    effects: Rc<RefCell<EffectsHost>>,
    anim: Rc<RefCell<dyn AnimProvider>>,
    controller: Option<PlayerController>,
    local_player: Option<Ref>,
    services: Option<ServicesHost>,
    output_seen: usize,
    error_seen: usize,
    gui_events: gui_events::GuiEventState,
    core_gui: Option<rbx_coregui::CoreGui>,
    core_gui_error: Option<rbx_coregui::CoreGuiError>,
    core_scripts_dir: Option<std::path::PathBuf>,
    core_scripts_source: Option<std::path::PathBuf>,
    core_scripts_origin: rbx_coregui::CoreScriptOrigin,
    locale: String,
    core_localizations: Vec<rbx_services::localization::LocalizationTableData>,
    core_scripts_bytecode_cache: Option<std::path::PathBuf>,
    scripted_player_module: bool,
    player_scripts_source: Option<Rc<rbx_coregui::player_scripts::PlayerScriptsSource>>,
    character_scripts: Option<Rc<character_scripts::CharacterScriptsSource>>,
    character_script_characters: std::collections::HashSet<Ref>,
    player_module: Option<player_module::PlayerModuleInstall>,
    player_module_error: Option<EngineError>,
    native_player_controls: bool,
    gui_sync_error: Option<String>,
    gui_font: Option<Rc<PackageFonts>>,
    host_gui_layout: bool,
    chat_layout: ChatLayoutState,
    /// Whether the chat input has been focused at least once. Until then the
    /// log window stays closed and only the compact input bar shows.
    chat_window_opened: bool,
    /// Whether the one-time translation notice was added to the chat log.
    chat_notice_sent: bool,
    chat_status_sent: bool,
    chat_status_frames: u8,
}

/// Cached engine-side layout of the default chat window.
#[derive(Default)]
struct ChatLayoutState {
    window: Option<Ref>,
    input: Option<Ref>,
}

impl fmt::Debug for Engine {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Engine")
            .field("kind", &self.context.kind())
            .field("time", &self.context.time())
            .field("output_seen", &self.output_seen)
            .field("error_seen", &self.error_seen)
            .finish_non_exhaustive()
    }
}

impl Engine {
    /// Creates a server, client or plugin script host over `dom`.
    ///
    /// The tree must have been built with a reflection-compatible class
    /// registry; [`load_place`] produces one. The host uses the compiled-in
    /// reflection database for its class and enum facts.
    pub fn new(dom: Dom, kind: ScriptContextKind) -> Result<Self, EngineError> {
        let content = Rc::new(RefCell::new(ContentHost::empty(".")));
        Self::with_metadata_and_content(
            dom,
            kind,
            Rc::new(ReflectionMetadata::default()),
            Some(content),
        )
    }

    /// Creates a script host over `dom` with caller-supplied metadata.
    pub fn with_metadata(
        dom: Dom,
        kind: ScriptContextKind,
        metadata: Rc<dyn ScriptMetadata>,
    ) -> Result<Self, EngineError> {
        Self::with_metadata_and_content(dom, kind, metadata, None)
    }

    /// Creates a script host over `dom` with an installed content backend.
    pub fn with_content(
        dom: Dom,
        kind: ScriptContextKind,
        content: SharedContentHost,
    ) -> Result<Self, EngineError> {
        Self::with_metadata_and_content(
            dom,
            kind,
            Rc::new(ReflectionMetadata::default()),
            Some(content),
        )
    }

    /// Creates a script host with caller-supplied metadata and content.
    pub fn with_metadata_and_content(
        dom: Dom,
        kind: ScriptContextKind,
        metadata: Rc<dyn ScriptMetadata>,
        content: Option<SharedContentHost>,
    ) -> Result<Self, EngineError> {
        if let Some(content) = &content {
            content.borrow_mut().prime(&dom);
        }
        let mut context = ScriptContext::new(kind, dom, Rc::clone(&metadata))?;
        let context_user_settings = context.user_settings_store();
        let context_place_settings = context.place_settings_store();
        if kind == ScriptContextKind::Client {
            let dom = context.dom();
            context.set_styled_value_provider(style::StyledHost::new(&dom));
        }
        let terrain = TerrainEngine::install(context.dom())?;
        let terrain_provider: Rc<RefCell<dyn rbx_script::TerrainProvider>> = terrain.clone();
        context.set_terrain_provider(terrain_provider);
        let anim = anim::install(context.dom(), Rc::clone(&metadata), content.clone());
        context.set_anim_provider(Rc::clone(&anim));
        let audio = Rc::new(RefCell::new(AudioHost::new(
            context.dom(),
            Rc::clone(&metadata),
        )));
        audio
            .borrow_mut()
            .set_server(kind != ScriptContextKind::Client);
        let service: Rc<RefCell<dyn AudioService>> = audio.clone();
        context.set_audio_service(service);
        let context_content = content.as_ref().map(ContextContentService::install);
        if let Some(context_content) = &context_content {
            let service: Rc<RefCell<dyn ContentService>> = context_content.clone();
            context.set_content_service(service);
        }
        if let Some(content) = &content {
            let resolver = assets::sound_resolver(content);
            audio.borrow_mut().set_resolver(resolver);
            audio.borrow_mut().set_probe(assets::sound_probe(content));
        }
        let physics = Rc::new(RefCell::new(PhysicsWorldProvider::new(
            context.dom(),
            Rc::clone(&metadata),
        )));
        physics.borrow_mut().set_terrain(Rc::clone(&terrain));
        if let Some(content) = &content {
            physics.borrow_mut().set_content(Rc::clone(content));
        }
        let effects = Rc::new(RefCell::new(EffectsHost::new(
            context.dom(),
            Rc::clone(&metadata),
            kind,
            content.clone(),
            0,
        )));
        physics.borrow_mut().set_effects(Rc::clone(&effects));
        effects.borrow_mut().set_physics(Rc::downgrade(&physics));
        let effect_service: Rc<RefCell<dyn EffectService>> = effects.clone();
        context.set_effect_service(effect_service);
        let world: Rc<RefCell<dyn WorldQueries>> = physics.clone();
        context.set_world_provider(world);
        let mut characters = CharacterSystem::new(context.dom(), Rc::clone(&physics), kind);
        characters.set_terrain(Rc::clone(&terrain));
        characters.set_content(content.clone());
        let characters = Rc::new(RefCell::new(characters));
        let service: Rc<RefCell<dyn rbx_script::CharacterService>> = characters.clone();
        context.set_character_service(service);
        // Only the authoritative side simulates. In a `Session` the server
        // steps the world and clients receive the replicated poses, so a
        // client host must not run a second simulation of its own.
        if kind != ScriptContextKind::Client {
            let step: Rc<RefCell<dyn PhysicsStep>> = characters.clone();
            context.set_physics_step(step);
        } else {
            let step: Rc<RefCell<dyn PhysicsStep>> =
                Rc::new(RefCell::new(effects::ClientPhysicsStep::new(
                    humanoid::ClientCharacterHook::new(Rc::clone(&characters)),
                    Rc::clone(&physics),
                )));
            context.set_physics_step(step);
        }
        // Every host keeps an input runtime so an embedding host can feed an
        // offline local player; only a client exposes it to scripts.
        let runtime = Rc::new(input::InputRuntime::new(context.dom(), metadata));
        if kind == ScriptContextKind::Client {
            context.set_input_provider(runtime.clone());
            context.set_gui_interaction(runtime.clone());
        }
        let controller = (kind == ScriptContextKind::Client).then(PlayerController::new);
        if kind == ScriptContextKind::Client {
            // The default camera must exist before the first client script
            // line runs; scripts read `workspace.CurrentCamera` immediately.
            camera::ensure_current_camera(context.dom().as_ref()).map_err(EngineError::Dom)?;
        }
        context.set_camera_projection(Rc::new(camera::CameraProjectionHost::new(context.dom())));
        if kind == ScriptContextKind::Client {
            // Until a package font set is installed, the GUI layout uses the
            // deterministic monospace metrics; TextService must measure with
            // the same provider so script text bounds and labels agree.
            context.set_text_measure(Rc::new(gui::MonospaceFontMetrics::default()));
            context.set_text_bounds_provider(Rc::new(gui::TextBoundsHost::new(None)));
        }
        Ok(Self {
            context,
            user_settings: context_user_settings,
            settings_warnings: Vec::new(),
            place_settings: context_place_settings,
            place_settings_warnings: Vec::new(),
            content,
            context_content,
            audio,
            input: Some(runtime),
            characters,
            physics,
            terrain,
            effects,
            anim,
            controller,
            local_player: None,
            services: None,
            output_seen: 0,
            error_seen: 0,
            gui_events: gui_events::GuiEventState::default(),
            core_gui: None,
            core_gui_error: None,
            core_scripts_dir: None,
            core_scripts_source: None,
            core_scripts_origin: rbx_coregui::CoreScriptOrigin::default(),
            locale: "en-us".to_owned(),
            core_localizations: Vec::new(),
            core_scripts_bytecode_cache: None,
            scripted_player_module: false,
            player_scripts_source: None,
            character_scripts: None,
            character_script_characters: std::collections::HashSet::new(),
            player_module: None,
            player_module_error: None,
            native_player_controls: true,
            gui_sync_error: None,
            gui_font: None,
            host_gui_layout: false,
            chat_layout: ChatLayoutState::default(),
            chat_window_opened: false,
            chat_notice_sent: false,
            chat_status_sent: false,
            chat_status_frames: 30,
        })
    }

    /// The physics provider for integration tests.
    pub fn physics(&self) -> Rc<RefCell<PhysicsWorldProvider>> {
        Rc::clone(&self.physics)
    }

    /// The live terrain value for this engine.
    pub fn terrain(&self) -> Rc<RefCell<TerrainEngine>> {
        Rc::clone(&self.terrain)
    }

    /// The persisted user settings shared with script code.
    pub fn user_settings(&self) -> Rc<RefCell<rbx_services::settings::SettingsStore>> {
        Rc::clone(&self.user_settings)
    }

    /// Replaces the settings store and rebuilds the `settings` globals.
    pub fn set_user_settings_store(
        &mut self,
        store: Rc<RefCell<rbx_services::settings::SettingsStore>>,
    ) -> Result<(), EngineError> {
        self.user_settings = Rc::clone(&store);
        self.context.set_user_settings_store(store)?;
        self.sync_user_settings();
        Ok(())
    }

    /// Loads the client settings document and installs it before boot.
    ///
    /// A missing document is a first launch and leaves the defaults in place.
    /// A malformed document produces warnings and defaults, so a broken file
    /// never stops the client.
    pub fn set_user_settings_path(&mut self, path: std::path::PathBuf) -> Result<(), EngineError> {
        let load = rbx_services::settings::SettingsStore::load(path);
        self.settings_warnings = load.warnings;
        self.set_user_settings_store(Rc::new(RefCell::new(load.store)))
    }

    /// The persisted place settings shared with script code.
    pub fn place_settings(&self) -> Rc<RefCell<rbx_services::place_settings::PlaceSettingsStore>> {
        Rc::clone(&self.place_settings)
    }

    /// Replaces the place settings store.
    pub fn set_place_settings_store(
        &mut self,
        store: Rc<RefCell<rbx_services::place_settings::PlaceSettingsStore>>,
    ) {
        self.place_settings = Rc::clone(&store);
        self.context.set_place_settings_store(store);
    }

    /// Loads the place settings document and installs it before boot.
    ///
    /// The document holds one section per place, keyed by the `PlaceId` the
    /// place file carries (`local` for an unsaved or local place), so opening
    /// two places never mixes their settings. A missing document is a first
    /// run; a malformed one produces warnings and empty values.
    pub fn set_place_settings_path(&mut self, path: std::path::PathBuf) -> Result<(), EngineError> {
        let place_id = match self.context.dom().root().get_property("PlaceId") {
            Some(rbx_variant::Variant::Int64(value)) if value > 0 => value,
            Some(rbx_variant::Variant::Int32(value)) if value > 0 => i64::from(value),
            Some(rbx_variant::Variant::Float64(value)) if value > 0.0 => value as i64,
            Some(rbx_variant::Variant::Float32(value)) if value > 0.0 => f64::from(value) as i64,
            _ => 0,
        };
        let place_key = if place_id > 0 {
            format!("place-{place_id}")
        } else {
            "local".to_owned()
        };
        let load = rbx_services::place_settings::PlaceSettingsStore::load(path, place_key);
        self.place_settings_warnings = load.warnings;
        self.set_place_settings_store(Rc::new(RefCell::new(load.store)));
        Ok(())
    }

    /// Recoverable problems reading the place settings document at startup.
    pub fn place_settings_warnings(&self) -> &[String] {
        &self.place_settings_warnings
    }

    /// Recoverable problems reading the settings document at startup.
    pub fn settings_warnings(&self) -> &[String] {
        &self.settings_warnings
    }

    /// Whether the settings request a fullscreen window.
    pub fn fullscreen(&self) -> bool {
        self.user_settings
            .borrow()
            .get_bool("Fullscreen")
            .unwrap_or(false)
    }

    /// The master volume the audio mixer applies, in `0..=1`.
    ///
    /// Only a client owns the device output; a server engine renders its mixer
    /// for inspection at unity gain.
    pub fn master_volume(&self) -> f32 {
        if self.context.kind() != ScriptContextKind::Client {
            return 1.0;
        }
        self.user_settings
            .borrow()
            .get_float("MasterVolume")
            .unwrap_or(1.0)
    }

    /// The render quality level the renderer uses, `0` for automatic.
    pub fn render_quality(&self) -> u8 {
        self.user_settings.borrow().rendering_quality().clamp(0, 21) as u8
    }

    /// Applies the audio and native-controller settings for this frame.
    fn sync_user_settings(&mut self) {
        let (
            master_volume,
            mouse_sensitivity,
            camera_inverted,
            control_mode,
            rotation_type,
            camera_mode,
            movement_mode,
        ) = {
            let settings = self.user_settings.borrow();
            (
                if self.context.kind() == ScriptContextKind::Client {
                    settings.get_float("MasterVolume").unwrap_or(1.0)
                } else {
                    1.0
                },
                settings.get_float("MouseSensitivity").unwrap_or(1.0),
                settings.get_bool("CameraYInverted").unwrap_or(false),
                settings.get_int("ControlMode").unwrap_or(1) as u32,
                settings.get_int("RotationType").unwrap_or(0) as u32,
                settings.get_int("ComputerCameraMovementMode").unwrap_or(0) as u32,
                settings.get_int("ComputerMovementMode").unwrap_or(0) as u32,
            )
        };
        self.audio.borrow_mut().set_master_volume(master_volume);
        if let Some(controller) = self.controller.as_mut() {
            controller.set_user_settings(
                mouse_sensitivity,
                camera_inverted,
                control_mode,
                rotation_type,
                camera_mode,
                movement_mode,
            );
        }
    }

    /// The engine's effects state and script methods.
    pub fn effects(&self) -> Rc<RefCell<EffectsHost>> {
        Rc::clone(&self.effects)
    }

    /// Installs the local server data-service backends.
    ///
    /// The engine must be a server or plugin context in practice; a client
    /// host exposes the same service objects but their server-only methods
    /// raise the documented errors. Installing twice replaces the runtime and
    /// keeps the older backends alive only through script-owned state.
    pub fn install_services(&mut self, services: ServicesHost) {
        self.context.set_service_runtime(services.runtime());
        self.services = Some(services);
    }

    /// Shares one badge store with this context.
    pub fn set_badge_store(
        &mut self,
        store: Option<std::rc::Rc<std::cell::RefCell<rbx_script::BadgeStore>>>,
    ) {
        self.context.set_badge_store(store);
    }

    /// The installed local service backends.
    pub fn services(&self) -> Option<&ServicesHost> {
        self.services.as_ref()
    }

    /// Mutable access to the installed service backends.
    pub fn services_mut(&mut self) -> Option<&mut ServicesHost> {
        self.services.as_mut()
    }

    /// Runs the `BindToClose` and shutdown sequence with a close reason.
    pub fn shutdown(&mut self, reason: u32) {
        self.context.shutdown(reason);
    }

    /// The context kind this engine runs.
    pub fn kind(&self) -> ScriptContextKind {
        self.context.kind()
    }

    /// The `DataModel` root.
    pub fn data_model(&self) -> rbx_dom::Instance {
        self.context.data_model()
    }

    /// The simulated clock in seconds.
    pub fn time(&self) -> f64 {
        self.context.time()
    }

    /// Immutable access to the underlying script context.
    pub fn context(&self) -> &ScriptContext {
        &self.context
    }

    /// The installed content backend, when the engine has one.
    pub fn content(&self) -> Option<&SharedContentHost> {
        self.content.as_ref()
    }

    /// Non-fatal manifest warnings, for the command line's `--verbose` mode.
    pub fn content_warnings(&self) -> Vec<String> {
        self.content
            .as_ref()
            .map(|content| content.borrow().warnings().to_vec())
            .unwrap_or_default()
    }

    /// Builds the immutable render snapshot with the engine's content and
    /// live terrain meshes.
    pub fn build_snapshot(
        &mut self,
        settings: &SceneSettings,
    ) -> Option<rbx_render::RenderSnapshot> {
        self.build_frame_input(settings).build()
    }

    /// Builds the frame input with the engine's content and live terrain
    /// meshes.
    pub fn build_frame_input(&mut self, settings: &SceneSettings) -> rbx_render::FrameInput {
        let dom = self.context.dom();
        let mut resolved = *settings;
        resolved.quality = rbx_render::QualityLevel(self.render_quality());
        let terrain = Rc::clone(&self.terrain);
        let mut terrain = terrain.borrow_mut();
        let effects = self.effects.borrow();
        scene::build_frame_input_with_content_terrain_effects(
            &dom,
            &resolved,
            self.content.as_ref(),
            Some(&mut terrain),
            Some(&effects.render_data()),
        )
    }

    /// Mutable access to the underlying script context.
    ///
    /// Later host-side systems (input, replication, rendering) use this to
    /// drive the same VM.
    pub fn context_mut(&mut self) -> &mut ScriptContext {
        &mut self.context
    }

    /// Runs the initial resumption point: one start job per eligible script in
    /// preorder, then the deferred and runnable work that follows.
    pub fn boot(&mut self) {
        self.boot_profiled(None);
    }

    /// Runs the initial resumption point, filling optional phase timings.
    pub fn boot_profiled(&mut self, mut phases: Option<&mut EngineBootPhases>) {
        let start = phases.as_ref().map(|_| std::time::Instant::now());
        self.install_player_module();
        self.ensure_character_scripts();
        if let (Some(phases), Some(start)) = (phases.as_deref_mut(), start) {
            phases.player_module += start.elapsed();
        }
        let start = phases.as_ref().map(|_| std::time::Instant::now());
        self.context.set_locale(&self.locale);
        if !self.core_localizations.is_empty() {
            let tables = std::mem::take(&mut self.core_localizations);
            if let Err(error) = self.context.install_core_localizations(tables) {
                eprintln!("warning: core localization tables: {error}");
            }
        }
        if let (Some(phases), Some(start)) = (phases.as_deref_mut(), start) {
            phases.localizations += start.elapsed();
        }
        let start = phases.as_ref().map(|_| std::time::Instant::now());
        if self.context.kind() == ScriptContextKind::Client
            && self.core_gui.is_none()
            && self.core_gui_error.is_none()
        {
            let config = match (&self.core_scripts_source, &self.core_scripts_dir) {
                (Some(root), _) => rbx_coregui::CoreScriptConfig::from_source_root(root.clone())
                    .with_origin(self.core_scripts_origin)
                    .with_bytecode_cache(self.core_scripts_bytecode_cache.clone()),
                (None, Some(directory)) => {
                    rbx_coregui::CoreScriptConfig::from_directory(directory.clone())
                }
                (None, None) => rbx_coregui::CoreScriptConfig::embedded(),
            };
            let mut install_timings = rbx_coregui::CoreInstallTimings::default();
            let profiled = if phases.is_some() {
                Some(&mut install_timings)
            } else {
                None
            };
            match rbx_coregui::install_profiled(&mut self.context, &config, profiled) {
                Ok(core) => self.core_gui = Some(core),
                Err(error) => self.core_gui_error = Some(error),
            }
            if let Some(phases) = phases.as_deref_mut() {
                phases.core_source_load += install_timings.source_load;
                phases.core_tree_install += install_timings.tree_install;
            }
        }
        if let (Some(phases), Some(start)) = (phases.as_deref_mut(), start) {
            phases.core_scripts += start.elapsed();
        }
        let start = phases.as_ref().map(|_| std::time::Instant::now());
        self.context.boot();
        if let (Some(phases), Some(start)) = (phases, start) {
            phases.scripts += start.elapsed();
        }
    }

    /// Installs Roblox's `UniversalApp` patch as this client's core UI.
    ///
    /// The patch is parsed and translated by the caller with
    /// [`rbx_coregui::app::load`]; installation creates `CoreGui.RobloxGui`,
    /// `CorePackages` and the engine-held `CoreScripts` registry, and queues
    /// `LuaAppStarterScript` for the next [`Self::boot`]. An installed app
    /// patch replaces the normal core-script selection for this host.
    pub fn install_app_core_gui(
        &mut self,
        patch: &rbx_coregui::app::AppPatch,
    ) -> Result<(), EngineError> {
        let core = rbx_coregui::app::install(&mut self.context, patch)?;
        self.core_gui = Some(core);
        Ok(())
    }

    /// Replaces the core script set for the next boot.
    ///
    /// `None` restores the embedded original modules. The directory is read
    /// when [`Self::boot`] installs the core UI; a client that has already
    /// booted keeps the set it started with.
    pub fn set_core_scripts_dir(&mut self, directory: Option<std::path::PathBuf>) {
        self.core_scripts_dir = directory;
        self.core_scripts_source = None;
    }

    /// Runs Roblox's own Studio source packages from `root` for the next boot.
    ///
    /// `None` restores the fallback selection. The source wins over
    /// [`Self::set_core_scripts_dir`].
    pub fn set_core_scripts_source(&mut self, root: Option<std::path::PathBuf>) {
        self.core_scripts_source = root;
    }

    /// Chooses where the modules the Studio package omits come from.
    ///
    /// [`rbx_coregui::CoreScriptOrigin::Auto`] is the default and uses the
    /// compiled `InExperience` patch when the version cache has it.
    pub fn set_core_scripts_origin(&mut self, origin: rbx_coregui::CoreScriptOrigin) {
        self.core_scripts_origin = origin;
    }

    /// Sets the client locale used by `LocalizationService` and the core UI.
    ///
    /// The default is `en-us`. Locale identifiers are normalized to lowercase
    /// with hyphens by the script host.
    pub fn set_locale(&mut self, locale: impl Into<String>) {
        self.locale = locale.into();
    }

    /// Installs the core localization tables under `LocalizationService` at
    /// the next [`Self::boot`].
    pub fn set_core_localizations(
        &mut self,
        tables: Vec<rbx_services::localization::LocalizationTableData>,
    ) {
        self.core_localizations = tables;
    }

    /// Chooses where translated compiled modules are cached for the next boot.
    ///
    /// `None` translates the compiled patch on every boot. The directory is
    /// normally `<version-root>/cache/bytecode` under the content cache root.
    pub fn set_core_scripts_bytecode_cache(&mut self, directory: Option<std::path::PathBuf>) {
        self.core_scripts_bytecode_cache = directory;
    }

    /// Requests the Luau default player scripts for this client boot.
    ///
    /// A windowed host sets this before [`Self::boot`]. When the client has a
    /// local player and `StarterPlayer.CreateDefaultPlayerModule` is not
    /// `false`, the boot creates `PlayerScripts.PlayerModule` and
    /// `PlayerScripts.PlayerScriptsLoader` and hands control to the Luau
    /// controllers; the native controller's animation loop keeps running but
    /// its camera and movement mapping stop. A client with the pair already
    /// in `PlayerScripts` disables the native controller even without this
    /// request, so the starter-template path works too.
    ///
    /// Headless hosts leave it `false` and keep the native controller.
    pub fn set_scripted_player_module(&mut self, enabled: bool) {
        self.scripted_player_module = enabled;
    }

    /// Supplies Roblox's default player scripts for this client boot.
    ///
    /// The tree comes from [`rbx_coregui::player_scripts::load`] over the
    /// Studio `PlayerScripts` source package. When set, the boot installs this
    /// tree instead of the embedded rustblox pair. A client with the pair
    /// already in `PlayerScripts` still marks it as its default player scripts.
    pub fn set_player_scripts_source(
        &mut self,
        source: Option<rbx_coregui::player_scripts::PlayerScriptsSource>,
    ) {
        self.player_scripts_source = source.map(Rc::new);
    }

    /// The Roblox default player scripts supplied to this boot, if any.
    pub fn player_scripts_source(
        &self,
    ) -> Option<&rbx_coregui::player_scripts::PlayerScriptsSource> {
        self.player_scripts_source.as_deref()
    }

    /// Supplies the default `Animate`/`Health` models for new characters.
    ///
    /// The server inserts them on spawn when the place's
    /// `StarterCharacterScripts` does not provide a script of the same name.
    pub fn set_character_scripts(
        &mut self,
        source: Option<character_scripts::CharacterScriptsSource>,
    ) {
        self.characters
            .borrow_mut()
            .set_character_scripts(source.clone());
        self.character_scripts = source.map(Rc::new);
    }

    /// The default character scripts supplied to this host, if any.
    pub fn character_scripts(&self) -> Option<&character_scripts::CharacterScriptsSource> {
        self.character_scripts.as_deref()
    }

    /// Whether a scripted `PlayerModule` was requested for this boot.
    pub fn scripted_player_module(&self) -> bool {
        self.scripted_player_module
    }

    /// Whether the client boot installed or found the `PlayerModule` pair.
    pub fn player_module_installed(&self) -> bool {
        self.player_module.is_some()
    }

    /// The `PlayerModule` ModuleScript the boot installed or found.
    pub fn player_module_script(&self) -> Option<&Instance> {
        self.player_module.as_ref().map(|install| &install.module)
    }

    /// The `PlayerScriptsLoader` LocalScript the boot installed or found.
    pub fn player_scripts_loader(&self) -> Option<&Instance> {
        self.player_module
            .as_ref()
            .and_then(|install| install.loader.as_ref())
    }

    /// Whether the boot created the script pair rather than finding a copy
    /// placed by the starter-script template or the place.
    pub fn player_module_created(&self) -> bool {
        self.player_module
            .as_ref()
            .is_some_and(|install| install.created)
    }

    /// The installation failure, when the pair could not be created.
    ///
    /// A failed installation leaves the native controller in charge.
    pub fn player_module_error(&self) -> Option<&EngineError> {
        self.player_module_error.as_ref()
    }

    /// Whether the native camera, movement and jump mapping still runs.
    ///
    /// It is `false` while a scripted `PlayerModule` owns the client; the
    /// procedural animator is not part of this flag.
    pub fn native_player_controls_active(&self) -> bool {
        self.native_player_controls
    }

    /// Installs the scripted player module or finds the pair a template copy
    /// placed in `PlayerScripts`.
    fn install_player_module(&mut self) {
        if self.context.kind() != ScriptContextKind::Client
            || self.player_module.is_some()
            || self.player_module_error.is_some()
        {
            return;
        }
        let dom = self.context.dom();
        let local_player = self.local_player.or_else(|| self.context.local_player());
        let source = self.player_scripts_source.clone();
        match player_module::install_client(
            &dom,
            local_player,
            self.scripted_player_module,
            source.as_deref(),
        ) {
            Ok(Some(install)) => {
                self.player_module = Some(install);
                self.native_player_controls = false;
                // The default player scripts run with core-script privilege:
                // the controller registers camera/movement modes and binds
                // actions above the public priority band.
                if let Some(player) = local_player.and_then(|referent| dom.instance(referent))
                    && let Some(container) = player.find_first_child_of_class("PlayerScripts")
                {
                    for script in player_module::core_scripts(&container) {
                        self.context.mark_core_script(&script);
                    }
                }
            }
            Ok(None) => {}
            Err(error) => self.player_module_error = Some(error),
        }
    }

    /// Points the current camera at the local character's Humanoid.
    ///
    /// The official client claims the camera when the local character is
    /// assigned, before the default camera controller reads
    /// `Camera.CameraSubject`. The native controller does this itself; this
    /// path covers a scripted `PlayerModule`, which only consumes the subject.
    fn ensure_camera_subject(&self) {
        if self.context.kind() != ScriptContextKind::Client {
            return;
        }
        let dom = self.context.dom();
        let local_player = self.local_player.or_else(|| self.context.local_player());
        let Some(player) = local_player.and_then(|referent| dom.instance(referent)) else {
            return;
        };
        let Some(Variant::Ref(Some(character))) = player.get_property("Character") else {
            return;
        };
        let Some(character) = dom.instance(character) else {
            return;
        };
        let Some(humanoid) = character.find_first_child_of_class("Humanoid") else {
            return;
        };
        let Some(workspace) = dom.root().find_service("Workspace").ok().flatten() else {
            return;
        };
        let Some(Variant::Ref(Some(camera_referent))) = workspace.get_property("CurrentCamera")
        else {
            return;
        };
        let Some(camera) = dom.instance(camera_referent) else {
            return;
        };
        let current = match camera.get_property("CameraSubject") {
            Some(Variant::Ref(value)) => value,
            _ => None,
        };
        let stale = current.is_none_or(|referent| dom.instance(referent).is_none());
        if stale {
            dom.without_event_observer(|| {
                let _ =
                    camera.load_property("CameraSubject", Variant::Ref(Some(humanoid.referent())));
            });
        }
    }

    /// Ensures every player character carries the client-side default
    /// character scripts.
    ///
    /// `Animate` and the place's `StarterCharacterScripts` `LocalScript`s are
    /// client-only: the server-side copies do not replicate. Each client
    /// inserts them into every player character, local and remote, so all
    /// characters animate. Running this per frame is cheap and picks up a
    /// character that spawns after boot.
    fn ensure_character_scripts(&mut self) {
        if self.context.kind() != ScriptContextKind::Client {
            return;
        }
        let source = self.character_scripts.clone();
        let dom = self.context.dom();
        let Ok(Some(players)) = dom.root().find_service("Players") else {
            return;
        };
        let starter_player = dom.root().find_service("StarterPlayer").ok().flatten();
        let mut characters = Vec::new();
        for player in players.children() {
            if !player.is_a("Player") {
                continue;
            }
            if let Some(Variant::Ref(Some(referent))) = player.get_property("Character")
                && let Some(character) = dom.instance(referent)
            {
                characters.push(character);
            }
        }
        for character in characters {
            if !self
                .character_script_characters
                .insert(character.referent())
            {
                continue;
            }
            let Some(humanoid) = character.find_first_child_of_class("Humanoid") else {
                continue;
            };
            let rig_type = match humanoid.get_property("RigType") {
                Some(Variant::Enum(value)) => value.0,
                Some(Variant::Int32(value)) if value >= 0 => value as u32,
                _ => 0,
            };
            let mut inserted = Vec::new();
            if let Some(source) = source.as_deref() {
                let _ = character_scripts::copy_starter_character_scripts(
                    &dom,
                    &character,
                    starter_player.as_ref(),
                    true,
                );
                inserted = source.install_starter_local_scripts(&dom, &character);
                if let Some(animate) = source.install_animate(&dom, &character, rig_type) {
                    inserted.push(animate);
                }
            }
            for script in inserted {
                self.context.start_script(&script);
            }
            // A character that arrives after boot may already carry the
            // replicated `LocalScript`s; start any that have no thread yet.
            for descendant in character.descendants() {
                if descendant.is_a("LocalScript") && !self.context.script_started(&descendant) {
                    self.context.start_script(&descendant);
                }
            }
        }
    }

    /// The installed core UI, when this client booted it.
    pub fn core_gui(&self) -> Option<&rbx_coregui::CoreGui> {
        self.core_gui.as_ref()
    }

    /// The installation error, when the client could not boot its core UI.
    pub fn core_gui_error(&self) -> Option<&rbx_coregui::CoreGuiError> {
        self.core_gui_error.as_ref()
    }

    /// Warnings produced while loading the core script set.
    pub fn core_gui_warnings(&self) -> &[String] {
        self.core_gui.as_ref().map_or(&[], |core| core.warnings())
    }

    /// The top-left GUI inset reported by the running topbar.
    ///
    /// A context without an installed core UI reports zero.
    pub fn gui_inset(&self) -> rbx_math::Vector2 {
        self.core_gui
            .as_ref()
            .map_or(rbx_math::Vector2::ZERO, |core| core.gui_inset())
    }

    /// Whether the escape menu asked the host to leave.
    pub fn core_gui_leave_requested(&self) -> bool {
        self.core_attribute_is_true("RustbloxLeave")
    }

    /// Whether the escape menu's settings page muted the engine.
    pub fn core_gui_muted(&self) -> bool {
        self.core_attribute_is_true("RustbloxMuted")
    }

    fn core_attribute_is_true(&self, name: &str) -> bool {
        self.core_gui
            .as_ref()
            .and_then(|core| core.attribute(name))
            .is_some_and(|value| matches!(value, Variant::Bool(true)))
    }

    /// Advances simulated time by `seconds` and runs one scheduler frame.
    ///
    /// Negative and non-finite deltas are treated as zero by the host.
    pub fn advance(&mut self, seconds: f64) {
        self.advance_profiled(seconds, None);
    }

    /// Advances simulated time by `seconds` and runs one scheduler frame,
    /// filling the optional phase timings.
    ///
    /// Profiling only reads clocks when `phases` is `Some`; an unprofiled
    /// frame pays one option check per phase.
    pub fn advance_profiled(&mut self, seconds: f64, mut phases: Option<&mut EngineFramePhases>) {
        self.ensure_character_scripts();
        // The pinned desktop client keeps the translation first-run notice in
        // the chat log as a system message; the floating bubble is disabled
        // and the log itself stays closed until the input is first focused.
        if self.context.kind() == ScriptContextKind::Client && !self.chat_notice_sent {
            self.chat_notice_sent = self.context.display_system_message(
                "RBXSystem",
                "Chat translation is on — messages you send and receive will be translated.",
            );
        }
        let total_start = phases.as_ref().map(|_| std::time::Instant::now());
        time_into(phases.as_deref_mut().map(|p| &mut p.content), || {
            if let Some(content) = &self.content {
                self.context.run_content_phase();
                let ready = self
                    .context_content
                    .as_ref()
                    .map(|service| service.borrow_mut().take_ready_keys())
                    .unwrap_or_default();
                if !ready.is_empty() {
                    self.audio.borrow_mut().on_assets_ready(&ready);
                    let dom = self.context.dom();
                    content.borrow_mut().sync_image_consumers(&dom);
                    // Resolved assets change collision meshes, effect textures
                    // and sound data without a tree write, so the mirrors must
                    // walk again even though the tree's tags did not move.
                    self.audio.borrow_mut().invalidate_sync();
                    self.effects.borrow_mut().invalidate_sync();
                    self.physics.borrow_mut().invalidate_sync();
                }
            }
        });
        self.physics.borrow_mut().set_frame_delta(seconds);
        let scheduler_start = phases.as_ref().map(|_| std::time::Instant::now());
        self.context
            .advance_profiled(seconds, phases.as_deref_mut().map(|p| &mut p.script));
        if self.context.kind() == ScriptContextKind::Client {
            // Badge awards made by the server context are delivered on the
            // client's next frame, exactly where a replicated event would
            // land: after script resumptions and before the frame's UI sync.
            let _ = self.context.fire_badge_awards();
        }
        if let (Some(phases), Some(start)) = (phases.as_deref_mut(), scheduler_start) {
            phases.scheduler += start.elapsed();
        }
        // CoreScripts write settings during the frame; apply them before the
        // controller, GUI and render snapshot read the values.
        self.sync_user_settings();
        if self.context.kind() == ScriptContextKind::Client && !self.chat_status_sent {
            if self.chat_status_frames > 0 {
                self.chat_status_frames -= 1;
            } else if let Some(player) = self
                .context
                .local_player()
                .and_then(|player| self.context.dom().instance(player))
            {
                let _ = self.context.set_property(
                    &player,
                    "ChatAvailabilityStatus",
                    rbx_variant::Variant::String("Enabled".to_owned()),
                );
                self.chat_status_sent = true;
            }
        }
        // Row 13: after the PreRender drain and before the render snapshot.
        if self.context.kind() == ScriptContextKind::Client {
            time_into(phases.as_deref_mut().map(|p| &mut p.effects), || {
                self.effects.borrow_mut().step_frame(seconds);
            });
        }
        time_into(phases.as_deref_mut().map(|p| &mut p.gui_events), || {
            self.dispatch_gui_events();
        });
        time_into(phases.as_deref_mut().map(|p| &mut p.characters), || {
            let actions = self.characters.borrow_mut().take_finish_actions();
            self.apply_character_finish(actions);
            self.ensure_camera_subject();
        });
        time_into(phases.as_deref_mut().map(|p| &mut p.controller), || {
            self.update_player_controller(seconds);
        });
        if self.context.kind() == ScriptContextKind::Client {
            let result =
                self.sync_gui_computed_properties_profiled(phases.as_deref_mut().map(|p| {
                    GuiSyncPhases {
                        total: &mut p.gui_sync,
                        style: &mut p.gui_style,
                        map: &mut p.gui_map,
                        layout: &mut p.gui_layout,
                        write: &mut p.gui_write,
                    }
                }));
            self.gui_sync_error = result.err().map(|error| error.to_string());
            self.sync_text_chat_layout();
        }
        if let (Some(phases), Some(start)) = (phases, total_start) {
            phases.total += start.elapsed();
        }
    }

    /// Writes the engine-owned `ChatWindowConfiguration` rectangle.
    ///
    /// The chat UI reads `AbsolutePosition`/`AbsoluteSize` from the
    /// configuration object; the documented `WidthScale`/`HeightScale` and
    /// alignments define the window inside the viewport. The desktop anchor
    /// is the bottom-left: the compact input bar sits above the health bar
    /// and hotbar, and the log window is directly above the bar. The UI also
    /// writes its measured rect back, so the engine reasserts its rect when
    /// a script has replaced it.
    fn sync_text_chat_layout(&mut self) {
        let Some(input) = &self.input else {
            return;
        };
        let viewport = input.client_size();
        if !(viewport.x.is_finite() && viewport.y.is_finite())
            || viewport.x <= 1.0
            || viewport.y <= 1.0
        {
            return;
        }
        let dom = self.context.dom();
        let Ok(Some(service)) = dom.root().find_service("TextChatService") else {
            return;
        };
        let children = service.children();
        let config = match self.chat_layout.window {
            Some(reference) => dom.instance(reference),
            None => None,
        }
        .or_else(|| {
            children
                .iter()
                .find(|child| child.class_name() == "ChatWindowConfiguration")
                .cloned()
        });
        let input_config = match self.chat_layout.input {
            Some(reference) => dom.instance(reference),
            None => None,
        }
        .or_else(|| {
            children
                .iter()
                .find(|child| child.class_name() == "ChatInputBarConfiguration")
                .cloned()
        });
        let Some(config) = config else {
            self.chat_layout = ChatLayoutState::default();
            return;
        };
        self.chat_layout.window = Some(config.referent());
        self.chat_layout.input = input_config.as_ref().map(Instance::referent);
        // The log mounts closed: until the chat input first takes focus only
        // the compact input bar is on screen. The flag is sticky so the UI's
        // own close timer and Escape handling own the window afterwards.
        let focused = matches!(
            input_config
                .as_ref()
                .and_then(|input| input.get_property("IsFocused")),
            Some(rbx_variant::Variant::Bool(true))
        );
        if focused {
            self.chat_window_opened = true;
        }
        let window_enabled = matches!(
            config.get_property("Enabled"),
            Some(rbx_variant::Variant::Bool(true))
        );
        if !self.chat_window_opened {
            if window_enabled {
                let _ = config.load_property("Enabled", rbx_variant::Variant::Bool(false));
            }
        } else if !window_enabled {
            let _ = config.load_property("Enabled", rbx_variant::Variant::Bool(true));
        }
        let width_scale = float_property(&config, "WidthScale", 1.0).clamp(0.5, 2.0);
        let height_scale = float_property(&config, "HeightScale", 1.0).clamp(0.5, 2.0);
        let horizontal = enum_property(&config, "HorizontalAlignment", 1);
        let inset = input.gui_inset();
        let padding = 16.0;
        let width = (400.0 * width_scale)
            .min(viewport.x - padding * 2.0)
            .max(1.0);
        let x = match horizontal {
            2 => viewport.x - width - padding,
            0 => (viewport.x - width) * 0.5,
            _ => padding,
        };
        // The compact input bar sits above the health bar and the hotbar:
        // the health bar's bottom edge is 88 px above the client bottom and
        // 22 px high, and the chat sits one 8 px gap above it
        // (`docs/spec/coregui.md` section 7.4). The log window is directly
        // above the bar, so both stay clear of the topbar.
        const CHAT_BOTTOM: f32 = 118.0;
        const BAR_HEIGHT: f32 = 33.0;
        let bar_bottom = viewport.y - CHAT_BOTTOM;
        let bar_y = (bar_bottom - BAR_HEIGHT).max(inset.y);
        let bar_position = rbx_math::Vector2::new(x, bar_y);
        let bar_size = rbx_math::Vector2::new(width, BAR_HEIGHT);
        let available = (bar_y - 4.0 - (inset.y + 8.0)).max(1.0);
        let height = (300.0 * height_scale).min(available).max(1.0);
        let position = rbx_math::Vector2::new(x, bar_y - 4.0 - height);
        let size = rbx_math::Vector2::new(width, height);
        // The chat UI writes its measured rect back to the configuration;
        // the engine's rect is authoritative, so reassert it when a script
        // has replaced it.
        if config.get_property("AbsolutePosition") != Some(rbx_variant::Variant::Vector2(position))
        {
            let _ =
                config.load_property("AbsolutePosition", rbx_variant::Variant::Vector2(position));
        }
        if config.get_property("AbsoluteSize") != Some(rbx_variant::Variant::Vector2(size)) {
            let _ = config.load_property("AbsoluteSize", rbx_variant::Variant::Vector2(size));
        }
        if let Some(input_config) = &input_config {
            if input_config.get_property("AbsolutePosition")
                != Some(rbx_variant::Variant::Vector2(bar_position))
            {
                let _ = input_config.load_property(
                    "AbsolutePosition",
                    rbx_variant::Variant::Vector2(bar_position),
                );
            }
            if input_config.get_property("AbsoluteSize")
                != Some(rbx_variant::Variant::Vector2(bar_size))
            {
                let _ = input_config
                    .load_property("AbsoluteSize", rbx_variant::Variant::Vector2(bar_size));
            }
        }
    }

    /// Declares that the host owns the GUI layout.
    ///
    /// A frame driver that lays the tree out and installs its own hit tester
    /// calls this before advancing, including on the first frame. The
    /// engine-side computed-property sync then skips its own map and layout:
    /// the host's layout writes the same `Absolute*` values later in the
    /// frame, before any script can read them.
    pub fn set_host_gui_layout(&mut self) {
        self.host_gui_layout = true;
    }

    /// Installs package-backed font metrics and glyphs for the GUI.
    ///
    /// A windowed host calls this before the first frame so `TextBounds` and
    /// the rendered glyphs share one face registry. Headless hosts leave it
    /// unset and keep the deterministic monospace metrics.
    pub fn install_package_fonts(&mut self) -> bool {
        if self.gui_font.is_some() {
            return true;
        }
        let Some(content) = &self.content else {
            return false;
        };
        let fonts = Rc::new(PackageFonts::new(Rc::clone(content)));
        self.gui_font = Some(Rc::clone(&fonts));
        let measure: Rc<dyn rbx_script::TextMeasure> = fonts.clone();
        self.context.set_text_measure(measure);
        self.context
            .set_text_bounds_provider(Rc::new(gui::TextBoundsHost::new(Some(fonts))));
        true
    }

    /// The installed package font set, when the host requested one.
    pub fn gui_font(&self) -> Option<Rc<PackageFonts>> {
        self.gui_font.clone()
    }

    /// Lays out the player GUI and writes the computed `Absolute*` properties
    /// back to the tree with the frame driver's deterministic font metrics.
    ///
    /// A windowed host installs its own system-font layout and hit tester, so
    /// this fallback reports zero writes there. Otherwise every client frame
    /// refreshes `AbsolutePosition`, `AbsoluteSize`, `AbsoluteRotation`,
    /// `TextBounds` and `AbsoluteCanvasSize`, which is what scripts read on
    /// the next frame. Returns the number of property writes performed.
    pub fn sync_gui_computed_properties(&mut self) -> Result<usize, EngineError> {
        self.sync_gui_computed_properties_profiled(None)
    }

    /// [`Self::sync_gui_computed_properties`] with optional sub-phase timings.
    fn sync_gui_computed_properties_profiled(
        &mut self,
        phases: Option<GuiSyncPhases<'_>>,
    ) -> Result<usize, EngineError> {
        let Some(input) = &self.input else {
            return Ok(0);
        };
        if input.has_gui_override() || self.host_gui_layout {
            return Ok(0);
        }
        let Some(phases) = phases else {
            return self.sync_gui_computed_properties_unprofiled();
        };
        let start = std::time::Instant::now();
        let viewport = rbx_gui::Viewport::desktop(input.client_size(), input.gui_inset());
        let dom = self.context.dom();
        let mut scene_phases = crate::engine::gui::GuiScenePhases::default();
        let scene = GuiScene::from_dom_profiled(&dom, viewport.size, Some(&mut scene_phases));
        *phases.style += scene_phases.style;
        *phases.map += scene_phases.map;
        let layout_start = std::time::Instant::now();
        let layout = match &self.gui_font {
            Some(font) => scene.layout(&viewport, font.as_ref()),
            None => {
                let fallback = MonospaceFontMetrics::default();
                scene.layout(&viewport, &fallback)
            }
        };
        *phases.layout += layout_start.elapsed();
        let write_start = std::time::Instant::now();
        let mut written = scene
            .sync_absolute_properties(&layout)
            .map_err(EngineError::Dom)?;
        scene
            .sync_layer_properties(&viewport, &layout, &mut written)
            .map_err(EngineError::Dom)?;
        *phases.write += write_start.elapsed();
        *phases.total += start.elapsed();
        Ok(written)
    }

    /// The unprofiled computed-property sync.
    fn sync_gui_computed_properties_unprofiled(&mut self) -> Result<usize, EngineError> {
        let Some(input) = &self.input else {
            return Ok(0);
        };
        if input.has_gui_override() || self.host_gui_layout {
            return Ok(0);
        }
        let viewport = rbx_gui::Viewport::desktop(input.client_size(), input.gui_inset());
        let dom = self.context.dom();
        let scene = GuiScene::from_dom_profiled(&dom, viewport.size, None);
        let layout = match &self.gui_font {
            Some(font) => scene.layout(&viewport, font.as_ref()),
            None => {
                let fallback = MonospaceFontMetrics::default();
                scene.layout(&viewport, &fallback)
            }
        };
        let mut written = scene
            .sync_absolute_properties(&layout)
            .map_err(EngineError::Dom)?;
        scene
            .sync_layer_properties(&viewport, &layout, &mut written)
            .map_err(EngineError::Dom)?;
        Ok(written)
    }

    /// The last GUI computed-property sync failure, if any.
    pub fn gui_sync_error(&self) -> Option<&str> {
        self.gui_sync_error.as_deref()
    }

    /// Runs the native default camera, controls and procedural animation at
    /// the render-step point of the frame.
    fn update_player_controller(&mut self, seconds: f64) {
        if self.controller.is_none() {
            return;
        }
        let dt = if seconds.is_finite() && seconds > 0.0 {
            seconds
        } else {
            0.0
        };
        if !self.native_player_controls {
            // A scripted PlayerModule owns the camera and the movement
            // mapping. It raycasts against the physics mirror from
            // `RenderStepped`, so the replica must be reconciled here. The
            // procedural animator is not part of the default PlayerModule, so
            // it keeps running.
            self.physics.borrow_mut().sync_tree();
            let dom = self.context.dom();
            let time = self.context.time();
            if let Some(controller) = self.controller.as_mut() {
                controller.update_animation(&dom, &self.characters, &self.anim, time, dt);
            }
            return;
        }
        let dom = self.context.dom();
        let time = self.context.time();
        let local_player = self.local_player.or_else(|| self.context.local_player());
        let input = match &self.input {
            Some(input) => Rc::clone(input),
            None => return,
        };
        if self.context.kind() != ScriptContextKind::Client {
            input.dispatch_controls(time as f32 * 1000.0);
        }
        let Some(controller) = self.controller.as_mut() else {
            return;
        };
        let frame = controls::ControllerFrame {
            dom: &dom,
            physics: &self.physics,
            characters: &self.characters,
            anim: &self.anim,
            input: &input,
            local_player,
            time,
            dt,
        };
        controller.update(frame);
    }

    /// The character controller driving this host.
    pub fn characters(&self) -> Rc<RefCell<CharacterSystem>> {
        Rc::clone(&self.characters)
    }

    /// Nominates the host's local player and installs the native default
    /// controller.
    ///
    /// A client resolves its local player from the network service
    /// automatically; an embedding host running an offline world may nominate
    /// one explicitly. The camera, controls and procedural animation only run
    /// while a local player is present.
    /// Installs the avatar fetcher used for spawning players and the
    /// `Players` avatar methods.
    pub fn set_avatar_host(&mut self, host: AvatarHost) {
        self.characters.borrow_mut().set_avatar_host(host);
    }

    pub fn set_local_player(&mut self, player: Option<Ref>) {
        self.local_player = player;
        if player.is_some() && self.controller.is_none() {
            self.controller = Some(PlayerController::new());
        }
    }

    /// The native default player controller, when this host has one.
    pub fn player_controller(&self) -> Option<&PlayerController> {
        self.controller.as_ref()
    }

    /// Mutable access to the native default player controller.
    pub fn player_controller_mut(&mut self) -> Option<&mut PlayerController> {
        self.controller.as_mut()
    }

    fn apply_character_finish(&self, actions: humanoid::FinishActions) {
        let workspace = { self.characters.borrow().workspace_for_finish() };
        for referent in actions.parents {
            let instance = { self.characters.borrow().instance(referent) };
            if let Some(instance) = instance
                && instance.parent().is_none()
                && let Some(workspace) = &workspace
            {
                let _ = instance.set_parent(Some(workspace));
            }
        }
        for (player, character) in actions.character_links {
            self.characters
                .borrow()
                .reassert_character_link(player, character);
        }
        for referent in actions.breaks {
            let instance = { self.characters.borrow().instance(referent) };
            if let Some(instance) = instance {
                let _ = instance.destroy();
            }
        }
    }

    /// Queues normalized host input events for the next client frame.
    ///
    /// A window backend translates platform events and calls this once per
    /// frame. The client frame dispatches the queued events as one batch at
    /// the input row of `docs/spec/frame-pipeline.md`. On a server the call is
    /// a no-op.
    pub fn push_input(&mut self, events: Vec<rbx_input::HostEvent>) {
        let events = if self.chat_log_owns_escape() {
            let mut kept = Vec::with_capacity(events.len());
            let mut closed = false;
            for event in events {
                if matches!(
                    event,
                    rbx_input::HostEvent::Key {
                        physical: rbx_input::HostKey::Escape,
                        state: rbx_input::HostButtonState::Down,
                        ..
                    }
                ) {
                    // The log window is open and nothing is typing: Escape
                    // closes the window and keeps the compact input bar. The
                    // key does not reach the chat's own toggle or the escape
                    // menu binding.
                    closed = true;
                    continue;
                }
                kept.push(event);
            }
            if closed {
                self.chat_window_opened = false;
            }
            kept
        } else {
            events
        };
        if let Some(input) = &self.input {
            input.push(events);
        }
    }

    /// Whether an open chat log should consume the next Escape press.
    ///
    /// True when the chat window is enabled (it has been opened at least
    /// once) and no `TextBox` is focused. The engine closes the window itself
    /// so the compact bar stays on screen and the escape menu does not open.
    fn chat_log_owns_escape(&self) -> bool {
        if self.input.is_none() {
            return false;
        }
        let focused = self
            .window_input_state()
            .is_some_and(|state| state.text_box.is_some());
        if focused {
            return false;
        }
        let dom = self.context.dom();
        let Ok(Some(service)) = dom.root().find_service("TextChatService") else {
            return false;
        };
        service
            .children()
            .into_iter()
            .find(|child| child.class_name() == "ChatWindowConfiguration")
            .is_some_and(|config| {
                matches!(
                    config.get_property("Enabled"),
                    Some(rbx_variant::Variant::Bool(true))
                )
            })
    }

    /// Queues one normalized host input event for the next client frame.
    pub fn push_input_event(&mut self, event: rbx_input::HostEvent) {
        self.push_input(vec![event]);
    }

    /// Sets the client-area size used by input layout and the camera viewport.
    ///
    /// Writes the current camera's `Camera.ViewportSize`, so scripts and the
    /// screen-space `Camera` methods see the same client viewport the renderer
    /// uses. A tree without a camera accepts the write without error.
    pub fn set_client_size(
        &mut self,
        size: rbx_math::Vector2,
    ) -> Result<(), crate::engine::EngineError> {
        if let Some(input) = &self.input {
            input.set_client_size(size);
        }
        let dom = self.context.dom();
        camera::write_viewport(&dom, size).map_err(EngineError::Dom)
    }

    /// Sets the top-left GUI inset used by input coordinate conversion.
    pub fn set_gui_inset(&mut self, inset: rbx_math::Vector2) {
        if let Some(input) = &self.input {
            input.set_gui_inset(inset);
        }
    }

    /// The window-visible cursor, lock, IME and `TextBox` state.
    ///
    /// A window backend calls this after a frame and applies the platform
    /// cursor, pointer grab and IME policy. A server or headless context has
    /// no input runtime and returns `None`.
    pub fn window_input_state(&self) -> Option<WindowInputState> {
        self.input.as_ref().map(|input| input.window_state())
    }

    /// The selected text of the focused player `TextBox`, if any.
    ///
    /// This is the text a window backend copies on the platform clipboard
    /// shortcut. Core UI text fields have their own selection and are not
    /// reported here.
    pub fn text_box_selection(&self) -> Option<String> {
        self.input
            .as_ref()
            .and_then(|input| input.text_box_selection())
    }

    /// Resolves one content reference to decoded RGBA8 pixels.
    ///
    /// A cursor image is requested once and drawn on later frames; `None`
    /// means it is not available yet or there is no content host.
    pub fn content_image_rgba(&mut self, asset: &str) -> Option<(u32, u32, Vec<u8>)> {
        self.content.as_ref()?.borrow_mut().ensure_image_rgba(asset)
    }

    /// Reads one boolean `UserGameSettings` property.
    ///
    /// `None` when the service or property is missing, so a front end can
    /// tell "off" from "this host has no settings tree".
    pub fn user_game_setting_bool(&self, name: &str) -> Option<bool> {
        self.user_settings.borrow().get_bool(name)
    }

    /// Writes one `UserGameSettings` property from the host.
    ///
    /// The write goes through the script lifecycle, so scripts reading the
    /// property or listening to its change signal observe the new value.
    pub fn set_user_game_setting(&mut self, name: &str, value: Variant) -> Result<(), EngineError> {
        let value = match value {
            Variant::Bool(value) => rbx_services::settings::SettingsValue::Bool(value),
            other => {
                return Err(EngineError::Config(format!(
                    "setting {name} expects a boolean, got {other:?}"
                )));
            }
        };
        self.user_settings
            .borrow_mut()
            .set(name, value)
            .map_err(|error| EngineError::Config(error.to_string()))?;
        self.context.flush_user_settings()?;
        self.sync_user_settings();
        Ok(())
    }

    /// Whether this client's platform reports a touch screen.
    pub fn touchscreen_capability(&self) -> bool {
        self.input
            .as_ref()
            .is_some_and(|input| input.touchscreen_capability())
    }

    /// Marks this client as running on a touch-capable platform.
    ///
    /// The desktop default is off. A windowed host calls this when winit
    /// delivers the first touch contact, and `play --touch` calls it before
    /// the first script step so `UserInputService.TouchEnabled` and
    /// `TouchScreenEnabled` read true from boot.
    pub fn set_touchscreen_capability(&mut self, touch: bool) {
        if let Some(input) = &self.input {
            input.set_touchscreen_capability(touch);
        }
    }

    /// Boots the host and then advances `frames` frames of `seconds` each.
    pub fn run(&mut self, frames: u64, seconds: f64) {
        self.boot();
        for _ in 0..frames {
            self.advance(seconds);
        }
    }

    /// Installs the content provider used to decode sound assets.
    ///
    /// Without one, `Sound` and `AudioPlayer` assets stay unloaded; all other
    /// audio behaviour still runs. Tests install an in-memory resolver so no
    /// network, file or device is needed.
    pub fn set_sound_resolver(&mut self, resolver: Rc<dyn SoundAssetResolver>) {
        self.audio.borrow_mut().set_resolver(resolver);
    }

    /// Removes the sound asset resolver.
    pub fn clear_sound_resolver(&mut self) {
        self.audio.borrow_mut().clear_resolver();
    }

    /// Renders `frames` interleaved output frames from the current mixer
    /// state.
    ///
    /// This is the hook for a later audio-device host. It reads the state the
    /// scheduler's audio row produced and does not advance playback, so a test
    /// can drive frames with [`Engine::advance`] and then inspect the mix.
    pub fn render_audio(&mut self, frames: usize) -> Vec<f32> {
        self.audio.borrow_mut().render_mix(frames)
    }

    /// Renders `frames` interleaved stereo output frames from the current
    /// mixer state.
    ///
    /// This is the stereo variant of [`Engine::render_audio`] used by the
    /// system output host in `player play`. It reads the state the scheduler's
    /// audio row produced and does not advance playback.
    pub fn render_audio_stereo(&mut self, frames: usize) -> Vec<f32> {
        self.audio.borrow_mut().render_mix_stereo(frames)
    }

    /// The mixer clock in seconds.
    pub fn audio_mixer_time(&self) -> f64 {
        self.audio.borrow().mixer_time()
    }

    /// Returns the output records captured since the previous call.
    ///
    /// Records keep the host's capture order across `print` and `warn`.
    pub fn take_output(&mut self) -> Vec<OutputRecord> {
        let records = self.context.output();
        let start = self.output_seen.min(records.len());
        self.output_seen = records.len();
        records[start..].to_vec()
    }

    /// Returns the uncaught-error records captured since the previous call.
    pub fn take_errors(&mut self) -> Vec<ErrorRecord> {
        let records = self.context.errors();
        let start = self.error_seen.min(records.len());
        self.error_seen = records.len();
        records[start..].to_vec()
    }

    /// Every output record captured so far.
    pub fn output(&self) -> Vec<OutputRecord> {
        self.context.output()
    }

    /// Every uncaught-error record captured so far.
    pub fn errors(&self) -> Vec<ErrorRecord> {
        self.context.errors()
    }
}

/// Reads one finite float property, falling back to `default`.
fn float_property(instance: &Instance, name: &str, default: f32) -> f32 {
    match instance.get_property(name) {
        Some(rbx_variant::Variant::Float32(value)) if value.is_finite() => value,
        Some(rbx_variant::Variant::Float64(value)) if value.is_finite() => value as f32,
        _ => default,
    }
}

/// Reads one enum property's numeric value, falling back to `default`.
fn enum_property(instance: &Instance, name: &str, default: u32) -> u32 {
    match instance.get_property(name) {
        Some(rbx_variant::Variant::Enum(value)) => value.0,
        _ => default,
    }
}

#[cfg(test)]
mod tests {
    use super::PlaceFormat;
    use rbx_dom::ClassRegistry;

    #[test]
    fn loader_constructs_classes_scripts_cannot_create() {
        let metadata = super::ReflectionMetadata::default();
        let loader = super::PlaceClasses::default();
        assert!(metadata.is_known("Terrain"));
        assert!(!metadata.is_creatable("Terrain"));
        assert!(loader.is_creatable("Terrain"));
        // Services and the DataModel stay special: the importer resolves a
        // root service through `GetService` instead of constructing it.
        assert!(!loader.is_creatable("Workspace"));
        assert!(!loader.is_creatable("DataModel"));
    }

    /// The real database's legacy spellings resolve to the declared canonical
    /// member the host implements, and nothing else resolves.
    #[test]
    fn legacy_spellings_fold_to_the_declared_canonical_member() {
        use rbx_script::ScriptMetadata;

        let metadata = super::ReflectionMetadata::default();
        for (class, alias, canonical) in [
            ("Instance", "findFirstChild", "FindFirstChild"),
            ("Instance", "getChildren", "GetChildren"),
            ("Instance", "children", "GetChildren"),
            ("Instance", "isA", "IsA"),
            ("Instance", "clone", "Clone"),
            ("Instance", "destroy", "Destroy"),
            ("Instance", "remove", "Remove"),
            ("Instance", "archivable", "Archivable"),
            ("Instance", "className", "ClassName"),
            ("Model", "move", "MoveTo"),
            ("Debris", "addItem", "AddItem"),
            ("Players", "players", "GetPlayers"),
            ("Players", "playerFromCharacter", "GetPlayerFromCharacter"),
            ("ServiceProvider", "service", "GetService"),
            ("BodyVelocity", "lastForce", "GetLastForce"),
        ] {
            assert_eq!(
                metadata.canonical_member(class, alias),
                Some(canonical),
                "{class}.{alias}"
            );
            // The canonical spelling keeps its own implementation.
            assert_eq!(
                metadata.canonical_member(class, canonical),
                None,
                "{class}.{canonical}"
            );
        }
        // Only declared members resolve: an invented casing, an unknown name
        // and a lowercase-only declaration with no canonical sibling do not.
        assert_eq!(
            metadata.canonical_member("Instance", "findFirstChilds"),
            None
        );
        assert_eq!(
            metadata.canonical_member("Instance", "Findfirstchild"),
            None
        );
        assert_eq!(metadata.canonical_member("Instance", "NoSuchMember"), None);
        assert_eq!(
            metadata.canonical_member("TestService", "isFeatureEnabled"),
            None
        );
        // Two spellings that differ beyond the first letter's case are two
        // members; neither is silently folded into the other.
        assert_eq!(
            metadata.canonical_member("AudioSearchParams", "AudioSubtype"),
            None
        );
    }

    #[test]
    fn sniffing_recognizes_both_containers() {
        assert_eq!(
            PlaceFormat::sniff(b"<roblox!\x89\xff\r\n\x1a\n"),
            Some(PlaceFormat::Binary)
        );
        assert_eq!(
            PlaceFormat::sniff(b"<roblox version=\"4\"></roblox>"),
            Some(PlaceFormat::Xml)
        );
        assert_eq!(
            PlaceFormat::sniff(b"\xef\xbb\xbf \n\t<roblox version=\"4\">"),
            Some(PlaceFormat::Xml)
        );
        assert_eq!(
            PlaceFormat::sniff(b"<?xml version=\"1.0\"?><roblox/>"),
            Some(PlaceFormat::Xml)
        );
        assert_eq!(PlaceFormat::sniff(b"not a place"), None);
        assert_eq!(PlaceFormat::sniff(b""), None);
    }
}
