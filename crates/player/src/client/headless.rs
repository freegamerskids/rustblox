//! The offscreen `player play --headless` front end.
//!
//! The headless runner drives the same [`PlayHost`] and [`FrameDriver`] the
//! window runner uses: the in-process server and client sessions, core scripts,
//! GUI layout, physics, scene building, the render passes and the overlay all
//! run exactly as they do for a window. Only the presentation target differs:
//! frames render into `rbx-render`'s offscreen display texture and captures are
//! read back as RGBA8 PNG files. No window, display server or surface is
//! created, so the command works with `DISPLAY` and `WAYLAND_DISPLAY` unset.
//!
//! Input comes from an `InputScript` timeline. Each scripted event is turned
//! into the winit event the window would deliver and passed through
//! [`crate::client::input::InputTranslator`], so it reaches `UserInputService`,
//! `ContextActionService`, `GuiService` and focused `TextBox`es by the same path
//! as keyboard and mouse hardware. The scheduler advances by a fixed `dt`, so
//! the same script and place produce the same frames on the same adapter.
//!
//! Captures:
//!
//! - `--capture <frame>:<path.png>` captures that zero-based frame;
//! - `--capture-every <N>` captures frames `0, N, 2N, …` into `--capture-dir`;
//! - `--capture-on-input-mark` captures a `mark <name>` line as
//!   `<capture-dir>/<name>.png`.
//!
//! A capture reads back the same final image the window presents: the scene
//! after post-processing and tonemapping, with the 2D GUI overlay encoded on
//! top.

use std::io::Write;
use std::path::{Path, PathBuf};

use rbx_math::Vector2;
use rbx_render::gpu::{GpuOptions, GpuRenderer, open_default_device};
use winit::dpi::PhysicalPosition;
use winit::event::{DeviceId, ElementState, Ime, MouseScrollDelta, TouchPhase, WindowEvent};
use winit::keyboard::PhysicalKey;

use super::audio_out::AudioOutput;
use super::frame::{FrameDriver, FrameProfile};
use super::host::{PlayHost, SessionClientView};
use super::input::{InputTranslator, key_event};
use super::input_script::{InputScript, KeyAction, MouseLockAction, ScheduledEvent, ScriptEvent};
use super::overlay::{GuiOverlay, ImageAssetResolver, NullImageResolver, StoreImageResolver};
use super::runner::{PlayError, PlayOptions, build_play_session_profiled};
use crate::engine::{BootPhases, ServicesConfig};

/// How a headless run decides when to stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadlessLimit {
    /// Render exactly this many frames.
    Frames(u64),
    /// Render through the last frame named by the input script and the
    /// requested captures.
    UntilInputDone,
}

/// One explicitly requested frame capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadlessCapture {
    /// Zero-based frame index.
    pub frame: u64,
    /// Destination PNG path.
    pub path: PathBuf,
}

/// Options for `player play --headless`.
#[derive(Debug, Clone, PartialEq)]
pub struct HeadlessOptions {
    /// Offscreen render size in physical pixels.
    pub size: (u32, u32),
    /// When to stop.
    pub limit: HeadlessLimit,
    /// Fixed scheduler timestep in seconds.
    pub dt: f64,
    /// Scripted input timeline, if any.
    pub input_script: Option<PathBuf>,
    /// Explicit frame captures.
    pub captures: Vec<HeadlessCapture>,
    /// Capture every Nth frame, starting at frame zero.
    pub capture_every: Option<u64>,
    /// Directory for `--capture-every` and mark captures.
    pub capture_dir: Option<PathBuf>,
    /// Capture each `mark` line from the input script.
    pub capture_on_input_mark: bool,
    /// Print a per-frame phase timing table.
    pub profile_frames: bool,
    /// Mixer output backend; `Null` renders the mix without a device.
    pub audio: super::audio_out::AudioMode,
    /// Record the mixer's stereo output to this WAV file.
    pub audio_capture: Option<PathBuf>,
}

impl HeadlessOptions {
    /// Rejects values the headless runner cannot honour.
    pub fn validate(&self) -> Result<(), PlayError> {
        if self.size.0 == 0 || self.size.1 == 0 {
            return Err(PlayError::Config(
                "the headless size must be at least one pixel".to_owned(),
            ));
        }
        if !self.dt.is_finite() || self.dt <= 0.0 {
            return Err(PlayError::Config(
                "the headless timestep must be a finite positive number of seconds".to_owned(),
            ));
        }
        if self.capture_every == Some(0) {
            return Err(PlayError::Config(
                "--capture-every requires a positive frame interval".to_owned(),
            ));
        }
        if self.capture_on_input_mark && self.input_script.is_none() {
            return Err(PlayError::Config(
                "--capture-on-input-mark requires --input-script".to_owned(),
            ));
        }
        if self.limit == HeadlessLimit::UntilInputDone && self.input_script.is_none() {
            return Err(PlayError::Config(
                "--until-input-done requires --input-script".to_owned(),
            ));
        }
        if let HeadlessLimit::Frames(frames) = self.limit
            && let Some(capture) = self.captures.iter().find(|capture| capture.frame >= frames)
        {
            return Err(PlayError::Config(format!(
                "capture frame {} is outside a {frames}-frame run",
                capture.frame
            )));
        }
        for capture in &self.captures {
            if capture.path.as_os_str().is_empty() {
                return Err(PlayError::Config(
                    "a capture path cannot be empty".to_owned(),
                ));
            }
        }
        if self
            .audio_capture
            .as_ref()
            .is_some_and(|path| path.as_os_str().is_empty())
        {
            return Err(PlayError::Config(
                "--audio-capture needs a file path".to_owned(),
            ));
        }
        Ok(())
    }

    /// The directory mark and interval captures use.
    fn output_dir(&self) -> PathBuf {
        self.capture_dir
            .clone()
            .unwrap_or_else(|| PathBuf::from("target/headless"))
    }
}

/// One capture the run produced, or would have produced on a CPU-only path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadlessCaptureRecord {
    /// Zero-based frame index.
    pub frame: u64,
    /// Destination PNG path.
    pub path: PathBuf,
    /// Whether pixel data was rendered and the file written. This is false for
    /// the GPU-free test path and for an empty `--frames 0` run.
    pub written: bool,
}

/// What a headless run did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct HeadlessReport {
    /// Frames advanced and (when a renderer was present) rendered.
    pub frames: u64,
    /// Capture records in frame order.
    pub captures: Vec<HeadlessCaptureRecord>,
}

/// Runs `player play --headless`: loads the place, boots the same session as
/// the windowed client and renders the scripted timeline offscreen.
pub fn run_play_headless(
    options: PlayOptions,
    services: Option<ServicesConfig>,
    headless: HeadlessOptions,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<(), PlayError> {
    options.validate()?;
    headless.validate()?;
    let boot_start = std::time::Instant::now();
    let mut boot_phases = headless.profile_frames.then(BootPhases::default);
    let (session, resolver) =
        build_play_session_profiled(&options, services, boot_phases.as_mut())?;
    let boot = boot_start.elapsed();
    if let Some(phases) = boot_phases {
        let s = |duration: std::time::Duration| duration.as_secs_f64();
        writeln!(
            stdout,
            "profile: boot {:.3} s (place {:.3}, player module {:.3}, content {:.3}, \
             localizations {:.3}, flags {:.3}, fonts {:.3})",
            s(boot),
            s(phases.place_load),
            s(phases.player_module),
            s(phases.content),
            s(phases.localizations),
            s(phases.client_flags),
            s(phases.fonts)
        )
        .map_err(PlayError::Output)?;
        let detail = phases.session_detail;
        writeln!(
            stdout,
            "profile:   session {:.3} (server boot {:.3} [core {:.3}, scripts {:.3}], \
             snapshots {:.3}, replicas {:.3}, clients {:.3}, client boot {:.3} [core {:.3}: \
             load {:.3}, tree {:.3}; scripts {:.3}])",
            s(phases.session),
            s(detail.server_boot.player_module
                + detail.server_boot.localizations
                + detail.server_boot.core_scripts
                + detail.server_boot.scripts),
            s(detail.server_boot.core_scripts),
            s(detail.server_boot.scripts),
            s(detail.snapshots),
            s(detail.replicas),
            s(detail.clients),
            s(detail.client_boot.player_module
                + detail.client_boot.localizations
                + detail.client_boot.core_scripts
                + detail.client_boot.scripts),
            s(detail.client_boot.core_scripts),
            s(detail.client_boot.core_source_load),
            s(detail.client_boot.core_tree_install),
            s(detail.client_boot.scripts)
        )
        .map_err(PlayError::Output)?;
    }
    let host: Box<dyn PlayHost> = Box::new(SessionClientView::new(session));
    let mut renderer = open_headless_renderer()?;
    run_headless_host(
        host,
        Some(resolver),
        headless,
        Some(&mut renderer),
        stdout,
        stderr,
    )
    .map(|_| ())
}

/// Runs `player join --headless`: offscreen frames over a joined live client.
///
/// The live client already owns its replica and script host; this installs the
/// package fonts, resolves GUI images through its content host and drives the
/// same offscreen loop [`run_play_headless`] uses. Input, captures and stop
/// conditions are identical, so a live capture and a local capture of the same
/// place use the same code path.
pub fn run_join_headless(
    mut client: crate::engine::live::LiveClient,
    options: HeadlessOptions,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<HeadlessReport, PlayError> {
    options.validate()?;
    client.install_package_fonts();
    let resolver: Option<Box<dyn ImageAssetResolver>> = client
        .content()
        .map(|host| Box::new(StoreImageResolver::new(host.clone())) as Box<dyn ImageAssetResolver>);
    let mut renderer = open_headless_renderer()?;
    run_headless_host(
        Box::new(client),
        resolver,
        options,
        Some(&mut renderer),
        stdout,
        stderr,
    )
}

/// Opens the display-free wgpu adapter and device.
pub(crate) fn open_headless_renderer() -> Result<GpuRenderer, PlayError> {
    let (device, queue) = open_default_device(&GpuOptions {
        label: "rustblox player headless".to_owned(),
        ..GpuOptions::default()
    })?;
    Ok(GpuRenderer::new(device, queue))
}

/// Drives one host without a window.
///
/// `renderer` is `None` for the GPU-free test path: the scheduler, input,
/// GUI layout and capture bookkeeping still run, but no pixels are rendered or
/// written. The window front end never calls this; the public
/// [`run_play_headless`] supplies the offscreen renderer.
pub(crate) fn run_headless_host(
    mut host: Box<dyn PlayHost>,
    resolver: Option<Box<dyn ImageAssetResolver>>,
    options: HeadlessOptions,
    mut renderer: Option<&mut GpuRenderer>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<HeadlessReport, PlayError> {
    options.validate()?;
    for warning in host.engine().core_gui_warnings() {
        writeln!(stderr, "warning: {warning}").map_err(PlayError::Output)?;
    }
    let resolver = resolver.unwrap_or_else(|| Box::new(NullImageResolver));
    let mut gui = match host.gui_font() {
        Some(fonts) => GuiOverlay::with_fonts(resolver, fonts.as_ref().clone())?,
        None => GuiOverlay::new(resolver)?,
    };
    if let Some(reason) = gui.fallback_reason() {
        writeln!(stderr, "warning: {reason}").map_err(PlayError::Output)?;
    }

    let script = match &options.input_script {
        Some(path) => Some(InputScript::from_path(path).map_err(PlayError::InputScript)?),
        None => None,
    };
    let scheduled = script
        .as_ref()
        .map_or_else(Vec::new, |script| script.schedule(options.dt));
    let end_frame = plan_end_frame(&options, &scheduled)?;

    let mut driver = FrameDriver::new(Vector2::new(options.size.0 as f32, options.size.1 as f32));
    driver.set_viewport(
        host.as_mut(),
        Vector2::new(options.size.0 as f32, options.size.1 as f32),
    )?;
    let mut audio = AudioOutput::new(true, options.audio, options.audio_capture.clone())
        .map_err(PlayError::AudioCapture)?;

    let mut translator = InputTranslator::new(1.0);
    let mut cursor = 0usize;
    let mut mouse_lock_release: Option<u64> = None;
    let mut size = options.size;
    let mut report = HeadlessReport::default();
    let mut profiles: Vec<FrameProfile> = Vec::new();
    if options.profile_frames {
        let dom = host.engine().context().dom();
        let instances = dom.root().descendants().len();
        let layers = crate::engine::collect_screen_guis(&crate::engine::player_gui_roots(&dom));
        let gui_instances: usize = layers.iter().map(|layer| layer.descendants().len()).sum();
        writeln!(
            stdout,
            "profile: DataModel instances {instances}, ScreenGui layers {}, GUI instances {gui_instances}",
            layers.len()
        )
        .map_err(PlayError::Output)?;
    }

    for frame in 0..end_frame {
        let mut pending = Vec::new();
        let mut marks = Vec::new();

        if mouse_lock_release == Some(frame) {
            mouse_lock_release = None;
            if let Some(event) = key_event(
                PhysicalKey::Code(winit::keyboard::KeyCode::ShiftLeft),
                ElementState::Released,
                false,
            ) {
                pending.push(event);
            }
        }

        while cursor < scheduled.len() && scheduled[cursor].frame == frame {
            let scheduled_event = &scheduled[cursor];
            cursor += 1;
            match &scheduled_event.event {
                ScriptEvent::Resize { width, height } => {
                    size = (*width, *height);
                    driver
                        .set_viewport(host.as_mut(), Vector2::new(*width as f32, *height as f32))?;
                }
                ScriptEvent::Mark { name } => marks.push(name.clone()),
                ScriptEvent::MouseLock { action } => {
                    let current = host
                        .engine()
                        .player_controller()
                        .map(|controller| controller.camera().mouse_locked());
                    let press = match action {
                        MouseLockAction::Toggle => true,
                        MouseLockAction::On => current != Some(true),
                        MouseLockAction::Off => current != Some(false),
                    };
                    if press {
                        if let Some(event) = key_event(
                            PhysicalKey::Code(winit::keyboard::KeyCode::ShiftLeft),
                            ElementState::Pressed,
                            false,
                        ) {
                            pending.push(event);
                        }
                        mouse_lock_release = Some(frame.saturating_add(1));
                    }
                }
                other => {
                    if let Some(event) = translate_script_event(other, &mut translator) {
                        pending.push(event);
                    }
                }
            }
        }

        let mut profile = options.profile_frames.then(FrameProfile::default);
        let frame_start = profile.as_ref().map(|_| std::time::Instant::now());
        let driven = {
            let font = gui.font();
            driver.advance_profiled(host.as_mut(), options.dt, pending, font, profile.as_mut())?
        };
        audio.pump(options.dt, |frames| {
            host.engine_mut().render_audio_stereo(frames)
        });
        host.health()?;
        let overlay_start = profile.as_ref().map(|_| std::time::Instant::now());
        gui.prepare(
            &driven.gui.draw_list,
            &driven.gui.image_owners,
            1.0,
            Vector2::new(size.0 as f32, size.1 as f32),
        )?;
        gui.prepare_world(&driven.gui.world_layers, 1.0)?;
        if let Some(renderer) = renderer.as_deref_mut() {
            gui.upload_images(renderer)?;
        }
        if let (Some(profile), Some(start)) = (profile.as_mut(), overlay_start) {
            profile.overlay += start.elapsed();
        }

        let paths = capture_paths(&options, frame, &marks);
        let snapshot_start = profile.as_ref().map(|_| std::time::Instant::now());
        let snapshot = driven.input.build();
        if let (Some(profile), Some(start)) = (profile.as_mut(), snapshot_start) {
            profile.snapshot += start.elapsed();
        }
        if let Some(renderer) = renderer.as_deref_mut() {
            if let Some(snapshot) = snapshot.as_ref() {
                let render_start = profile.as_ref().map(|_| std::time::Instant::now());
                let world = gui.world_submission();
                renderer.render_to_offscreen_with_overlay_and_world(
                    snapshot,
                    size.0,
                    size.1,
                    Some(gui.submission()),
                    Some(&world),
                )?;
                if let (Some(profile), Some(start)) = (profile.as_mut(), render_start) {
                    profile.render += start.elapsed();
                }
                if !paths.is_empty() {
                    let readback_start = profile.as_ref().map(|_| std::time::Instant::now());
                    let pixels = renderer.read_back_rgba(size.0, size.1)?;
                    if let (Some(profile), Some(start)) = (profile.as_mut(), readback_start) {
                        profile.readback += start.elapsed();
                    }
                    for path in &paths {
                        write_png(path, size.0, size.1, &pixels)?;
                        report.captures.push(HeadlessCaptureRecord {
                            frame,
                            path: path.clone(),
                            written: true,
                        });
                        writeln!(stdout, "captured frame {frame} -> {}", path.display())
                            .map_err(PlayError::Output)?;
                    }
                }
            } else if !paths.is_empty() {
                return Err(PlayError::Config(format!(
                    "frame {frame} has no render snapshot (the place has no camera)"
                )));
            }
        } else {
            for path in paths {
                report.captures.push(HeadlessCaptureRecord {
                    frame,
                    path,
                    written: false,
                });
            }
        }

        drain_output(host.as_mut(), stdout, stderr)?;
        report.frames += 1;
        if let (Some(mut profile), Some(start)) = (profile, frame_start) {
            profile.total = start.elapsed();
            profile.frame = frame;
            profiles.push(profile);
        }
        if driven.core_left {
            break;
        }
    }

    audio.finish().map_err(PlayError::AudioCapture)?;
    if options.profile_frames {
        print_profile_table(&profiles, stdout)?;
    }
    Ok(report)
}

/// Writes the per-frame timing table, in milliseconds, plus the mean row.
fn print_profile_table(profiles: &[FrameProfile], stdout: &mut dyn Write) -> Result<(), PlayError> {
    if profiles.is_empty() {
        return Ok(());
    }
    type Column = (&'static str, fn(&FrameProfile) -> std::time::Duration);
    const COLUMNS: &[Column] = &[
        ("total", |p| p.total),
        ("input", |p| p.input),
        ("engine", |p| p.engine.total),
        ("sched", |p| p.engine.scheduler),
        ("sig", |p| p.engine.script.signals),
        ("resume", |p| p.engine.script.resume),
        ("phys", |p| p.engine.script.physics),
        ("audio", |p| p.engine.script.audio),
        ("net", |p| p.engine.script.network),
        ("anim", |p| p.engine.script.animations),
        ("inrow", |p| p.engine.script.input),
        ("svc", |p| p.engine.script.services),
        ("fx", |p| p.engine.effects),
        ("ctrl", |p| p.engine.controller),
        ("hostx", |p| p.engine.host_extra),
        ("eng_gui", |p| p.engine.gui_sync),
        ("eg_style", |p| p.engine.gui_style),
        ("eg_map", |p| p.engine.gui_map),
        ("eg_layout", |p| p.engine.gui_layout),
        ("eg_write", |p| p.engine.gui_write),
        ("style", |p| p.gui.style),
        ("st_walk", |p| p.gui.style_walk),
        ("st_cat", |p| p.gui.style_catalog),
        ("st_expl", |p| p.gui.style_explicit),
        ("st_res", |p| p.gui.style_resolve),
        ("st_ovl", |p| p.gui.style_overlays),
        ("map", |p| p.gui.map),
        ("layout", |p| p.gui.layout),
        ("sync", |p| p.gui.sync),
        ("draw", |p| p.gui.draw_list),
        ("hit", |p| p.gui.hit_test),
        ("install", |p| p.gui.install),
        ("core", |p| p.core),
        ("scene", |p| p.scene),
        ("snap", |p| p.snapshot),
        ("overlay", |p| p.overlay),
        ("render", |p| p.render),
        ("read", |p| p.readback),
    ];
    writeln!(
        stdout,
        "profile: per-frame timings (ms), {} frames",
        profiles.len()
    )
    .map_err(PlayError::Output)?;
    write!(stdout, "{:>5}", "frame").map_err(PlayError::Output)?;
    for (name, _) in COLUMNS {
        write!(stdout, " {name:>8}").map_err(PlayError::Output)?;
    }
    writeln!(stdout).map_err(PlayError::Output)?;
    let ms = |duration: std::time::Duration| duration.as_secs_f64() * 1000.0;
    let mut sums = vec![0.0_f64; COLUMNS.len()];
    for profile in profiles {
        write!(stdout, "{:>5}", profile.frame).map_err(PlayError::Output)?;
        for (index, (_, value)) in COLUMNS.iter().enumerate() {
            let milliseconds = ms(value(profile));
            sums[index] += milliseconds;
            write!(stdout, " {milliseconds:>8.2}").map_err(PlayError::Output)?;
        }
        writeln!(stdout).map_err(PlayError::Output)?;
    }
    let count = profiles.len() as f64;
    write!(stdout, "{:>5}", "mean").map_err(PlayError::Output)?;
    for sum in sums {
        write!(stdout, " {:>8.2}", sum / count).map_err(PlayError::Output)?;
    }
    writeln!(stdout).map_err(PlayError::Output)?;
    writeln!(
        stdout,
        "profile: rows are wall-clock milliseconds per frame"
    )
    .map_err(PlayError::Output)?;
    Ok(())
}

/// Computes the exclusive end frame.
fn plan_end_frame(
    options: &HeadlessOptions,
    scheduled: &[ScheduledEvent],
) -> Result<u64, PlayError> {
    if let HeadlessLimit::Frames(frames) = options.limit {
        return Ok(frames);
    }
    let last_event = scheduled.iter().map(|event| {
        let mut frame = event.frame;
        if matches!(event.event, ScriptEvent::MouseLock { .. }) {
            frame = frame.saturating_add(1);
        }
        frame
    });
    let last_capture = options.captures.iter().map(|capture| capture.frame).max();
    let last = last_event.max().max(last_capture);
    last.map_or_else(
        || {
            Err(PlayError::InputScript(
                "the input script has no events and no capture was requested".to_owned(),
            ))
        },
        |last| Ok(last.saturating_add(1)),
    )
}

/// Converts one scripted event through the window input translation.
fn translate_script_event(
    event: &ScriptEvent,
    translator: &mut InputTranslator,
) -> Option<rbx_input::HostEvent> {
    let device_id = DeviceId::dummy();
    match event {
        ScriptEvent::Key {
            key,
            action,
            repeat,
        } => {
            let state = match action {
                KeyAction::Down | KeyAction::Press => ElementState::Pressed,
                KeyAction::Up => ElementState::Released,
            };
            key_event(PhysicalKey::Code(*key), state, *repeat)
        }
        ScriptEvent::Text(text) => {
            translator.translate(&WindowEvent::Ime(Ime::Commit(text.clone())))
        }
        ScriptEvent::MouseMove { x, y } => translator.translate(&WindowEvent::CursorMoved {
            device_id,
            position: PhysicalPosition::new(f64::from(*x), f64::from(*y)),
        }),
        ScriptEvent::MouseButton { button, action } => {
            let state = match action {
                super::input_script::ButtonAction::Down
                | super::input_script::ButtonAction::Click => ElementState::Pressed,
                super::input_script::ButtonAction::Up => ElementState::Released,
            };
            translator.translate(&WindowEvent::MouseInput {
                device_id,
                state,
                button: *button,
            })
        }
        ScriptEvent::Wheel { notches } => translator.translate(&WindowEvent::MouseWheel {
            device_id,
            delta: MouseScrollDelta::LineDelta(0.0, *notches),
            phase: TouchPhase::Moved,
        }),
        ScriptEvent::Focus { focused } => translator.translate(&WindowEvent::Focused(*focused)),
        ScriptEvent::Resize { .. }
        | ScriptEvent::Mark { .. }
        | ScriptEvent::MouseLock { .. }
        | ScriptEvent::MouseDrag { .. } => None,
    }
}

/// The capture paths a frame should write.
fn capture_paths(options: &HeadlessOptions, frame: u64, marks: &[String]) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for capture in &options.captures {
        if capture.frame == frame && !paths.contains(&capture.path) {
            paths.push(capture.path.clone());
        }
    }
    let every = options
        .capture_every
        .is_some_and(|every| every > 0 && frame.is_multiple_of(every));
    if every {
        let path = options.output_dir().join(format!("frame-{frame:06}.png"));
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    if options.capture_on_input_mark {
        for mark in marks {
            let path = options
                .output_dir()
                .join(format!("{}.png", mark_stem(mark)));
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    paths
}

/// Makes a mark name safe as a file stem.
fn mark_stem(name: &str) -> String {
    let stem: String = name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.') {
                character
            } else {
                '-'
            }
        })
        .collect();
    let stem = stem.trim_matches(['-', '.']).to_owned();
    if stem.is_empty() {
        "mark".to_owned()
    } else {
        stem
    }
}

/// Writes tightly packed RGBA8 pixels as a PNG, creating parent directories.
fn write_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<(), PlayError> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent).map_err(|error| {
            PlayError::Capture(format!("could not create {}: {error}", parent.display()))
        })?;
    }
    let file = std::fs::File::create(path).map_err(|error| {
        PlayError::Capture(format!("could not create {}: {error}", path.display()))
    })?;
    let mut encoder = png::Encoder::new(file, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder
        .write_header()
        .map_err(|error| PlayError::Capture(format!("{}: {error}", path.display())))?;
    writer
        .write_image_data(rgba)
        .map_err(|error| PlayError::Capture(format!("{}: {error}", path.display())))?;
    writer
        .finish()
        .map_err(|error| PlayError::Capture(format!("{}: {error}", path.display())))?;
    Ok(())
}

/// Writes the host's fresh output lines.
fn drain_output(
    host: &mut dyn PlayHost,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<(), PlayError> {
    let output = host.drain_output();
    for line in &output.stdout {
        writeln!(stdout, "{line}").map_err(PlayError::Output)?;
    }
    for line in &output.stderr {
        writeln!(stderr, "{line}").map_err(PlayError::Output)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{HeadlessCapture, HeadlessLimit, HeadlessOptions, run_headless_host};
    use crate::client::host::PlayHost;
    use crate::client::host::SessionClientView;
    use crate::engine::{PlaceClasses, Session};
    use rbx_dom::Dom;
    use rbx_script::{SoundAsset, SoundAssetResolver};
    use rbx_variant::{ProtectedString, Variant};
    use std::rc::Rc;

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

    /// An in-memory resolver with one full-scale constant sound.
    struct CaptureResolver;

    impl SoundAssetResolver for CaptureResolver {
        fn resolve(&self, asset: &str) -> Option<SoundAsset> {
            if asset == "rbxassetid://constant" {
                SoundAsset::mono(48_000, vec![1.0; 48_000])
            } else {
                None
            }
        }
    }

    #[test]
    fn the_null_backend_records_the_mixed_output() {
        let directory = temp_path("audio-capture");
        std::fs::create_dir_all(&directory).expect("temp dir");
        let path = directory.join("mix.wav");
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
        let starter = root
            .get_service("StarterPlayer")
            .expect("StarterPlayer lookup")
            .expect("StarterPlayer service");
        let scripts = dom
            .new_instance_with_parent("StarterPlayerScripts", Some(&starter))
            .expect("StarterPlayerScripts");
        let script = dom
            .new_instance_with_parent("LocalScript", Some(&scripts))
            .expect("LocalScript");
        script
            .load_property(
                "Source",
                Variant::ProtectedString(ProtectedString(
                    r#"
local sound = Instance.new("Sound")
sound.SoundId = "rbxassetid://constant"
sound.Volume = 0.5
sound.Looped = true
sound.Parent = workspace
sound:Play()
"#
                    .to_owned(),
                )),
            )
            .expect("script source");

        let session = Session::with_content_and_setups(
            dom,
            1,
            1.0 / 60.0,
            None,
            |_| {},
            |client| client.set_sound_resolver(Rc::new(CaptureResolver)),
        )
        .expect("session");
        let mut session = session;
        session
            .client_mut(0)
            .expect("client")
            .user_settings()
            .borrow_mut()
            .set(
                "MasterVolume",
                rbx_services::settings::SettingsValue::Float(1.0),
            )
            .expect("unity master volume");
        let options = HeadlessOptions {
            size: (32, 32),
            limit: HeadlessLimit::Frames(8),
            dt: 1.0 / 60.0,
            input_script: None,
            captures: Vec::new(),
            capture_every: None,
            capture_dir: None,
            capture_on_input_mark: false,
            profile_frames: false,
            audio: crate::client::AudioMode::Null,
            audio_capture: Some(path.clone()),
        };
        let host: Box<dyn PlayHost> = Box::new(SessionClientView::new(session));
        let mut stdout = std::io::sink();
        let mut stderr = std::io::sink();
        run_headless_host(host, None, options, None, &mut stdout, &mut stderr)
            .expect("headless loop");

        let bytes = std::fs::read(&path).expect("capture file");
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        let data = u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]) as usize;
        assert_eq!(data, 8 * 800 * 4, "eight 1/60 s frames at 48 kHz");
        let mut peak = 0i16;
        for frame in bytes[44..].as_chunks::<2>().0 {
            peak = peak.max(i16::from_le_bytes([frame[0], frame[1]]).abs());
        }
        // Volume 0.5 of a full-scale constant, allowing for the equalizer-free
        // path and the f32 to i16 conversion.
        assert!(
            (16_000..=16_500).contains(&peak),
            "the mix is recorded at half scale, peak {peak}"
        );
        std::fs::remove_dir_all(directory).ok();
    }

    fn temp_path(name: &str) -> std::path::PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "rustblox-headless-{}-{unique}-{name}",
            std::process::id()
        ))
    }

    #[test]
    fn a_headless_loop_runs_without_a_gpu() {
        let directory = temp_path("loop");
        std::fs::create_dir_all(&directory).expect("temp dir");
        let script_path = directory.join("timeline.txt");
        std::fs::write(
            &script_path,
            "0 key Escape press\n1 mouse move 10 20\n2 mark escape\n",
        )
        .expect("script");
        let options = HeadlessOptions {
            size: (64, 48),
            limit: HeadlessLimit::UntilInputDone,
            dt: 1.0 / 60.0,
            input_script: Some(script_path),
            captures: vec![HeadlessCapture {
                frame: 0,
                path: directory.join("first.png"),
            }],
            capture_every: Some(2),
            capture_dir: Some(directory.clone()),
            capture_on_input_mark: true,
            profile_frames: false,
            audio: crate::client::AudioMode::default(),
            audio_capture: None,
        };
        let session = Session::new(camera_place(), 1, 1.0 / 60.0).expect("session");
        let host: Box<dyn PlayHost> = Box::new(SessionClientView::new(session));
        let mut stdout = std::io::sink();
        let mut stderr = std::io::sink();
        let report = run_headless_host(host, None, options, None, &mut stdout, &mut stderr)
            .expect("headless loop");
        assert_eq!(report.frames, 3, "the mark frame and the press release run");
        assert!(report.captures.iter().all(|capture| !capture.written));
        assert!(
            report
                .captures
                .iter()
                .any(|capture| capture.path.ends_with("escape.png"))
        );
        assert!(
            report
                .captures
                .iter()
                .any(|capture| capture.path.ends_with("frame-000002.png"))
        );
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    #[ignore = "requires a GPU adapter; compares two offscreen capture hashes"]
    fn offscreen_captures_are_deterministic() {
        use rbx_render::gpu::{GpuOptions, GpuRenderer, open_default_device};
        use sha2::{Digest, Sha256};

        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the headless determinism test");
            return;
        };
        let mut renderer = GpuRenderer::new(device, queue);
        let directory = temp_path("determinism");
        std::fs::create_dir_all(&directory).expect("temp dir");
        let script_path = directory.join("timeline.txt");
        std::fs::write(
            &script_path,
            "0 mouse move 48 32\n0 focus on\n1 key Escape press\n",
        )
        .expect("script");

        let mut run = |name: &str| -> Vec<u8> {
            let path = directory.join(name);
            let options = HeadlessOptions {
                size: (96, 64),
                limit: HeadlessLimit::Frames(2),
                dt: 1.0 / 60.0,
                input_script: Some(script_path.clone()),
                captures: vec![HeadlessCapture {
                    frame: 1,
                    path: path.clone(),
                }],
                capture_every: None,
                capture_dir: None,
                capture_on_input_mark: false,
                profile_frames: false,
                audio: crate::client::AudioMode::default(),
                audio_capture: None,
            };
            let session = Session::new(camera_place(), 1, 1.0 / 60.0).expect("session");
            let host: Box<dyn PlayHost> = Box::new(SessionClientView::new(session));
            let mut stdout = std::io::sink();
            let mut stderr = std::io::sink();
            let report = run_headless_host(
                host,
                None,
                options,
                Some(&mut renderer),
                &mut stdout,
                &mut stderr,
            )
            .expect("headless render");
            assert_eq!(report.frames, 2);
            assert_eq!(report.captures.len(), 1);
            assert!(report.captures[0].written);
            std::fs::read(&path).expect("capture file")
        };

        let first = run("first.png");
        let second = run("second.png");
        let first_hash = format!("{:x}", Sha256::digest(&first));
        let second_hash = format!("{:x}", Sha256::digest(&second));
        assert_eq!(
            first_hash, second_hash,
            "two identical runs must produce identical PNGs"
        );
        assert!(!first.is_empty());
        println!("deterministic capture hash: {first_hash}");
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn until_input_done_extends_to_a_later_capture() {
        let options = HeadlessOptions {
            size: (64, 64),
            limit: HeadlessLimit::UntilInputDone,
            dt: 1.0 / 60.0,
            input_script: Some("script".into()),
            captures: vec![HeadlessCapture {
                frame: 7,
                path: "later.png".into(),
            }],
            capture_every: None,
            capture_dir: None,
            capture_on_input_mark: false,
            profile_frames: false,
            audio: crate::client::AudioMode::default(),
            audio_capture: None,
        };
        assert_eq!(super::plan_end_frame(&options, &[]).expect("end"), 8);
    }

    #[test]
    fn headless_options_are_validated() {
        let base = HeadlessOptions {
            size: (320, 200),
            limit: HeadlessLimit::Frames(2),
            dt: 1.0 / 60.0,
            input_script: None,
            captures: Vec::new(),
            capture_every: None,
            capture_dir: None,
            capture_on_input_mark: false,
            profile_frames: false,
            audio: crate::client::AudioMode::default(),
            audio_capture: None,
        };
        assert!(base.validate().is_ok());
        assert!(
            HeadlessOptions {
                size: (0, 200),
                ..base.clone()
            }
            .validate()
            .is_err()
        );
        assert!(
            HeadlessOptions {
                dt: 0.0,
                ..base.clone()
            }
            .validate()
            .is_err()
        );
        assert!(
            HeadlessOptions {
                capture_every: Some(0),
                ..base.clone()
            }
            .validate()
            .is_err()
        );
        assert!(
            HeadlessOptions {
                capture_on_input_mark: true,
                profile_frames: false,
                ..base.clone()
            }
            .validate()
            .is_err()
        );
        assert!(
            HeadlessOptions {
                limit: HeadlessLimit::UntilInputDone,
                ..base.clone()
            }
            .validate()
            .is_err()
        );
        assert!(
            HeadlessOptions {
                captures: vec![HeadlessCapture {
                    frame: 2,
                    path: "x.png".into()
                }],
                ..base
            }
            .validate()
            .is_err()
        );
    }
}
