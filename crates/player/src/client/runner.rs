//! The winit window host for one player client.
//!
//! `player play <place>` loads a place into a [`Session`] with one client and
//! shows client 1 in a winit window; `player play --join <PLACE_ID>` joins a
//! live server and shows that replica. Both are the same window host driving a
//! [`PlayHost`]: either a [`SessionClientView`] or an
//! [`engine::live::LiveClient`].
//!
//! Each rendered frame:
//!
//! 1. starts the real-time clock and gets the measured inter-frame delta;
//! 2. queues the window's translated input and advances the host by that
//!    delta, which runs the scheduler order of `docs/spec/frame-pipeline.md`;
//! 3. builds the displayed client's `PlayerGui` at the logical viewport, runs
//!    layout with real system-font metrics, syncs the computed `Absolute*`
//!    properties and installs the resulting hit tester on the client input
//!    runtime;
//! 4. builds the immutable render snapshot with
//!    [`engine::FrameInput::build`] and presents the scene plus the prepared
//!    `rbx-gui` overlay through `rbx-render`'s wgpu backend.
//!
//! Image content is resolved through [`ImageAssetResolver`]; the default
//! [`NullImageResolver`] draws no image pixels.

use std::fmt;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rbx_dom::DomError;
use rbx_math::Vector2;
use rbx_render::RenderSnapshot;
use rbx_render::gpu::{GpuError, GpuRenderer, OverlayError, configure_surface};
use rbx_render::text::TextError;
use rbx_variant::Variant;
use winit::application::ApplicationHandler;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::error::{EventLoopError, OsError};
use winit::event::{Ime, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::PhysicalKey;
use winit::window::{Cursor, CursorGrabMode, CustomCursor, Window, WindowAttributes, WindowId};

use super::audio_out::{AudioMode, AudioOutput};
use super::clipboard::{Clipboard, SystemClipboard};
use super::frame::FrameDriver;
use super::host::{PlayHost, SessionClientView};
use super::input::InputTranslator;
use super::overlay::{GuiOverlay, ImageAssetResolver, NullImageResolver, StoreImageResolver};
use super::timing::{FrameCap, FrameClock};
use super::window::{
    self, CursorChoice, CursorInput, ImeState, LockTarget, Modifiers, MouseIconOverride,
    WindowCommand, WindowMode,
};
use crate::engine::live::LiveClient;
use crate::engine::{
    self, ClientPackageConfig, ContentConfig, ContentHost, EngineError, RemoteConfig,
    ServicesConfig, ServicesHost, Session, SessionError,
};

/// The simulated delta stored in the [`Session`] while it is built.
///
/// The window loop does not call [`Session::advance`]: it advances the server
/// and clients itself so every engine receives the measured real-time delta.
/// This value only satisfies the session constructor.
const SESSION_DELTA: f64 = 1.0 / 60.0;

/// Loads the default player scripts selected by `--playerscripts`.
///
/// `auto` uses the Studio source package when the version cache has its
/// default project file and otherwise falls back to the original rustblox
/// module. A source that exists but fails to load also falls back in `auto`;
/// an explicit `roblox` selection reports the failure.
pub(crate) fn load_player_scripts(
    options: &PlayOptions,
) -> Result<Option<rbx_coregui::player_scripts::PlayerScriptsSource>, PlayError> {
    if options.playerscripts == engine::PlayerScriptsMode::Rustblox {
        return Ok(None);
    }
    let version = options
        .client_version
        .clone()
        .unwrap_or_else(rbx_assets::ClientVersion::pinned);
    let root = options
        .content_cache_dir
        .join(version.cache_key())
        .join("source")
        .join("PlayerScripts");
    let automatic = options.playerscripts == engine::PlayerScriptsMode::Auto;
    if automatic
        && !root
            .join(rbx_coregui::player_scripts::DEFAULT_PROJECT)
            .is_file()
    {
        return Ok(None);
    }
    match rbx_coregui::player_scripts::load(&root) {
        Ok(source) => {
            for warning in source.warnings() {
                eprintln!("warning: player scripts: {warning}");
            }
            Ok(Some(source))
        }
        Err(error) if automatic => {
            eprintln!("warning: player scripts unavailable ({error}); using the embedded module");
            Ok(None)
        }
        Err(error) => Err(PlayError::Engine(EngineError::PlayerModule(
            error.to_string(),
        ))),
    }
}

/// Reads the default `Animate`/`Health` models for new characters.
///
/// Candidates are an explicit content directory, the place's default
/// `content` directory and the version cache's unpacked content. A source
/// with no models is ignored so the native procedural animator keeps running.
pub(crate) fn load_character_scripts(
    options: &PlayOptions,
) -> Option<engine::CharacterScriptsSource> {
    if options.playerscripts == engine::PlayerScriptsMode::Rustblox {
        return None;
    }
    let version = options
        .client_version
        .clone()
        .unwrap_or_else(rbx_assets::ClientVersion::pinned);
    let mut roots = Vec::new();
    if let Some(directory) = &options.content_dir {
        roots.push(directory.join("avatar").join("scripts"));
    }
    if let Some(parent) = options.place.parent() {
        roots.push(parent.join("content").join("avatar").join("scripts"));
    }
    roots.push(
        options
            .content_cache_dir
            .join(version.cache_key())
            .join("content")
            .join("avatar")
            .join("scripts"),
    );
    for root in roots {
        let Some(source) = engine::load_character_scripts(&root) else {
            continue;
        };
        for warning in &source.warnings {
            eprintln!("warning: character scripts: {warning}");
        }
        if !source.is_empty() {
            return Some(source);
        }
    }
    None
}

/// Resolves the default player and character scripts selected by a host.
///
/// The windowed offline path uses each value separately so it can capture the
/// place's `StarterCharacterScripts` first; a live join has no local place and
/// uses this pair directly.
pub fn default_scripts(
    options: &PlayOptions,
) -> Result<
    (
        Option<rbx_coregui::player_scripts::PlayerScriptsSource>,
        Option<engine::CharacterScriptsSource>,
    ),
    PlayError,
> {
    Ok((
        load_player_scripts(options)?,
        load_character_scripts(options),
    ))
}

/// Options for the windowed `play` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayOptions {
    /// The place or model to load.
    ///
    /// A live join has no local place file; this is empty for
    /// [`run_play_live`].
    pub place: PathBuf,
    /// Initial window client width in logical pixels.
    pub width: u32,
    /// Initial window client height in logical pixels.
    pub height: u32,
    /// Frame-rate cap; `0` means uncapped.
    pub fps_cap: u32,
    /// Client contexts to join at least one in-process server.
    pub session_clients: usize,
    /// Explicit local content directory; `None` uses
    /// `<place-directory>/content`.
    pub content_dir: Option<PathBuf>,
    /// Whether public assets may be fetched from Roblox.
    pub fetch_assets: bool,
    /// On-disk cache directory for fetched assets.
    pub asset_cache_dir: PathBuf,
    /// Public Roblox user whose avatar the first in-process player receives.
    pub user_id: Option<i64>,
    /// A Roblox session cookie file for authenticated asset and avatar
    /// fetches. Held in memory only and sent only to `roblox.com` hosts.
    pub credential_file: Option<PathBuf>,
    /// Whether official client content packages may be fetched on demand.
    pub content_packages: bool,
    /// Root that holds one directory per client version's packages.
    pub content_cache_dir: PathBuf,
    /// Deploy-hash override for the client packages.
    pub client_version: Option<rbx_assets::ClientVersion>,
    /// Mute the system audio output instead of opening a device.
    pub mute: bool,
    /// Which mixer output backend to use.
    pub audio: AudioMode,
    /// Record the mixer's stereo output to this WAV file.
    ///
    /// A recording runs on the null backend and never opens a device.
    pub audio_capture: Option<PathBuf>,
    /// A user-supplied directory that replaces the embedded core scripts.
    ///
    /// `None` uses the original modules in `rbx-corescripts`.
    pub corescripts_dir: Option<PathBuf>,
    /// Roblox's Studio source-package root to run instead of the fallback.
    pub corescripts_source: Option<PathBuf>,
    /// Where the modules the Studio package omits come from.
    pub corescripts_origin: rbx_coregui::CoreScriptOrigin,
    /// Where the default player scripts come from.
    pub playerscripts: engine::PlayerScriptsMode,
    /// The client locale for `LocalizationService`, such as `en-us` or
    /// `pt-br`.
    pub locale: String,
    /// `--fflag Name=Value` overrides for the Roblox core scripts.
    pub flag_overrides: Vec<(String, String)>,
    /// Mark the platform as touch-capable before the first script step.
    ///
    /// The desktop default is off; the windowed host also switches it on when
    /// winit delivers the first real touch contact.
    pub touch: bool,
    /// Stop after this many presented frames; `None` runs until the window
    /// closes.
    ///
    /// The command line sets this only for `play --join --frames N`. Tests and
    /// embedding hosts use it to bound a window run.
    pub max_frames: Option<u64>,
}

impl PlayOptions {
    /// Rejects values the window host cannot honour.
    pub fn validate(&self) -> Result<(), PlayError> {
        if self.width == 0 || self.height == 0 {
            return Err(PlayError::Config(
                "the window width and height must be at least one pixel".to_owned(),
            ));
        }
        if self.session_clients == 0 {
            return Err(PlayError::Config(
                "at least one session client is required".to_owned(),
            ));
        }
        Ok(())
    }
}

/// A failure to open the window, set up the GPU or run the client loop.
#[derive(Debug)]
pub enum PlayError {
    /// The options cannot describe a usable window.
    Config(String),
    /// Loading or booting the place failed.
    Engine(EngineError),
    /// Building or driving the in-process session failed.
    Session(SessionError),
    /// The live transport closed while the window was open.
    LiveClosed,
    /// No window system is available, or the event loop failed.
    Display(EventLoopError),
    /// The window could not be created.
    Window(OsError),
    /// The window surface could not be created.
    Surface(wgpu::CreateSurfaceError),
    /// GPU setup, a render target or the surface failed.
    Gpu(GpuError),
    /// The system font set or glyph atlas could not be created.
    Text(TextError),
    /// The mix could not be recorded to its WAV file.
    AudioCapture(String),
    /// GUI draw-list conversion or overlay preparation failed.
    Overlay(OverlayError),
    /// Writing the client viewport back to the tree failed.
    Dom(DomError),
    /// Writing host output failed.
    Output(io::Error),
    /// The content directory or manifest could not be opened.
    Content(crate::engine::ContentError),
    /// The local service backends could not be opened.
    Service(rbx_services::ServiceError),
    /// The scripted input timeline could not be read or parsed.
    InputScript(String),
    /// The credential file could not be loaded.
    Credential(String),
    /// A frame capture could not be encoded or written.
    Capture(String),
}

impl fmt::Display for PlayError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(message) => formatter.write_str(message),
            Self::Engine(error) => write!(formatter, "{error}"),
            Self::Session(error) => write!(formatter, "{error}"),
            Self::LiveClosed => formatter.write_str("the live connection closed"),
            Self::Display(error) => write!(formatter, "could not open a window system: {error}"),
            Self::Window(error) => write!(formatter, "could not create the client window: {error}"),
            Self::Surface(error) => {
                write!(formatter, "could not create the window surface: {error}")
            }
            Self::Gpu(error) => write!(formatter, "GPU setup or rendering failed: {error}"),
            Self::Text(error) => write!(formatter, "GUI font setup failed: {error}"),
            Self::AudioCapture(message) => {
                write!(formatter, "audio capture failed: {message}")
            }
            Self::Overlay(error) => write!(formatter, "GUI overlay failed: {error}"),
            Self::Dom(error) => write!(formatter, "instance tree error: {error}"),
            Self::Output(error) => write!(formatter, "writing host output failed: {error}"),
            Self::Content(error) => write!(formatter, "{error}"),
            Self::Service(error) => write!(formatter, "service backend error: {error}"),
            Self::InputScript(error) => write!(formatter, "scripted input: {error}"),
            Self::Credential(error) => write!(formatter, "credential: {error}"),
            Self::Capture(error) => write!(formatter, "frame capture failed: {error}"),
        }
    }
}

impl std::error::Error for PlayError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Config(_)
            | Self::LiveClosed
            | Self::InputScript(_)
            | Self::Credential(_)
            | Self::Capture(_)
            | Self::AudioCapture(_) => None,
            Self::Engine(error) => Some(error),
            Self::Session(error) => Some(error),
            Self::Display(error) => Some(error),
            Self::Window(error) => Some(error),
            Self::Surface(error) => Some(error),
            Self::Gpu(error) => Some(error),
            Self::Text(error) => Some(error),
            Self::Overlay(error) => Some(error),
            Self::Dom(error) => Some(error),
            Self::Output(error) => Some(error),
            Self::Content(error) => Some(error),
            Self::Service(error) => Some(error),
        }
    }
}

impl From<EngineError> for PlayError {
    fn from(error: EngineError) -> Self {
        Self::Engine(error)
    }
}

impl From<SessionError> for PlayError {
    fn from(error: SessionError) -> Self {
        Self::Session(error)
    }
}

impl From<GpuError> for PlayError {
    fn from(error: GpuError) -> Self {
        Self::Gpu(error)
    }
}

impl From<DomError> for PlayError {
    fn from(error: DomError) -> Self {
        Self::Dom(error)
    }
}

impl From<TextError> for PlayError {
    fn from(error: TextError) -> Self {
        Self::Text(error)
    }
}

impl From<OverlayError> for PlayError {
    fn from(error: OverlayError) -> Self {
        Self::Overlay(error)
    }
}

impl From<crate::engine::ContentError> for PlayError {
    fn from(error: crate::engine::ContentError) -> Self {
        Self::Content(error)
    }
}

impl From<rbx_services::ServiceError> for PlayError {
    fn from(error: rbx_services::ServiceError) -> Self {
        Self::Service(error)
    }
}

/// Runs `player play`: loads the place, builds the in-process session and
/// opens the window.
///
/// Image content uses [`NullImageResolver`], so image labels draw no pixels.
pub fn run_play(
    options: PlayOptions,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<(), PlayError> {
    run_play_with_services(options, None, stdout, stderr)
}

/// Runs `player play` with local server services installed before boot.
///
/// The service host is built before the [`Session`] constructor boots server
/// scripts, so a script can reach `DataStoreService` and friends at its first
/// resumption point.
pub fn run_play_with_services(
    options: PlayOptions,
    services: Option<ServicesConfig>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<(), PlayError> {
    options.validate()?;
    let (session, resolver) = build_play_session(&options, services)?;
    run_host(
        options,
        Box::new(SessionClientView::new(session)),
        Some(resolver),
        stdout,
        stderr,
    )
}

/// Loads the place and boots the in-process server and clients shared by the
/// windowed and headless `play` paths.
///
/// The returned image resolver reads decoded GUI images from the same content
/// host the session was built with. Callers that do not display the client may
/// drop it.
pub(crate) fn build_play_session(
    options: &PlayOptions,
    services: Option<ServicesConfig>,
) -> Result<(Session, Box<dyn ImageAssetResolver>), PlayError> {
    build_play_session_profiled(options, services, None)
}

/// Loads the run's session credential for authenticated fetches.
///
/// Only an explicit `--credential-file` is used for local play; an absent
/// file keeps every fetch anonymous.
fn fetch_auth(options: &PlayOptions) -> Result<Option<engine::auth::FetchAuth>, PlayError> {
    let Some(path) = options.credential_file.as_ref() else {
        return Ok(None);
    };
    engine::auth::load_credential(Some(path))
        .map(|credential| Some(engine::auth::FetchAuth::new(credential)))
        .map_err(|error| PlayError::Credential(error.to_string()))
}

/// Builds a play session, filling optional boot phase timings.
pub(crate) fn build_play_session_profiled(
    options: &PlayOptions,
    services: Option<ServicesConfig>,
    mut boot: Option<&mut engine::BootPhases>,
) -> Result<(Session, Box<dyn ImageAssetResolver>), PlayError> {
    let start = boot.as_ref().map(|_| std::time::Instant::now());
    let loaded = engine::load_place_file(&options.place)?;
    if let (Some(boot), Some(start)) = (boot.as_deref_mut(), start) {
        boot.place_load += start.elapsed();
    }
    let start = boot.as_ref().map(|_| std::time::Instant::now());
    let player_scripts = load_player_scripts(options)?;
    engine::install_player_scripts_template(&loaded.dom, player_scripts.as_ref())?;
    let mut character_scripts = load_character_scripts(options);
    if let Some(scripts) = character_scripts.as_mut() {
        scripts.capture_starter_scripts(&loaded.dom);
    }
    if let (Some(boot), Some(start)) = (boot.as_deref_mut(), start) {
        boot.player_module += start.elapsed();
    }
    let start = boot.as_ref().map(|_| std::time::Instant::now());
    let packages = ClientPackageConfig::new(
        options.content_packages,
        options.content_cache_dir.clone(),
        options
            .client_version
            .clone()
            .unwrap_or_else(rbx_assets::ClientVersion::pinned),
    );
    let auth = fetch_auth(options)?;
    let config = ContentConfig::resolve(&options.place, options.content_dir.clone())?
        .with_remote(
            RemoteConfig::new(options.fetch_assets, options.asset_cache_dir.clone())
                .with_auth(auth.clone()),
        )
        .with_client_packages(packages);
    let content = std::rc::Rc::new(std::cell::RefCell::new(ContentHost::new(&config)?));
    if let (Some(boot), Some(start)) = (boot.as_deref_mut(), start) {
        boot.content += start.elapsed();
    }
    let settings_path = services
        .as_ref()
        .map_or_else(
            || std::path::PathBuf::from("./rbx-data"),
            |config| config.data_dir.clone(),
        )
        .join(rbx_services::settings::SETTINGS_FILE_NAME);
    let services = services.map(ServicesHost::new).transpose()?;
    let corescripts_dir = options.corescripts_dir.clone();
    let corescripts_source = options.corescripts_source.clone();
    let corescripts_origin = options.corescripts_origin;
    let locale = options.locale.clone();
    let start = boot.as_ref().map(|_| std::time::Instant::now());
    let core_localizations = match content.borrow().load_core_localizations() {
        Ok(tables) => tables.unwrap_or_default(),
        Err(error) => {
            eprintln!("warning: core localization tables: {error}");
            Vec::new()
        }
    };
    if let (Some(boot), Some(start)) = (boot.as_deref_mut(), start) {
        boot.localizations += start.elapsed();
    }
    let start = boot.as_ref().map(|_| std::time::Instant::now());
    let client_settings = options
        .corescripts_source
        .as_ref()
        .map(|_| engine::load_client_flags(&client_flag_options(options)));
    if let (Some(boot), Some(start)) = (boot.as_deref_mut(), start) {
        boot.client_flags += start.elapsed();
    }
    let bytecode_cache = options.corescripts_source.as_ref().map(|_| {
        engine::bytecode_cache_dir(
            &options.content_cache_dir,
            &options
                .client_version
                .clone()
                .unwrap_or_else(rbx_assets::ClientVersion::pinned),
        )
    });
    let start = boot.as_ref().map(|_| std::time::Instant::now());
    let mut session = Session::with_content_and_setups_profiled(
        loaded.dom,
        options.session_clients,
        SESSION_DELTA,
        Some(std::rc::Rc::clone(&content)),
        |server| {
            if let Some(services) = services {
                server.install_services(services);
            }
            server.set_locale(locale.clone());
            server.set_core_localizations(core_localizations.clone());
            server.set_character_scripts(character_scripts.clone());
            server.context_mut().set_local_user_id(options.user_id);
            let mut host = crate::engine::AvatarHost::new(
                crate::engine::AvatarConfig::new(
                    options.fetch_assets,
                    options.asset_cache_dir.clone(),
                )
                .with_auth(auth.clone()),
            );
            host.set_identity(options.user_id);
            server.set_avatar_host(host);
        },
        |client| {
            if let Some(source) = corescripts_source.clone() {
                client.set_core_scripts_source(Some(source));
            } else {
                client.set_core_scripts_dir(corescripts_dir.clone());
            }
            client.set_core_scripts_origin(corescripts_origin);
            client.set_locale(locale.clone());
            client.set_core_localizations(core_localizations.clone());
            client.set_core_scripts_bytecode_cache(bytecode_cache.clone());
            if let Some(settings) = client_settings.as_ref() {
                client.context_mut().apply_client_settings(settings);
            }
            client.set_player_scripts_source(player_scripts.clone());
            client.set_character_scripts(character_scripts.clone());
            client.set_touchscreen_capability(options.touch);
            let mut host = crate::engine::AvatarHost::new(crate::engine::AvatarConfig::new(
                options.fetch_assets,
                options.asset_cache_dir.clone(),
            ));
            host.set_identity(None);
            client.set_avatar_host(host);
            if let Err(error) = client.set_user_settings_path(settings_path.clone()) {
                eprintln!("warning: user settings: {error}");
            }
            let place_settings_path = settings_path.with_file_name("PlaceSettings.json");
            if let Err(error) = client.set_place_settings_path(place_settings_path) {
                eprintln!("warning: place settings: {error}");
            }
        },
        boot.as_deref_mut().map(|boot| &mut boot.session_detail),
    )?;
    for warning in session
        .client(0)
        .map(|client| client.settings_warnings().to_vec())
        .unwrap_or_default()
    {
        eprintln!("warning: user settings: {warning}");
    }
    if let (Some(boot), Some(start)) = (boot.as_deref_mut(), start) {
        boot.session += start.elapsed();
    }
    let start = boot.as_ref().map(|_| std::time::Instant::now());
    if let Some(client) = session.client_mut(0) {
        client.install_package_fonts();
    }
    if let (Some(boot), Some(start)) = (boot, start) {
        boot.fonts += start.elapsed();
    }
    let resolver: Box<dyn ImageAssetResolver> = Box::new(StoreImageResolver::new(content));
    Ok((session, resolver))
}

/// Runs `player play` with an installed image content resolver.
pub fn run_play_with_image_resolver(
    options: PlayOptions,
    resolver: Box<dyn ImageAssetResolver>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<(), PlayError> {
    options.validate()?;
    let auth = fetch_auth(&options)?;
    let loaded = engine::load_place_file(&options.place)?;
    let player_scripts = load_player_scripts(&options)?;
    engine::install_player_scripts_template(&loaded.dom, player_scripts.as_ref())?;
    let mut character_scripts = load_character_scripts(&options);
    if let Some(scripts) = character_scripts.as_mut() {
        scripts.capture_starter_scripts(&loaded.dom);
    }
    let content = match &options.content_dir {
        Some(directory) => {
            let config = ContentConfig::resolve(&options.place, Some(directory.clone()))?
                .with_client_packages(ClientPackageConfig::new(
                    options.content_packages,
                    options.content_cache_dir.clone(),
                    options
                        .client_version
                        .clone()
                        .unwrap_or_else(rbx_assets::ClientVersion::pinned),
                ));
            Some(std::rc::Rc::new(std::cell::RefCell::new(ContentHost::new(
                &config,
            )?)))
        }
        None => None,
    };
    let corescripts_dir = options.corescripts_dir.clone();
    let corescripts_source = options.corescripts_source.clone();
    let corescripts_origin = options.corescripts_origin;
    let locale = options.locale.clone();
    let core_localizations = match content.as_ref() {
        Some(content) => match content.borrow().load_core_localizations() {
            Ok(tables) => tables.unwrap_or_default(),
            Err(error) => {
                eprintln!("warning: core localization tables: {error}");
                Vec::new()
            }
        },
        None => Vec::new(),
    };
    let client_settings = options
        .corescripts_source
        .as_ref()
        .map(|_| engine::load_client_flags(&client_flag_options(&options)));
    let bytecode_cache = options.corescripts_source.as_ref().map(|_| {
        engine::bytecode_cache_dir(
            &options.content_cache_dir,
            &options
                .client_version
                .clone()
                .unwrap_or_else(rbx_assets::ClientVersion::pinned),
        )
    });
    let settings_path =
        std::path::PathBuf::from("./rbx-data").join(rbx_services::settings::SETTINGS_FILE_NAME);
    let mut session = Session::with_content_and_setups(
        loaded.dom,
        options.session_clients,
        SESSION_DELTA,
        content,
        |server| {
            server.set_character_scripts(character_scripts.clone());
            server.context_mut().set_local_user_id(options.user_id);
            let mut host = crate::engine::AvatarHost::new(
                crate::engine::AvatarConfig::new(
                    options.fetch_assets,
                    options.asset_cache_dir.clone(),
                )
                .with_auth(auth.clone()),
            );
            host.set_identity(options.user_id);
            server.set_avatar_host(host);
        },
        |client| {
            if let Some(source) = corescripts_source.clone() {
                client.set_core_scripts_source(Some(source));
            } else {
                client.set_core_scripts_dir(corescripts_dir.clone());
            }
            client.set_core_scripts_origin(corescripts_origin);
            client.set_locale(locale.clone());
            client.set_core_localizations(core_localizations.clone());
            client.set_core_scripts_bytecode_cache(bytecode_cache.clone());
            if let Some(settings) = client_settings.as_ref() {
                client.context_mut().apply_client_settings(settings);
            }
            client.set_player_scripts_source(player_scripts.clone());
            client.set_character_scripts(character_scripts.clone());
            client.set_touchscreen_capability(options.touch);
            let mut host = crate::engine::AvatarHost::new(crate::engine::AvatarConfig::new(
                options.fetch_assets,
                options.asset_cache_dir.clone(),
            ));
            host.set_identity(None);
            client.set_avatar_host(host);
            if let Err(error) = client.set_user_settings_path(settings_path.clone()) {
                eprintln!("warning: user settings: {error}");
            }
            let place_settings_path = settings_path.with_file_name("PlaceSettings.json");
            if let Err(error) = client.set_place_settings_path(place_settings_path) {
                eprintln!("warning: place settings: {error}");
            }
        },
    )?;
    for warning in session
        .client(0)
        .map(|client| client.settings_warnings().to_vec())
        .unwrap_or_default()
    {
        eprintln!("warning: user settings: {warning}");
    }
    if let Some(client) = session.client_mut(0) {
        client.install_package_fonts();
    }
    run_host(
        options,
        Box::new(SessionClientView::new(session)),
        Some(resolver),
        stdout,
        stderr,
    )
}

/// Runs `player play --join`: opens the window over an already-joined live
/// client.
///
/// The caller acquires the ticket and joins before calling this; every join
/// failure is therefore reported before a window exists. A content host
/// installed on the live client supplies image resolution, so the GUI overlay
/// and the scene builder read the same decoded assets the join primed.
pub fn run_play_live(
    mut client: LiveClient,
    options: PlayOptions,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<(), PlayError> {
    validate_live_options(&options)?;
    client.install_package_fonts();
    let resolver = live_image_resolver(&client);
    run_host(options, Box::new(client), resolver, stdout, stderr)
}

/// Opens a windowed live client on a caller-supplied event loop.
///
/// [`run_play_live`] creates the event loop on the calling thread, which winit
/// requires to be the main thread on Linux. This variant is the seam for a
/// caller that must build the loop itself, such as the ignored windowed live
/// test on the test harness thread. The caller owns the loop's platform
/// extensions; this function only drives the client through it.
pub fn run_play_live_with_event_loop(
    mut client: LiveClient,
    options: PlayOptions,
    event_loop: EventLoop<()>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<(), PlayError> {
    validate_live_options(&options)?;
    client.install_package_fonts();
    let resolver = live_image_resolver(&client);
    run_host_on(
        options,
        Box::new(client),
        resolver,
        event_loop,
        stdout,
        stderr,
    )
}

/// Wraps the live client's content host as the overlay's image resolver.
fn live_image_resolver(client: &LiveClient) -> Option<Box<dyn ImageAssetResolver>> {
    client
        .content()
        .map(|host| Box::new(StoreImageResolver::new(host.clone())) as Box<dyn ImageAssetResolver>)
}

/// Rejects options a live window cannot honour.
fn validate_live_options(options: &PlayOptions) -> Result<(), PlayError> {
    options.validate()?;
    if options.session_clients != 1 {
        return Err(PlayError::Config(
            "a live window has exactly one client".to_owned(),
        ));
    }
    if options.corescripts_dir.is_some() {
        return Err(PlayError::Config(
            "--corescripts-dir is not supported for a live join".to_owned(),
        ));
    }
    Ok(())
}

/// The GPU resources owned by one live window.
struct WindowState {
    /// Dropped before `window`: the surface must release its swapchain while
    /// the native window is still alive.
    surface: wgpu::Surface<'static>,
    window: Arc<Window>,
    adapter: wgpu::Adapter,
    config: wgpu::SurfaceConfiguration,
    renderer: GpuRenderer,
    gui: GuiOverlay,
    scale_factor: f64,
    viewport: Vector2,
}

impl fmt::Debug for WindowState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WindowState")
            .field("size", &(self.config.width, self.config.height))
            .field("scale_factor", &self.scale_factor)
            .field("viewport", &self.viewport)
            .finish_non_exhaustive()
    }
}

/// The applied cursor presentation of one window.
#[derive(Debug, Default)]
struct CursorRuntime {
    /// The choice last sent to the window.
    applied: Option<(CursorChoice, bool)>,
    /// The last custom cursor source built for a content reference.
    custom: Option<CustomCursor>,
    /// The content reference `custom` was built from.
    custom_asset: Option<String>,
    /// Whether the custom cursor is currently visible.
    visible: bool,
    /// The effective lock currently installed.
    locked: bool,
    /// The grab mode the window accepted.
    grab: Option<CursorGrabMode>,
    /// The anchor a confined pointer is warped back to.
    anchor: Option<PhysicalPosition<f64>>,
}

/// The winit application that owns the host and presents frames.
struct WindowApp<'a> {
    options: PlayOptions,
    host: Box<dyn PlayHost>,
    driver: FrameDriver,
    translator: InputTranslator,
    clock: FrameClock,
    pending: Vec<rbx_input::HostEvent>,
    state: Option<WindowState>,
    image_resolver: Option<Box<dyn ImageAssetResolver>>,
    audio: AudioOutput,
    core_muted: bool,
    /// The current windowed/borderless-fullscreen mode.
    mode: WindowMode,
    /// The event loop saw a zero-sized client area.
    minimized: bool,
    /// The modifiers held at the last modifier event.
    modifiers: Modifiers,
    /// Keys the window consumed, suppressed on their release.
    suppressed_keys: Vec<winit::keyboard::KeyCode>,
    /// The IME allowance and composition of the focused text box.
    ime: ImeState,
    /// The physical IME anchor last sent to the window.
    ime_area: Option<(PhysicalPosition<f64>, PhysicalSize<u32>)>,
    /// The applied cursor, lock and custom image state.
    cursor: CursorRuntime,
    /// The system clipboard behind Ctrl+C and Ctrl+V.
    clipboard: Box<dyn Clipboard>,
    /// The last `UserGameSettings.Fullscreen` value applied.
    fullscreen_setting: Option<bool>,
    /// A warning about an unsupported cursor grab was already printed.
    warned_grab: bool,
    /// A warning about an unsupported cursor warp was already printed.
    warned_warp: bool,
    /// A clean shutdown dropped the window and waits one loop turn before
    /// exiting, so winit can remove its own window state while the display
    /// connection is alive.
    exit_pending: bool,
    stdout: &'a mut dyn Write,
    stderr: &'a mut dyn Write,
    error: Option<PlayError>,
}

impl<'a> WindowApp<'a> {
    fn new(
        options: PlayOptions,
        host: Box<dyn PlayHost>,
        image_resolver: Option<Box<dyn ImageAssetResolver>>,
        stdout: &'a mut dyn Write,
        stderr: &'a mut dyn Write,
    ) -> Result<Self, PlayError> {
        let clock = FrameClock::new(FrameCap::new(options.fps_cap));
        let audio = AudioOutput::new(options.mute, options.audio, options.audio_capture.clone())
            .map_err(PlayError::AudioCapture)?;
        let driver = FrameDriver::new(Vector2::new(options.width as f32, options.height as f32));
        Ok(Self {
            options,
            host,
            driver,
            translator: InputTranslator::new(1.0),
            clock,
            pending: Vec::new(),
            state: None,
            image_resolver,
            audio,
            core_muted: false,
            mode: WindowMode::Windowed,
            minimized: false,
            modifiers: Modifiers::default(),
            suppressed_keys: Vec::new(),
            ime: ImeState::default(),
            ime_area: None,
            cursor: CursorRuntime::default(),
            clipboard: Box::new(SystemClipboard::new()),
            fullscreen_setting: None,
            warned_grab: false,
            warned_warp: false,
            exit_pending: false,
            stdout,
            stderr,
            error: None,
        })
    }

    /// Records the first fatal error, leaves the server and exits the loop.
    fn fail(&mut self, event_loop: &ActiveEventLoop, error: PlayError) {
        if self.error.is_none() {
            self.error = Some(error);
        }
        self.release_input_presentation();
        let _ = self.host.shutdown();
        self.destroy_window();
        self.exit_pending = true;
        event_loop.set_control_flow(ControlFlow::Poll);
    }

    /// Creates the window and every GPU object attached to it.
    fn create_window(&mut self, event_loop: &ActiveEventLoop) -> Result<(), PlayError> {
        let attributes = WindowAttributes::default()
            .with_title(window::WINDOW_TITLE)
            .with_inner_size(winit::dpi::LogicalSize::new(
                self.options.width,
                self.options.height,
            ))
            .with_min_inner_size(window::min_inner_size());
        let window = Arc::new(
            event_loop
                .create_window(attributes)
                .map_err(PlayError::Window)?,
        );
        window.set_window_icon(window::brand_icon());
        let scale_factor = window.scale_factor();
        let physical = window.inner_size();
        let width = physical.width.max(1);
        let height = physical.height.max(1);

        let display = event_loop.owned_display_handle();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(
            Box::new(display),
        ));
        let surface = instance
            .create_surface(Arc::clone(&window))
            .map_err(PlayError::Surface)?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: Some(&surface),
            apply_limit_buckets: false,
        }))
        .map_err(|error| PlayError::Gpu(GpuError::Adapter(error.to_string())))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("rustblox player"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            default_queue: wgpu::QueueDescriptor {
                label: Some("rustblox player queue"),
            },
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::default(),
            trace: wgpu::Trace::Off,
        }))
        .map_err(|error| PlayError::Gpu(GpuError::Device(error.to_string())))?;
        let config = configure_surface(&surface, &adapter, &device, width, height)?;
        let renderer = GpuRenderer::new(device, queue);
        let resolver = self
            .image_resolver
            .take()
            .unwrap_or_else(|| Box::new(NullImageResolver));
        let gui = match self.host.gui_font() {
            Some(fonts) => GuiOverlay::with_fonts(resolver, fonts.as_ref().clone())?,
            None => GuiOverlay::new(resolver)?,
        };
        if let Some(reason) = gui.fallback_reason() {
            writeln!(self.stderr, "warning: {reason}").map_err(PlayError::Output)?;
        }
        self.translator = InputTranslator::new(scale_factor);
        let scale_factor = self.translator.scale_factor();
        let viewport = window::logical_viewport(physical, scale_factor);
        self.state = Some(WindowState {
            surface,
            window,
            adapter,
            config,
            renderer,
            gui,
            scale_factor,
            viewport,
        });
        self.minimized = false;
        let desired = self.host.engine().user_game_setting_bool("Fullscreen");
        if let Some(desired) = desired {
            self.fullscreen_setting = Some(desired);
            self.apply_mode(if desired {
                WindowMode::Fullscreen
            } else {
                WindowMode::Windowed
            });
        }
        self.apply_client_size()?;
        self.refresh_gui()?;
        self.apply_window_presentation(event_loop)
    }

    /// Reconfigures the surface for a new physical size and refreshes the
    /// client viewport.
    fn resize(&mut self, event_loop: &ActiveEventLoop, size: PhysicalSize<u32>) {
        if size.width == 0 || size.height == 0 {
            // A minimized or otherwise unaddressable surface keeps the last
            // configured size. Simulation continues; presentation resumes on
            // the next non-zero resize.
            self.minimized = true;
            return;
        }
        self.minimized = false;
        let Some(state) = self.state.as_mut() else {
            return;
        };
        let result = configure_surface(
            &state.surface,
            &state.adapter,
            state.renderer.device(),
            size.width,
            size.height,
        );
        match result {
            Ok(config) => {
                state.config = config;
                state.window.request_redraw();
            }
            Err(error) => {
                self.fail(event_loop, PlayError::Gpu(error));
                return;
            }
        }
        if let Err(error) = self.apply_client_size().and_then(|()| self.refresh_gui()) {
            self.fail(event_loop, error);
        }
    }

    /// Writes the client-area size into the host's input layout and the current
    /// camera's script-visible `ViewportSize` property.
    fn apply_client_size(&mut self) -> Result<(), PlayError> {
        let Some(state) = self.state.as_mut() else {
            return Ok(());
        };
        let physical = state.window.inner_size();
        if physical.width == 0 || physical.height == 0 {
            return Ok(());
        }
        let viewport = window::logical_viewport(physical, state.scale_factor);
        state.viewport = viewport;
        self.driver.set_viewport(self.host.as_mut(), viewport)
    }

    /// Rebuilds the client GUI layout, installs its hit tester and prepares the
    /// overlay for the current viewport.
    fn refresh_gui(&mut self) -> Result<(), PlayError> {
        let Some(state) = self.state.as_mut() else {
            return Ok(());
        };
        let font = state.gui.font();
        let gui = self.driver.build_gui(self.host.as_mut(), font)?;
        let physical = Vector2::new(state.config.width as f32, state.config.height as f32);
        state.gui.prepare(
            &gui.draw_list,
            &gui.image_owners,
            state.scale_factor as f32,
            physical,
        )?;
        state
            .gui
            .prepare_world(&gui.world_layers, state.scale_factor as f32)?;
        state.gui.upload_images(&mut state.renderer)?;
        Ok(())
    }

    /// Applies a window presentation mode to the window.
    fn apply_mode(&mut self, mode: WindowMode) {
        self.mode = mode;
        if let Some(state) = self.state.as_ref() {
            state.window.set_fullscreen(mode.fullscreen());
        }
    }

    /// Toggles borderless fullscreen and keeps `UserGameSettings` in sync.
    fn toggle_fullscreen(&mut self) {
        let next = self.mode.toggled();
        self.apply_mode(next);
        self.fullscreen_setting = Some(next.is_fullscreen());
        if let Err(error) = self
            .host
            .engine_mut()
            .set_user_game_setting("Fullscreen", Variant::Bool(next.is_fullscreen()))
        {
            let _ = writeln!(self.stderr, "warning: fullscreen setting: {error}");
        }
    }

    /// Mirrors a script write to `UserGameSettings.Fullscreen` into the window.
    fn sync_fullscreen_setting(&mut self) {
        let desired = self.host.engine().user_game_setting_bool("Fullscreen");
        let Some(desired) = desired else {
            return;
        };
        if self.fullscreen_setting == Some(desired) {
            return;
        }
        self.fullscreen_setting = Some(desired);
        self.apply_mode(if desired {
            WindowMode::Fullscreen
        } else {
            WindowMode::Windowed
        });
    }

    /// Applies cursor, lock, IME and fullscreen policy after a frame.
    fn apply_window_presentation(&mut self, event_loop: &ActiveEventLoop) -> Result<(), PlayError> {
        self.sync_fullscreen_setting();
        self.flush_clipboard_warnings()?;
        let Some(state) = self.host.engine().window_input_state() else {
            return Ok(());
        };
        let Some(window_state) = self.state.as_ref() else {
            return Ok(());
        };
        let physical = window_state.window.inner_size();
        let scale = window_state.scale_factor;
        let window = Arc::clone(&window_state.window);

        if !self.is_visible() {
            // A minimized window releases the pointer and IME, shows the
            // platform arrow and re-applies everything on the next visible
            // frame.
            if self.ime.set_allowed(false) {
                window.set_ime_allowed(false);
            }
            self.ime_area = None;
            if self.cursor.grab.is_some() {
                let _ = window.set_cursor_grab(CursorGrabMode::None);
            }
            self.cursor.locked = false;
            self.cursor.grab = None;
            self.cursor.anchor = None;
            self.cursor.applied = None;
            if !self.cursor.visible {
                window.set_cursor_visible(true);
                self.cursor.visible = true;
            }
            return Ok(());
        }

        // IME: allowed only while a player TextBox owns the keyboard and the
        // window is focused and visible.
        let text_box_focused = state.text_box.is_some() && !state.core_ui_keyboard_focus;
        let desired_ime =
            ImeState::desired_allowed(state.window_focused && !self.minimized, text_box_focused);
        if self.ime.set_allowed(desired_ime) {
            window.set_ime_allowed(desired_ime);
            if !desired_ime {
                self.ime_area = None;
            }
        }
        if desired_ime {
            if let Some(text_box) = &state.text_box {
                let (anchor, size) = window::ime_cursor_anchor(
                    text_box.absolute_position,
                    text_box.absolute_size,
                    scale,
                    physical,
                );
                if self.ime_area != Some((anchor, size)) {
                    window.set_ime_cursor_area(anchor, size);
                    self.ime_area = Some((anchor, size));
                }
            }
        } else {
            self.ime_area = None;
        }

        // Cursor image and visibility.
        let choice = window::cursor_choice(&CursorInput {
            focus: state.window_focused,
            locked: state.mouse_locked,
            icon_enabled: state.mouse_icon_enabled,
            override_behavior: MouseIconOverride::from_value(state.mouse_icon_override),
            user_input_icon: &state.mouse_icon,
            player_mouse_icon: &state.player_mouse_icon,
            text_box_focused,
        });
        let mut custom_ready = false;
        if let CursorChoice::Custom { asset, .. } = &choice {
            if self.cursor.custom_asset.as_deref() == Some(asset.as_str())
                && self.cursor.custom.is_some()
            {
                custom_ready = true;
            } else if self.cursor.custom_asset.as_deref() != Some(asset.as_str()) {
                self.cursor.custom = None;
                self.cursor.custom_asset = None;
                let image = self.host.engine_mut().content_image_rgba(asset);
                match image {
                    Some((width, height, rgba))
                        if width > 0
                            && height > 0
                            && width <= u32::from(u16::MAX)
                            && height <= u32::from(u16::MAX) =>
                    {
                        let (hotspot_x, hotspot_y) =
                            window::cursor_hotspot(asset, width as u16, height as u16);
                        match CustomCursor::from_rgba(
                            rgba,
                            width as u16,
                            height as u16,
                            hotspot_x,
                            hotspot_y,
                        ) {
                            Ok(source) => {
                                self.cursor.custom = Some(event_loop.create_custom_cursor(source));
                                self.cursor.custom_asset = Some(asset.clone());
                                custom_ready = true;
                            }
                            Err(error) => {
                                self.cursor.custom_asset = Some(asset.clone());
                                writeln!(
                                    self.stderr,
                                    "warning: cursor image {asset} cannot be used: {error}"
                                )
                                .map_err(PlayError::Output)?;
                            }
                        }
                    }
                    Some(_) => {
                        // A decoded image with unusable dimensions will never
                        // become a cursor; stop retrying it every frame.
                        self.cursor.custom_asset = Some(asset.clone());
                        writeln!(
                            self.stderr,
                            "warning: cursor image {asset} has unusable dimensions"
                        )
                        .map_err(PlayError::Output)?;
                    }
                    None => {}
                }
            }
        }
        let (cursor, visible) = match &choice {
            CursorChoice::Hidden => (None, false),
            CursorChoice::System(icon) => (Some(Cursor::Icon(*icon)), true),
            CursorChoice::Custom { .. } if custom_ready => {
                (self.cursor.custom.clone().map(Cursor::Custom), true)
            }
            CursorChoice::Custom { fallback, .. } => (Some(Cursor::Icon(*fallback)), true),
        };
        let signature = (choice.clone(), custom_ready);
        if self.cursor.applied.as_ref() != Some(&signature) {
            if let Some(cursor) = cursor {
                window.set_cursor(cursor);
            }
            self.cursor.applied = Some(signature);
        }
        if self.cursor.visible != visible {
            window.set_cursor_visible(visible);
            self.cursor.visible = visible;
        }

        // Pointer lock. A minimized window keeps the engine's configured lock
        // but installs no OS grab.
        if !self.minimized {
            let target = match state.mouse_behavior {
                rbx_input::MouseBehavior::LockCurrentPosition => {
                    LockTarget::Current(state.mouse_position)
                }
                _ => LockTarget::Center,
            };
            if state.mouse_locked != self.cursor.locked {
                if state.mouse_locked {
                    self.install_lock(target, state.mouse_position, scale, physical);
                } else {
                    let _ = window.set_cursor_grab(CursorGrabMode::None);
                    self.cursor.grab = None;
                    self.cursor.anchor = None;
                    if let Some(anchor) =
                        window::lock_plan(false, target, state.mouse_position, scale, physical).warp
                    {
                        self.warp_cursor(anchor);
                    }
                }
                self.cursor.locked = state.mouse_locked;
            } else if state.mouse_locked {
                let anchor = window::lock_anchor(target, scale, physical);
                let moved = self.cursor.anchor != Some(anchor);
                if moved {
                    self.cursor.anchor = Some(anchor);
                }
                // A confined pointer is warped back to its anchor so motion
                // never reaches a window edge; an ungrabbed fallback needs the
                // same recentring to keep relative motion flowing.
                if moved
                    || self.cursor.grab == Some(CursorGrabMode::Confined)
                    || self.cursor.grab.is_none()
                {
                    self.warp_cursor(anchor);
                }
            } else if self.cursor.grab.is_some() {
                let _ = window.set_cursor_grab(CursorGrabMode::None);
                self.cursor.grab = None;
                self.cursor.anchor = None;
            }
        }
        Ok(())
    }

    /// Installs the best available pointer grab and warps to the anchor.
    fn install_lock(
        &mut self,
        target: LockTarget,
        reported: Vector2,
        scale_factor: f64,
        physical: PhysicalSize<u32>,
    ) {
        let plan = window::lock_plan(true, target, reported, scale_factor, physical);
        let Some(window) = self.state.as_ref().map(|state| Arc::clone(&state.window)) else {
            return;
        };
        let mut installed = None;
        for mode in [CursorGrabMode::Confined, CursorGrabMode::Locked] {
            if window.set_cursor_grab(mode).is_ok() {
                installed = Some(mode);
                break;
            }
        }
        if installed.is_none() && !self.warned_grab {
            self.warned_grab = true;
            let _ = writeln!(
                self.stderr,
                "warning: the window system does not support confining the pointer;                  the mouse is hidden and recentred instead"
            );
        }
        self.cursor.grab = installed;
        self.cursor.anchor = plan.warp;
        if let Some(anchor) = plan.warp {
            self.warp_cursor(anchor);
        }
    }

    /// Warps the OS pointer and tells the translator to ignore the echo.
    fn warp_cursor(&mut self, anchor: PhysicalPosition<f64>) {
        let Some(window) = self.state.as_ref().map(|state| Arc::clone(&state.window)) else {
            return;
        };
        match window.set_cursor_position(anchor) {
            Ok(()) => self.translator.expect_warp(anchor),
            Err(error) => {
                if !self.warned_warp {
                    self.warned_warp = true;
                    let _ = writeln!(
                        self.stderr,
                        "warning: could not recenter the mouse: {error}"
                    );
                }
            }
        }
    }

    /// Releases the pointer grab, the cursor hide and the IME on focus loss.
    fn release_input_presentation(&mut self) {
        if let Some(window) = self.state.as_ref().map(|state| Arc::clone(&state.window)) {
            let _ = window.set_cursor_grab(CursorGrabMode::None);
            window.set_cursor_visible(true);
            window.set_ime_allowed(false);
        }
        self.cursor.locked = false;
        self.cursor.grab = None;
        self.cursor.anchor = None;
        self.cursor.applied = None;
        self.cursor.visible = true;
        self.ime.cancel_composition();
        self.ime.set_allowed(false);
        self.ime_area = None;
    }

    /// Whether a player `TextBox` currently owns keyboard input.
    fn text_box_has_input_focus(&self) -> bool {
        self.host
            .engine()
            .window_input_state()
            .is_some_and(|state| state.text_box.is_some() && !state.core_ui_keyboard_focus)
    }

    /// Copies the focused text box selection to the clipboard.
    fn copy_selection(&mut self) {
        if let Some(text) = self.host.engine().text_box_selection() {
            self.clipboard.set_text(&text);
        }
    }

    /// Queues the clipboard text as composed input for the focused text box.
    fn paste_clipboard(&mut self) {
        if let Some(text) = self.clipboard.get_text()
            && let Some(text) = window::normalize_pasted_text(&text)
        {
            self.pending.push(rbx_input::HostEvent::Text { text });
        }
    }

    /// Writes queued clipboard warnings to standard error.
    fn flush_clipboard_warnings(&mut self) -> Result<(), PlayError> {
        while let Some(warning) = self.clipboard.take_warning() {
            writeln!(self.stderr, "warning: {warning}").map_err(PlayError::Output)?;
        }
        Ok(())
    }

    /// Destroys the window resources while the event loop is still alive.
    ///
    /// `WindowState` drops the wgpu surface before the winit window, so the
    /// swapchain releases the native window it targets. The delayed exit then
    /// gives winit one loop turn to remove its own window state before the
    /// platform event loop is torn down.
    fn destroy_window(&mut self) {
        self.cursor = CursorRuntime::default();
        self.state = None;
    }

    /// Leaves cleanly and stops the event loop.
    fn shutdown(&mut self, event_loop: &ActiveEventLoop) {
        self.release_input_presentation();
        if let Err(message) = self.audio.finish()
            && self.error.is_none()
        {
            self.error = Some(PlayError::AudioCapture(message));
        }
        if let Err(error) = self.host.shutdown()
            && self.error.is_none()
        {
            self.error = Some(error);
        }
        let _ = self.flush_clipboard_warnings();
        if let Err(error) = self.drain_output()
            && self.error.is_none()
        {
            self.error = Some(error);
        }
        self.destroy_window();
        self.exit_pending = true;
        event_loop.set_control_flow(ControlFlow::Poll);
    }

    /// Whether the window currently presents frames.
    ///
    /// A minimized window (a zero-sized client area, or a platform that
    /// reports minimization) still advances simulation and audio.
    fn is_visible(&self) -> bool {
        if self.minimized {
            return false;
        }
        let Some(state) = self.state.as_ref() else {
            return false;
        };
        if state.window.is_minimized() == Some(true) {
            return false;
        }
        let size = state.window.inner_size();
        size.width > 0 && size.height > 0
    }

    /// Runs one scheduler frame and presents it.
    fn frame(&mut self, event_loop: &ActiveEventLoop) {
        if self.error.is_some() || self.state.is_none() {
            return;
        }
        let now = Instant::now();
        if !self.clock.is_due(now) {
            return;
        }
        let delta = self.clock.begin_frame(now);

        let pending = std::mem::take(&mut self.pending);
        if !self.is_visible() {
            let simulated = match self
                .driver
                .advance_simulation(self.host.as_mut(), delta, pending)
            {
                Ok(simulated) => simulated,
                Err(error) => {
                    self.fail(event_loop, error);
                    return;
                }
            };
            if let Err(error) = self.host.health() {
                let _ = self.drain_output();
                self.fail(event_loop, error);
                return;
            }
            self.core_muted = simulated.core_muted;
            let muted = self.core_muted;
            let host = self.host.as_mut();
            self.audio.pump(delta, |frames| {
                let mut mix = host.engine_mut().render_audio_stereo(frames);
                if muted {
                    mix.fill(0.0);
                }
                mix
            });
            if let Err(error) = self.flush_audio_warnings() {
                self.fail(event_loop, error);
                return;
            }
            if let Err(error) = self.apply_window_presentation(event_loop) {
                self.fail(event_loop, error);
                return;
            }
            if let Err(error) = self.drain_output() {
                self.fail(event_loop, error);
                return;
            }
            if simulated.core_left {
                self.shutdown(event_loop);
                return;
            }
            if let Some(limit) = self.options.max_frames
                && self.driver.frame_index() >= limit
            {
                self.shutdown(event_loop);
            }
            return;
        }

        let driven = match self.state.as_ref() {
            Some(state) => {
                let font = state.gui.font();
                self.driver
                    .advance(self.host.as_mut(), delta, pending, font)
            }
            None => return,
        };
        let driven = match driven {
            Ok(driven) => driven,
            Err(error) => {
                self.fail(event_loop, error);
                return;
            }
        };
        if let Err(error) = self.host.health() {
            let _ = self.drain_output();
            self.fail(event_loop, error);
            return;
        }
        self.core_muted = driven.core_muted;
        let muted = self.core_muted;
        let host = self.host.as_mut();
        self.audio.pump(delta, |frames| {
            let mut mix = host.engine_mut().render_audio_stereo(frames);
            if muted {
                mix.fill(0.0);
            }
            mix
        });
        if let Err(error) = self.flush_audio_warnings() {
            self.fail(event_loop, error);
            return;
        }
        if let Err(error) = self.apply_window_presentation(event_loop) {
            self.fail(event_loop, error);
            return;
        }

        let prepared = match self.state.as_mut() {
            Some(state) => {
                let physical = Vector2::new(state.config.width as f32, state.config.height as f32);
                state
                    .gui
                    .prepare(
                        &driven.gui.draw_list,
                        &driven.gui.image_owners,
                        state.scale_factor as f32,
                        physical,
                    )
                    .map_err(PlayError::Overlay)
                    .and_then(|()| {
                        state
                            .gui
                            .prepare_world(&driven.gui.world_layers, state.scale_factor as f32)
                            .map_err(PlayError::Overlay)
                    })
                    .and_then(|()| {
                        state
                            .gui
                            .upload_images(&mut state.renderer)
                            .map_err(PlayError::Gpu)
                    })
            }
            None => return,
        };
        if let Err(error) = prepared {
            self.fail(event_loop, error);
            return;
        }

        let snapshot = driven.input.build();
        let presented = {
            let Some(state) = self.state.as_mut() else {
                return;
            };
            match snapshot {
                Some(snapshot) => present_scene(state, &snapshot),
                None => Ok(()),
            }
        };
        if let Err(error) = presented {
            self.fail(event_loop, error);
            return;
        }

        if let Err(error) = self.drain_output() {
            self.fail(event_loop, error);
            return;
        }
        if driven.core_left {
            self.shutdown(event_loop);
            return;
        }
        if let Some(limit) = self.options.max_frames
            && self.driver.frame_index() >= limit
        {
            self.shutdown(event_loop);
        }
    }

    /// Writes the host's fresh output, error and network records.
    fn drain_output(&mut self) -> Result<(), PlayError> {
        let output = self.host.drain_output();
        for line in &output.stdout {
            writeln!(self.stdout, "{line}").map_err(PlayError::Output)?;
        }
        for line in &output.stderr {
            writeln!(self.stderr, "{line}").map_err(PlayError::Output)?;
        }
        Ok(())
    }

    /// Writes queued non-fatal audio warnings.
    ///
    /// Missing, unavailable or lost devices never stop the frame loop; they
    /// only change playback to silence.
    fn flush_audio_warnings(&mut self) -> Result<(), PlayError> {
        while let Some(warning) = self.audio.take_warning() {
            writeln!(self.stderr, "warning: audio: {warning}").map_err(PlayError::Output)?;
        }
        Ok(())
    }
}

impl ApplicationHandler for WindowApp<'_> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_some() || self.error.is_some() {
            return;
        }
        if self.options.max_frames == Some(0) {
            event_loop.exit();
            return;
        }
        if let Err(error) = self.create_window(event_loop) {
            self.fail(event_loop, error);
            return;
        }
        if let Some(state) = self.state.as_ref() {
            state.window.request_redraw();
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        let Some(expected) = self.state.as_ref().map(|state| state.window.id()) else {
            return;
        };
        if expected != window_id {
            return;
        }
        match event {
            WindowEvent::CloseRequested => self.shutdown(event_loop),
            WindowEvent::Resized(size) => self.resize(event_loop, size),
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.translator.set_scale_factor(scale_factor);
                let scale_factor = self.translator.scale_factor();
                if let Some(state) = self.state.as_mut() {
                    state.scale_factor = scale_factor;
                }
                // The anchor and cursor choice are in a new pixel space.
                self.ime_area = None;
                self.cursor.applied = None;
                if let Some(size) = self.state.as_ref().map(|state| state.window.inner_size()) {
                    self.resize(event_loop, size);
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = Modifiers::from_winit(modifiers.state());
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let physical = event.physical_key;
                let state = event.state;
                let repeat = event.repeat;
                let mut clipboard_action = None;
                if let PhysicalKey::Code(code) = physical {
                    if state == winit::event::ElementState::Pressed {
                        if let Some(command) = window::window_command(code, self.modifiers) {
                            match command {
                                WindowCommand::ToggleFullscreen => {
                                    if !repeat {
                                        self.toggle_fullscreen();
                                    }
                                    if !self.suppressed_keys.contains(&code) {
                                        self.suppressed_keys.push(code);
                                    }
                                    return;
                                }
                                WindowCommand::CopyText
                                    if !repeat && self.text_box_has_input_focus() =>
                                {
                                    clipboard_action = Some(WindowCommand::CopyText);
                                }
                                WindowCommand::PasteText
                                    if !repeat && self.text_box_has_input_focus() =>
                                {
                                    clipboard_action = Some(WindowCommand::PasteText);
                                }
                                _ => {}
                            }
                        }
                    } else if let Some(position) =
                        self.suppressed_keys.iter().position(|key| *key == code)
                    {
                        self.suppressed_keys.remove(position);
                        return;
                    }
                }
                if let Some(host_event) = super::input::key_event(physical, state, repeat) {
                    self.pending.push(host_event);
                }
                // The shortcut key itself is delivered first, then the text
                // action, so a TextBox handler sees the same order a hardware
                // paste produces.
                match clipboard_action {
                    Some(WindowCommand::CopyText) => self.copy_selection(),
                    Some(WindowCommand::PasteText) => self.paste_clipboard(),
                    _ => {}
                }
            }
            WindowEvent::Ime(ime) => match ime {
                Ime::Preedit(text, _) => {
                    self.ime.preedit(&text);
                }
                Ime::Commit(text) => {
                    if let Some(text) = self.ime.commit(&text) {
                        self.pending.push(rbx_input::HostEvent::Text { text });
                    }
                }
                Ime::Enabled => {}
                Ime::Disabled => {
                    self.ime.cancel_composition();
                    self.ime.set_allowed(false);
                    self.ime_area = None;
                }
            },
            WindowEvent::Focused(focused) => {
                if !focused {
                    self.release_input_presentation();
                    self.suppressed_keys.clear();
                } else {
                    // Re-apply the cursor and lock from the fresh state.
                    self.cursor.applied = None;
                }
                self.pending
                    .push(rbx_input::HostEvent::WindowFocus { focused });
            }
            WindowEvent::RedrawRequested => self.frame(event_loop),
            other => {
                if let Some(host_event) = self.translator.translate(&other) {
                    self.pending.push(host_event);
                }
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.exit_pending {
            event_loop.exit();
            return;
        }
        if self.state.is_none() {
            event_loop.set_control_flow(ControlFlow::Wait);
            return;
        }
        let now = Instant::now();
        if !self.is_visible() {
            // Presentation is paused, but the scheduler still runs at the
            // configured rate. An uncapped window simulates at 60 Hz while
            // minimized instead of spinning the event loop.
            let wait = self
                .clock
                .next_frame_in(now)
                .unwrap_or(Duration::from_millis(16));
            if wait.is_zero() {
                self.frame(event_loop);
                let next = self
                    .clock
                    .next_frame_in(Instant::now())
                    .unwrap_or(Duration::from_millis(16));
                event_loop.set_control_flow(ControlFlow::WaitUntil(
                    Instant::now() + next.max(Duration::from_millis(1)),
                ));
            } else {
                event_loop.set_control_flow(ControlFlow::WaitUntil(now + wait));
            }
            return;
        }
        let window = self.state.as_ref().map(|state| Arc::clone(&state.window));
        match self.clock.next_frame_in(now) {
            None => {
                if let Some(window) = &window {
                    window.request_redraw();
                }
                event_loop.set_control_flow(ControlFlow::Poll);
            }
            Some(wait) if wait.is_zero() => {
                if let Some(window) = &window {
                    window.request_redraw();
                }
                event_loop.set_control_flow(ControlFlow::Poll);
            }
            Some(wait) => {
                event_loop.set_control_flow(ControlFlow::WaitUntil(now + wait));
            }
        }
    }
}

/// Presents the scene and prepared GUI overlay, retrying once after a lost
/// surface.
fn present_scene(state: &mut WindowState, snapshot: &RenderSnapshot) -> Result<(), PlayError> {
    let overlay = state.gui.submission();
    let world = state.gui.world_submission();
    let first = state.renderer.render_to_surface_with_overlay_and_world(
        snapshot,
        &state.surface,
        &state.config,
        Some(overlay),
        Some(&world),
    );
    match first {
        Ok(()) => Ok(()),
        Err(GpuError::Surface(message)) => {
            let size = state.window.inner_size();
            if size.width == 0 || size.height == 0 {
                return Err(PlayError::Gpu(GpuError::Surface(message)));
            }
            state.config = configure_surface(
                &state.surface,
                &state.adapter,
                state.renderer.device(),
                size.width,
                size.height,
            )?;
            state
                .renderer
                .render_to_surface_with_overlay_and_world(
                    snapshot,
                    &state.surface,
                    &state.config,
                    Some(overlay),
                    Some(&world),
                )
                .map_err(PlayError::Gpu)
        }
        Err(error) => Err(PlayError::Gpu(error)),
    }
}

/// Builds the client-settings options from one play invocation.
fn client_flag_options(options: &PlayOptions) -> engine::ClientFlagOptions {
    engine::ClientFlagOptions {
        place: options.place.clone(),
        content_dir: options.content_dir.clone(),
        content_cache_dir: options.content_cache_dir.clone(),
        client_version: options
            .client_version
            .clone()
            .unwrap_or_else(rbx_assets::ClientVersion::pinned),
        fetch: options.fetch_assets,
        command_line: options.flag_overrides.clone(),
    }
}

/// Builds a window, drains boot output and lets the loop run.
pub(crate) fn run_host(
    options: PlayOptions,
    host: Box<dyn PlayHost>,
    image_resolver: Option<Box<dyn ImageAssetResolver>>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<(), PlayError> {
    for warning in host.engine().core_gui_warnings() {
        writeln!(stderr, "warning: {warning}").map_err(PlayError::Output)?;
    }
    let mut app = WindowApp::new(options, host, image_resolver, stdout, stderr)?;
    // Boot output predates the first frame; stream it before the window loop
    // so an immediate close or a display failure loses nothing.
    app.drain_output()?;
    app.flush_audio_warnings()?;
    let event_loop = EventLoop::new().map_err(PlayError::Display)?;
    run_app(event_loop, &mut app)
}

/// Drives an already-created event loop over a new window.
fn run_host_on(
    options: PlayOptions,
    host: Box<dyn PlayHost>,
    image_resolver: Option<Box<dyn ImageAssetResolver>>,
    event_loop: EventLoop<()>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<(), PlayError> {
    for warning in host.engine().core_gui_warnings() {
        writeln!(stderr, "warning: {warning}").map_err(PlayError::Output)?;
    }
    let mut app = WindowApp::new(options, host, image_resolver, stdout, stderr)?;
    app.drain_output()?;
    app.flush_audio_warnings()?;
    run_app(event_loop, &mut app)
}

fn run_app(event_loop: EventLoop<()>, app: &mut WindowApp<'_>) -> Result<(), PlayError> {
    event_loop.set_control_flow(ControlFlow::Wait);
    let result = event_loop.run_app(app);
    // The normal exit paths already destroyed the window from inside a
    // callback. This clears a window left by an unexpected loop return while
    // `event_loop` is still in scope.
    app.destroy_window();
    if let Some(error) = app.error.take() {
        return Err(error);
    }
    result.map_err(PlayError::Display)
}

#[cfg(test)]
mod tests {
    use super::{AudioMode, PlayError, PlayOptions, WindowApp};
    use crate::client::host::{PlayHost, SessionClientView};
    use crate::engine::{PlaceClasses, Session};
    use rbx_dom::Dom;
    use rbx_variant::Variant;
    use std::io;
    use winit::event_loop::EventLoop;

    /// A place with a `Workspace` and a current `Camera`, but no content.
    fn camera_place() -> Dom {
        let dom = Dom::new(PlaceClasses::default());
        let root = dom.root();
        let workspace = root
            .get_service("Workspace")
            .expect("workspace lookup")
            .expect("workspace service");
        let camera = dom.new_instance("Camera").expect("camera instance");
        camera
            .set_parent(Some(&workspace))
            .expect("parent the camera");
        workspace
            .set_property("CurrentCamera", Variant::Ref(Some(camera.referent())))
            .expect("set the current camera");
        dom
    }

    /// Builds an event loop that may run on the test harness thread.
    ///
    /// winit requires the main thread by default on Linux; the test harness
    /// runs every test on a worker thread, so the X11 and Wayland backends are
    /// told to accept another thread. The production binary never needs this:
    /// it creates the loop on the main thread.
    #[cfg(any(
        target_os = "linux",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    fn test_event_loop() -> Result<EventLoop<()>, winit::error::EventLoopError> {
        use winit::platform::wayland::EventLoopBuilderExtWayland;
        use winit::platform::x11::EventLoopBuilderExtX11;
        let mut builder = EventLoop::builder();
        EventLoopBuilderExtX11::with_any_thread(&mut builder, true);
        EventLoopBuilderExtWayland::with_any_thread(&mut builder, true);
        builder.build()
    }

    #[cfg(any(
        target_os = "linux",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    #[test]
    #[ignore = "requires a window system (X11 or Wayland) and a GPU adapter"]
    fn windowed_client_opens_and_presents_one_frame() {
        let options = PlayOptions {
            place: "ignored".into(),
            width: 64,
            height: 64,
            fps_cap: 0,
            session_clients: 1,
            content_dir: None,
            fetch_assets: false,
            asset_cache_dir: "rbx-assets-cache".into(),
            user_id: None,
            content_packages: false,
            content_cache_dir: "rbx-corescripts-cache".into(),
            client_version: None,
            mute: true,
            audio: AudioMode::default(),
            audio_capture: None,
            corescripts_dir: None,
            corescripts_source: None,
            corescripts_origin: rbx_coregui::CoreScriptOrigin::default(),
            playerscripts: crate::engine::PlayerScriptsMode::default(),
            locale: "en-us".to_owned(),
            flag_overrides: Vec::new(),
            touch: false,
            credential_file: None,
            max_frames: Some(1),
        };
        let session = Session::new(camera_place(), 1, 1.0 / 60.0).expect("session");
        let event_loop = match test_event_loop() {
            Ok(event_loop) => event_loop,
            Err(error) => {
                eprintln!("skipping the window smoke test: no window system: {error}");
                return;
            }
        };
        let mut stdout = io::sink();
        let mut stderr = io::sink();
        let host: Box<dyn PlayHost> = Box::new(SessionClientView::new(session));
        let mut app =
            WindowApp::new(options, host, None, &mut stdout, &mut stderr).expect("window app");
        let run = event_loop.run_app(&mut app);
        if let Some(error) = app.error.take() {
            match error {
                PlayError::Display(_)
                | PlayError::Window(_)
                | PlayError::Gpu(_)
                | PlayError::Surface(_) => {
                    eprintln!("skipping the window smoke test: {error}");
                    return;
                }
                other => panic!("windowed client failed: {other}"),
            }
        }
        run.expect("event loop");
        assert_eq!(
            app.driver.frame_index(),
            1,
            "the host should present one frame"
        );
    }

    #[test]
    fn play_options_reject_unusable_values() {
        let base = PlayOptions {
            place: "a.rbxl".into(),
            width: 1280,
            height: 720,
            fps_cap: 60,
            session_clients: 1,
            content_dir: None,
            fetch_assets: false,
            asset_cache_dir: "rbx-assets-cache".into(),
            user_id: None,
            content_packages: false,
            content_cache_dir: "rbx-corescripts-cache".into(),
            client_version: None,
            mute: true,
            audio: AudioMode::default(),
            audio_capture: None,
            corescripts_dir: None,
            corescripts_source: None,
            corescripts_origin: rbx_coregui::CoreScriptOrigin::default(),
            playerscripts: crate::engine::PlayerScriptsMode::default(),
            locale: "en-us".to_owned(),
            flag_overrides: Vec::new(),
            touch: false,
            credential_file: None,
            max_frames: None,
        };
        assert!(base.validate().is_ok());
        assert!(
            PlayOptions {
                width: 0,
                ..base.clone()
            }
            .validate()
            .is_err()
        );
        assert!(
            PlayOptions {
                height: 0,
                ..base.clone()
            }
            .validate()
            .is_err()
        );
        assert!(
            PlayOptions {
                session_clients: 0,
                ..base
            }
            .validate()
            .is_err()
        );
    }
}
