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
use std::time::Instant;

use rbx_dom::DomError;
use rbx_math::Vector2;
use rbx_render::RenderSnapshot;
use rbx_render::gpu::{GpuError, GpuRenderer, OverlayError, configure_surface};
use rbx_render::text::TextError;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalSize};
use winit::error::{EventLoopError, OsError};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowAttributes, WindowId};

use super::audio_out::AudioOutput;
use super::frame::FrameDriver;
use super::host::{PlayHost, SessionClientView};
use super::input::InputTranslator;
use super::overlay::{GuiOverlay, ImageAssetResolver, NullImageResolver, StoreImageResolver};
use super::timing::{FrameCap, FrameClock};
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
    /// Whether official client content packages may be fetched on demand.
    pub content_packages: bool,
    /// Root that holds one directory per client version's packages.
    pub content_cache_dir: PathBuf,
    /// Deploy-hash override for the client packages.
    pub client_version: Option<rbx_assets::ClientVersion>,
    /// Mute the system audio output instead of opening a device.
    pub mute: bool,
    /// A user-supplied directory that replaces the embedded core scripts.
    ///
    /// `None` uses the original modules in `rbx-corescripts`.
    pub corescripts_dir: Option<PathBuf>,
    /// Roblox's Studio source-package root to run instead of the fallback.
    pub corescripts_source: Option<PathBuf>,
    /// Where the modules the Studio package omits come from.
    pub corescripts_origin: rbx_coregui::CoreScriptOrigin,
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
            Self::Overlay(error) => write!(formatter, "GUI overlay failed: {error}"),
            Self::Dom(error) => write!(formatter, "instance tree error: {error}"),
            Self::Output(error) => write!(formatter, "writing host output failed: {error}"),
            Self::Content(error) => write!(formatter, "{error}"),
            Self::Service(error) => write!(formatter, "service backend error: {error}"),
            Self::InputScript(error) => write!(formatter, "scripted input: {error}"),
            Self::Capture(error) => write!(formatter, "frame capture failed: {error}"),
        }
    }
}

impl std::error::Error for PlayError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Config(_) | Self::LiveClosed | Self::InputScript(_) | Self::Capture(_) => None,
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
    engine::install_player_module_template(&loaded.dom)?;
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
    let config = ContentConfig::resolve(&options.place, options.content_dir.clone())?
        .with_remote(RemoteConfig::new(
            options.fetch_assets,
            options.asset_cache_dir.clone(),
        ))
        .with_client_packages(packages);
    let content = std::rc::Rc::new(std::cell::RefCell::new(ContentHost::new(&config)?));
    if let (Some(boot), Some(start)) = (boot.as_deref_mut(), start) {
        boot.content += start.elapsed();
    }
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
            client.set_touchscreen_capability(options.touch);
        },
        boot.as_deref_mut().map(|boot| &mut boot.session_detail),
    )?;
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
    let loaded = engine::load_place_file(&options.place)?;
    engine::install_player_module_template(&loaded.dom)?;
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
    let mut session = Session::with_content_and_setups(
        loaded.dom,
        options.session_clients,
        SESSION_DELTA,
        content,
        |_| {},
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
            client.set_touchscreen_capability(options.touch);
        },
    )?;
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
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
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
    ) -> Self {
        let clock = FrameClock::new(FrameCap::new(options.fps_cap));
        let audio = AudioOutput::new(options.mute);
        let driver = FrameDriver::new(Vector2::new(options.width as f32, options.height as f32));
        Self {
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
            stdout,
            stderr,
            error: None,
        }
    }

    /// Records the first fatal error and leaves the event loop.
    fn fail(&mut self, event_loop: &ActiveEventLoop, error: PlayError) {
        if self.error.is_none() {
            self.error = Some(error);
        }
        event_loop.exit();
    }

    /// Creates the window and every GPU object attached to it.
    fn create_window(&mut self, event_loop: &ActiveEventLoop) -> Result<(), PlayError> {
        let attributes = WindowAttributes::default()
            .with_title("rustblox")
            .with_inner_size(LogicalSize::new(self.options.width, self.options.height));
        let window = Arc::new(
            event_loop
                .create_window(attributes)
                .map_err(PlayError::Window)?,
        );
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
        let logical = physical.to_logical::<f32>(scale_factor);
        self.state = Some(WindowState {
            window,
            surface,
            adapter,
            config,
            renderer,
            gui,
            scale_factor,
            viewport: Vector2::new(logical.width.max(1.0), logical.height.max(1.0)),
        });
        self.apply_client_size()?;
        self.refresh_gui()
    }

    /// Reconfigures the surface for a new physical size and refreshes the
    /// client viewport.
    fn resize(&mut self, event_loop: &ActiveEventLoop, size: PhysicalSize<u32>) {
        if size.width == 0 || size.height == 0 {
            return;
        }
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
        let logical = physical.to_logical::<f32>(state.scale_factor);
        let viewport = Vector2::new(logical.width.max(1.0), logical.height.max(1.0));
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
        self.audio.pump(|frames| {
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
            event_loop.exit();
            return;
        }
        if let Some(limit) = self.options.max_frames
            && self.driver.frame_index() >= limit
        {
            event_loop.exit();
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
        let Some(state) = self.state.as_ref() else {
            return;
        };
        if state.window.id() != window_id {
            return;
        }
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => self.resize(event_loop, size),
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.translator.set_scale_factor(scale_factor);
                let scale_factor = self.translator.scale_factor();
                if let Some(state) = self.state.as_mut() {
                    state.scale_factor = scale_factor;
                }
                if let Some(size) = self.state.as_ref().map(|state| state.window.inner_size()) {
                    self.resize(event_loop, size);
                }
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
        let Some(state) = self.state.as_ref() else {
            event_loop.set_control_flow(ControlFlow::Wait);
            return;
        };
        match self.clock.next_frame_in(Instant::now()) {
            None => {
                state.window.request_redraw();
                event_loop.set_control_flow(ControlFlow::Poll);
            }
            Some(wait) if wait.is_zero() => {
                state.window.request_redraw();
                event_loop.set_control_flow(ControlFlow::Poll);
            }
            Some(wait) => {
                event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + wait));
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
    let mut app = WindowApp::new(options, host, image_resolver, stdout, stderr);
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
    let mut app = WindowApp::new(options, host, image_resolver, stdout, stderr);
    app.drain_output()?;
    app.flush_audio_warnings()?;
    run_app(event_loop, &mut app)
}

fn run_app(event_loop: EventLoop<()>, app: &mut WindowApp<'_>) -> Result<(), PlayError> {
    event_loop.set_control_flow(ControlFlow::Wait);
    let result = event_loop.run_app(app);
    if let Some(error) = app.error.take() {
        return Err(error);
    }
    result.map_err(PlayError::Display)
}

#[cfg(test)]
mod tests {
    use super::{PlayError, PlayOptions, WindowApp};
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
            content_packages: false,
            content_cache_dir: "rbx-corescripts-cache".into(),
            client_version: None,
            mute: true,
            corescripts_dir: None,
            corescripts_source: None,
            corescripts_origin: rbx_coregui::CoreScriptOrigin::default(),
            locale: "en-us".to_owned(),
            flag_overrides: Vec::new(),
            touch: false,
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
        let mut app = WindowApp::new(options, host, None, &mut stdout, &mut stderr);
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
            content_packages: false,
            content_cache_dir: "rbx-corescripts-cache".into(),
            client_version: None,
            mute: true,
            corescripts_dir: None,
            corescripts_source: None,
            corescripts_origin: rbx_coregui::CoreScriptOrigin::default(),
            locale: "en-us".to_owned(),
            flag_overrides: Vec::new(),
            touch: false,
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
