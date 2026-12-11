//! The winit window host for one in-process client session.
//!
//! `player play` loads a place into a [`Session`] with one client and shows
//! client 1 in a winit window. Each rendered frame:
//!
//! 1. starts the real-time clock and gets the measured inter-frame delta;
//! 2. advances the server and then every client by that delta, which runs the
//!    scheduler order of `docs/spec/frame-pipeline.md`;
//! 3. queues the window's translated input for client 1 before its frame;
//! 4. builds the immutable render snapshot with
//!    [`crate::engine::build_snapshot`] and presents it through
//!    `rbx-render`'s wgpu backend.
//!
//! The host contains no GUI drawing. [`GuiOverlayRenderer`] is the single seam
//! where the 2D overlay pass in [`rbx_render::gpu`] (`OverlayDrawList`,
//! `OverlayFrame` and `OverlayPass`) can be composited before the surface is
//! presented; without an installed overlay the scene pass presents alone.

use std::fmt;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use rbx_dom::DomError;
use rbx_math::Vector2;
use rbx_render::gpu::{GpuError, GpuRenderer, configure_surface};
use rbx_render::{QualityLevel, RenderSnapshot, Viewport};
use rbx_script::OutputKind;
use rbx_variant::Variant;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalSize};
use winit::error::{EventLoopError, OsError};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowAttributes, WindowId};

use super::input::InputTranslator;
use super::timing::{FrameCap, FrameClock};
use crate::engine::{self, Engine, EngineError, SceneSettings, Session, SessionError};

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
    pub place: PathBuf,
    /// Initial window client width in logical pixels.
    pub width: u32,
    /// Initial window client height in logical pixels.
    pub height: u32,
    /// Frame-rate cap; `0` means uncapped.
    pub fps_cap: u32,
    /// Client contexts to join at least one in-process server.
    pub session_clients: usize,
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
    /// No window system is available, or the event loop failed.
    Display(EventLoopError),
    /// The window could not be created.
    Window(OsError),
    /// The window surface could not be created.
    Surface(wgpu::CreateSurfaceError),
    /// GPU setup, a render target or the surface failed.
    Gpu(GpuError),
    /// Writing the client viewport back to the tree failed.
    Dom(DomError),
    /// Writing host output failed.
    Output(io::Error),
}

impl fmt::Display for PlayError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(message) => formatter.write_str(message),
            Self::Engine(error) => write!(formatter, "{error}"),
            Self::Session(error) => write!(formatter, "{error}"),
            Self::Display(error) => write!(formatter, "could not open a window system: {error}"),
            Self::Window(error) => write!(formatter, "could not create the client window: {error}"),
            Self::Surface(error) => {
                write!(formatter, "could not create the window surface: {error}")
            }
            Self::Gpu(error) => write!(formatter, "GPU setup or rendering failed: {error}"),
            Self::Dom(error) => write!(formatter, "instance tree error: {error}"),
            Self::Output(error) => write!(formatter, "writing host output failed: {error}"),
        }
    }
}

impl std::error::Error for PlayError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Config(_) => None,
            Self::Engine(error) => Some(error),
            Self::Session(error) => Some(error),
            Self::Display(error) => Some(error),
            Self::Window(error) => Some(error),
            Self::Surface(error) => Some(error),
            Self::Gpu(error) => Some(error),
            Self::Dom(error) => Some(error),
            Self::Output(error) => Some(error),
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

/// One frame's inputs for a GUI overlay pass.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GuiOverlayFrame {
    /// Monotonic client render counter.
    pub frame_index: u64,
    /// Real inter-frame seconds.
    pub frame_delta: f32,
    /// Client viewport in logical pixels.
    pub viewport: Vector2,
    /// Physical pixels per logical pixel.
    pub device_scale: f64,
}

/// The GUI overlay pass seam.
///
/// The window host draws no GUI itself. A backend that builds an
/// [`rbx_render::gpu::OverlayDrawList`] and encodes it with
/// [`rbx_render::gpu::OverlayPass`] implements this trait and is installed
/// through [`run_play_with_gui_overlay`]. The host calls it from the single
/// call site where a frame reaches the window surface, so the scene and
/// overlay share one surface acquisition and present.
pub trait GuiOverlayRenderer: fmt::Debug {
    /// Presents the scene and the GUI layer for one frame.
    ///
    /// Implementations own the whole present so the overlay is composited
    /// before the surface texture is presented.
    fn present_frame(
        &mut self,
        renderer: &mut GpuRenderer,
        snapshot: &RenderSnapshot,
        surface: &wgpu::Surface<'_>,
        config: &wgpu::SurfaceConfiguration,
        frame: &GuiOverlayFrame,
    ) -> Result<(), GpuError>;
}

/// Presents one frame, with or without the GUI overlay.
///
/// This is the GUI seam's only call site. Without an installed overlay the
/// scene snapshot is presented directly, which is the complete current
/// behaviour.
fn present_frame(
    renderer: &mut GpuRenderer,
    overlay: Option<&mut (dyn GuiOverlayRenderer + 'static)>,
    snapshot: &RenderSnapshot,
    surface: &wgpu::Surface<'_>,
    config: &wgpu::SurfaceConfiguration,
    frame: &GuiOverlayFrame,
) -> Result<(), GpuError> {
    match overlay {
        Some(overlay) => overlay.present_frame(renderer, snapshot, surface, config, frame),
        None => renderer.render_to_surface(snapshot, surface, config),
    }
}

/// Runs `player play`: loads the place, builds the in-process session and
/// opens the window.
pub fn run_play(
    options: PlayOptions,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<(), PlayError> {
    run_play_with_gui_overlay(options, None, stdout, stderr)
}

/// Runs `player play` with an installed GUI overlay backend.
pub fn run_play_with_gui_overlay(
    options: PlayOptions,
    overlay: Option<Box<dyn GuiOverlayRenderer>>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<(), PlayError> {
    options.validate()?;
    let loaded = engine::load_place_file(&options.place)?;
    let session = Session::new(loaded.dom, options.session_clients, SESSION_DELTA)?;
    run_session(options, session, overlay, stdout, stderr, None)
}

/// The GPU resources owned by one live window.
struct WindowState {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    adapter: wgpu::Adapter,
    config: wgpu::SurfaceConfiguration,
    renderer: GpuRenderer,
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

/// The winit application that owns the session and presents frames.
struct WindowApp<'a> {
    options: PlayOptions,
    session: Session,
    translator: InputTranslator,
    clock: FrameClock,
    pending: Vec<rbx_input::HostEvent>,
    state: Option<WindowState>,
    overlay: Option<Box<dyn GuiOverlayRenderer>>,
    stdout: &'a mut dyn Write,
    stderr: &'a mut dyn Write,
    frame_index: u64,
    /// Test hook: stop after this many presented frames.
    max_frames: Option<u64>,
    error: Option<PlayError>,
}

impl<'a> WindowApp<'a> {
    fn new(
        options: PlayOptions,
        session: Session,
        overlay: Option<Box<dyn GuiOverlayRenderer>>,
        stdout: &'a mut dyn Write,
        stderr: &'a mut dyn Write,
        max_frames: Option<u64>,
    ) -> Self {
        let clock = FrameClock::new(FrameCap::new(options.fps_cap));
        Self {
            options,
            session,
            translator: InputTranslator::new(1.0),
            clock,
            pending: Vec::new(),
            state: None,
            overlay,
            stdout,
            stderr,
            frame_index: 0,
            max_frames,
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
        self.translator = InputTranslator::new(scale_factor);
        let scale_factor = self.translator.scale_factor();
        let logical = physical.to_logical::<f32>(scale_factor);
        self.state = Some(WindowState {
            window,
            surface,
            adapter,
            config,
            renderer,
            scale_factor,
            viewport: Vector2::new(logical.width.max(1.0), logical.height.max(1.0)),
        });
        self.apply_client_size()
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
        if let Err(error) = self.apply_client_size() {
            self.fail(event_loop, error);
        }
    }

    /// Writes the client-area size into every client consumer and the current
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
        state.viewport = Vector2::new(logical.width.max(1.0), logical.height.max(1.0));
        let size = state.viewport;
        if let Some(client) = self.session.client_mut(0) {
            client.set_client_size(size);
        }
        if let Some(client) = self.session.client(0) {
            write_camera_viewport(client, size)?;
        }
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
        let frame_delta = delta as f32;

        let pending = std::mem::take(&mut self.pending);
        self.session.server_mut().advance(delta);
        if let Some(client) = self.session.client_mut(0) {
            if !pending.is_empty() {
                client.push_input(pending);
            }
            client.advance(delta);
        }
        for index in 1..self.session.client_count() {
            if let Some(client) = self.session.client_mut(index) {
                client.advance(delta);
            }
        }

        let frame_index = self.frame_index;
        let presented = {
            let Some(state) = self.state.as_mut() else {
                return;
            };
            let settings = SceneSettings {
                frame_index,
                frame_delta,
                viewport: Viewport::new(state.viewport),
                quality: QualityLevel::AUTOMATIC,
            };
            let snapshot = self
                .session
                .client(0)
                .and_then(|client| engine::build_snapshot(&client.context().dom(), &settings));
            match snapshot {
                Some(snapshot) => {
                    let frame = GuiOverlayFrame {
                        frame_index,
                        frame_delta,
                        viewport: state.viewport,
                        device_scale: state.scale_factor,
                    };
                    present_scene(state, self.overlay.as_deref_mut(), &snapshot, &frame)
                }
                None => Ok(()),
            }
        };
        if let Err(error) = presented {
            self.fail(event_loop, error);
            return;
        }

        self.frame_index += 1;
        if let Err(error) = self.drain_output() {
            self.fail(event_loop, error);
            return;
        }
        if let Some(limit) = self.max_frames
            && self.frame_index >= limit
        {
            event_loop.exit();
        }
    }

    /// Writes the session's fresh output and error records.
    fn drain_output(&mut self) -> Result<(), PlayError> {
        for record in &self.session.take_outputs() {
            match record.kind {
                OutputKind::Print => {
                    writeln!(self.stdout, "[{}] {}", record.context, record.text)
                        .map_err(PlayError::Output)?;
                }
                OutputKind::Warn => {
                    writeln!(self.stderr, "warning: [{}] {}", record.context, record.text)
                        .map_err(PlayError::Output)?;
                }
            }
        }
        for record in &self.session.take_errors() {
            writeln!(
                self.stderr,
                "error: [{}] {}",
                record.context, record.record.message
            )
            .map_err(PlayError::Output)?;
            let trace = record.record.trace.trim_end();
            if !trace.is_empty() {
                writeln!(self.stderr, "{trace}").map_err(PlayError::Output)?;
            }
        }
        for (context, error) in &self.session.take_network_errors() {
            writeln!(self.stderr, "warning: [{context}] network: {error}")
                .map_err(PlayError::Output)?;
        }
        Ok(())
    }
}

impl ApplicationHandler for WindowApp<'_> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_some() || self.error.is_some() {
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

/// Presents one snapshot, retrying once after a lost surface.
fn present_scene(
    state: &mut WindowState,
    mut overlay: Option<&mut (dyn GuiOverlayRenderer + 'static)>,
    snapshot: &RenderSnapshot,
    frame: &GuiOverlayFrame,
) -> Result<(), PlayError> {
    let first = present_frame(
        &mut state.renderer,
        overlay.as_deref_mut(),
        snapshot,
        &state.surface,
        &state.config,
        frame,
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
            present_frame(
                &mut state.renderer,
                overlay,
                snapshot,
                &state.surface,
                &state.config,
                frame,
            )
            .map_err(PlayError::Gpu)
        }
        Err(error) => Err(PlayError::Gpu(error)),
    }
}

/// Writes `Camera.ViewportSize` for the workspace's current camera.
///
/// `ViewportSize` is read-only to scripts, so this is an engine-side update
/// through [`rbx_dom::Instance::load_property`]; script reads and
/// `GetPropertyChangedSignal` still observe it. A tree without a `Workspace`
/// or a current camera is not an error: the place may legitimately not render.
fn write_camera_viewport(engine: &Engine, size: Vector2) -> Result<(), PlayError> {
    let dom = engine.context().dom();
    let root = dom.root();
    let Some(workspace) = root.find_service("Workspace").map_err(PlayError::Dom)? else {
        return Ok(());
    };
    let Some(Variant::Ref(Some(referent))) = workspace.get_property("CurrentCamera") else {
        return Ok(());
    };
    let Some(camera) = dom.instance(referent) else {
        return Ok(());
    };
    if camera.class_name() != "Camera" {
        return Ok(());
    }
    camera
        .load_property("ViewportSize", Variant::Vector2(size))
        .map_err(PlayError::Dom)
}

/// Builds and runs one window event loop over an already-built session.
fn run_session(
    options: PlayOptions,
    session: Session,
    overlay: Option<Box<dyn GuiOverlayRenderer>>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
    max_frames: Option<u64>,
) -> Result<(), PlayError> {
    let mut app = WindowApp::new(options, session, overlay, stdout, stderr, max_frames);
    // Boot output predates the first frame; stream it before the window loop
    // so an immediate close or a display failure loses nothing.
    app.drain_output()?;
    let event_loop = EventLoop::new().map_err(PlayError::Display)?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let result = event_loop.run_app(&mut app);
    if let Some(error) = app.error.take() {
        return Err(error);
    }
    result.map_err(PlayError::Display)
}

#[cfg(test)]
mod tests {
    use super::{PlayError, PlayOptions, WindowApp, write_camera_viewport};
    use crate::engine::{Engine, PlaceClasses, Session};
    use rbx_dom::Dom;
    use rbx_math::Vector2;
    use rbx_script::ScriptContextKind;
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
        let mut app = WindowApp::new(options, session, None, &mut stdout, &mut stderr, Some(1));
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
        assert_eq!(app.frame_index, 1, "the host should present one frame");
    }

    #[test]
    fn a_resize_writes_the_current_camera_viewport_size() {
        let engine = Engine::new(camera_place(), ScriptContextKind::Client).expect("engine");
        write_camera_viewport(&engine, Vector2::new(800.0, 600.0)).expect("viewport write");
        let dom = engine.context().dom();
        let workspace = dom
            .root()
            .find_service("Workspace")
            .expect("workspace lookup")
            .expect("workspace service");
        let Some(Variant::Ref(Some(referent))) = workspace.get_property("CurrentCamera") else {
            panic!("the current camera disappeared");
        };
        let camera = dom.instance(referent).expect("camera");
        assert_eq!(
            camera.get_property("ViewportSize"),
            Some(Variant::Vector2(Vector2::new(800.0, 600.0)))
        );
    }

    #[test]
    fn a_place_without_a_camera_accepts_a_viewport_write() {
        let dom = Dom::new(PlaceClasses::default());
        dom.root()
            .get_service("Workspace")
            .expect("workspace lookup")
            .expect("workspace service");
        let engine = Engine::new(dom, ScriptContextKind::Client).expect("engine");
        write_camera_viewport(&engine, Vector2::new(320.0, 200.0)).expect("no camera is fine");
    }

    #[test]
    fn play_options_reject_unusable_values() {
        let base = PlayOptions {
            place: "a.rbxl".into(),
            width: 1280,
            height: 720,
            fps_cap: 60,
            session_clients: 1,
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
