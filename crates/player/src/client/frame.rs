//! The window-independent frame driver for `player play`.
//!
//! [`FrameDriver`] turns one measured inter-frame delta into the client work
//! the window presents: it queues the window's translated input, advances the
//! [`PlayHost`], lays out and installs the GUI hit tester, and builds the
//! immutable [`FrameInput`] for the render hand-off.
//!
//! The driver owns no window, GPU object or clock. The windowed runner supplies
//! the cap and the delta and then presents the returned frame; the headless
//! test path calls exactly the same [`FrameDriver::advance`] with the live
//! client host.

use rbx_gui::{DrawList, FontMetrics, Viewport as GuiViewport};
use rbx_math::Vector2;
use rbx_render::{FrameInput, QualityLevel, Viewport};

use crate::engine::{EngineFramePhases, GuiSceneCache, SceneSettings};

use super::host::PlayHost;
use super::overlay::{GuiBuildPhases, GuiFrame, WorldLayerDraws};
use super::runner::PlayError;

/// Wall-clock cost of one driven frame.
///
/// The driver fills the input, engine, GUI and scene slots. The headless and
/// windowed front ends add the overlay, render, readback and total costs.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct FrameProfile {
    /// Zero-based frame index.
    pub frame: u64,
    /// Queuing the frame's translated input.
    pub input: std::time::Duration,
    /// The engine advance; its own sub-phases are filled by the host.
    pub engine: EngineFramePhases,
    /// Building the overlay GUI frame.
    pub gui: GuiBuildPhases,
    /// Reading the core UI's leave and mute flags.
    pub core: std::time::Duration,
    /// Building the render input.
    pub scene: std::time::Duration,
    /// Building the immutable render snapshot from the input.
    pub snapshot: std::time::Duration,
    /// Converting the draw list and preparing overlay geometry.
    pub overlay: std::time::Duration,
    /// Submitting the render passes.
    pub render: std::time::Duration,
    /// Reading the final image back (captured frames only).
    pub readback: std::time::Duration,
    /// The whole frame from input queuing through presentation.
    pub total: std::time::Duration,
}

/// The GUI output of one driven frame.
#[derive(Debug, Clone, PartialEq)]
pub struct GuiFrameDraws {
    /// The ordered screen-space draw list for the overlay conversion.
    pub draw_list: DrawList,
    /// World-space layers projected for this frame.
    pub world_layers: Vec<WorldLayerDraws>,
    /// The `Image` content id of each screen image command, in draw order.
    pub image_owners: Vec<Option<String>>,
}

/// One scheduler frame produced from the displayed client.
#[derive(Debug)]
pub struct DrivenFrame {
    /// The monotonic render counter the frame was built with.
    pub frame_index: u64,
    /// The delta passed to the scheduler, in seconds.
    pub frame_delta: f32,
    /// The logical client-area size.
    pub viewport: Vector2,
    /// The render hand-off input; [`FrameInput::build`] yields the snapshot.
    pub input: FrameInput,
    /// The laid-out GUI for the overlay pass.
    pub gui: GuiFrameDraws,
    /// Whether the core escape menu asked the host to leave.
    pub core_left: bool,
    /// Whether the core settings page muted the engine.
    pub core_muted: bool,
}

/// The scheduler state a minimized window still needs.
///
/// Simulation, input dispatch and the core UI flags continue while the window
/// is minimized, but no GUI layout, render snapshot or presentation work is
/// produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SimulatedFrame {
    /// Whether the core escape menu asked the host to leave.
    pub core_left: bool,
    /// Whether the core settings page muted the engine.
    pub core_muted: bool,
}

/// Drives one displayed client one frame at a time.
///
/// The driver keeps the render counter and the current logical viewport and
/// GUI inset. A window host sets the viewport on creation and every resize and
/// then calls [`Self::advance`] once per presented frame.
#[derive(Debug)]
pub struct FrameDriver {
    frame_index: u64,
    viewport: Vector2,
    gui_inset: Vector2,
    gui_cache: GuiSceneCache,
    host_gui_layout: bool,
}

impl FrameDriver {
    /// Creates a driver at the given logical client-area size.
    ///
    /// The host still needs [`Self::set_viewport`] before the first frame so
    /// its input layout and camera viewport match.
    pub fn new(viewport: Vector2) -> Self {
        Self {
            frame_index: 0,
            viewport: sanitize_viewport(viewport),
            gui_inset: Vector2::ZERO,
            gui_cache: GuiSceneCache::default(),
            host_gui_layout: false,
        }
    }

    /// The number of frames advanced so far.
    pub fn frame_index(&self) -> u64 {
        self.frame_index
    }

    /// The current logical client-area size.
    pub fn viewport(&self) -> Vector2 {
        self.viewport
    }

    /// The top-left GUI inset in logical pixels.
    pub fn gui_inset(&self) -> Vector2 {
        self.gui_inset
    }

    /// Applies a logical client-area size to the host and stores it.
    ///
    /// The host updates its input layout and writes `Camera.ViewportSize` on
    /// the current camera.
    pub fn set_viewport(
        &mut self,
        host: &mut dyn PlayHost,
        viewport: Vector2,
    ) -> Result<(), PlayError> {
        let viewport = sanitize_viewport(viewport);
        self.viewport = viewport;
        host.set_client_size(viewport)
    }

    /// Applies a host-supplied top-left GUI inset to the input runtime.
    ///
    /// A client with an installed core UI reports its own topbar inset at the
    /// next [`Self::build_gui`]; this setter is the fallback for a context
    /// without one.
    pub fn set_gui_inset(&mut self, host: &mut dyn PlayHost, inset: Vector2) {
        self.gui_inset = inset;
        host.set_gui_inset(inset);
    }

    /// Builds and installs the client GUI for the stored viewport.
    ///
    /// The returned draw list is ready for the overlay conversion. The hit
    /// tester is installed on the client input runtime, and the inset is
    /// applied there before hit testing.
    pub fn build_gui(
        &mut self,
        host: &mut dyn PlayHost,
        font: &dyn FontMetrics,
    ) -> Result<GuiFrameDraws, PlayError> {
        self.build_gui_profiled(host, font, None)
    }

    /// Builds and installs the client GUI, filling the optional phase timings.
    fn build_gui_profiled(
        &mut self,
        host: &mut dyn PlayHost,
        font: &dyn FontMetrics,
        mut phases: Option<&mut GuiBuildPhases>,
    ) -> Result<GuiFrameDraws, PlayError> {
        let total_start = phases.as_ref().map(|_| std::time::Instant::now());
        let inset = host.engine().gui_inset();
        self.gui_inset = inset;
        let viewport = GuiViewport::desktop(self.viewport, inset);
        let dom = host.engine().context().dom();
        let selected = host
            .engine()
            .selected_gui_object()
            .map(|referent| rbx_gui::NodeId(referent.get()));
        let frame = GuiFrame::build_with_cache(
            &mut self.gui_cache,
            &dom,
            font,
            &viewport,
            inset,
            selected,
            phases.as_deref_mut(),
        )?;
        let styled_changes = self.gui_cache.take_styled_changes();
        if !styled_changes.is_empty() {
            host.engine_mut()
                .context_mut()
                .fire_styled_changes(&styled_changes)
                .map_err(|error| PlayError::Engine(crate::engine::EngineError::Script(error)))?;
        }
        let GuiFrame {
            draw_list,
            world_layers,
            hit_test,
            image_owners,
        } = frame;
        let install_start = phases.as_ref().map(|_| std::time::Instant::now());
        host.engine_mut().set_gui_inset(inset);
        host.engine_mut().set_gui_hit_test(hit_test);
        if let (Some(phases), Some(start)) = (phases.as_deref_mut(), total_start) {
            phases.total += start.elapsed();
        }
        if let (Some(phases), Some(start)) = (phases, install_start) {
            phases.install += start.elapsed();
        }
        Ok(GuiFrameDraws {
            draw_list,
            world_layers,
            image_owners,
        })
    }

    /// Advances the host one scheduler frame without building presented work.
    ///
    /// This is the minimized-window path: input is dispatched, scripts and
    /// physics advance and the core UI leave/mute requests are read, but the
    /// GUI is not laid out and no render input is built. The caller skips the
    /// surface; the next visible frame rebuilds everything from the tree.
    pub fn advance_simulation(
        &mut self,
        host: &mut dyn PlayHost,
        delta: f64,
        input: Vec<rbx_input::HostEvent>,
    ) -> Result<SimulatedFrame, PlayError> {
        host.push_input(input);
        if !self.host_gui_layout {
            host.engine_mut().set_host_gui_layout();
            self.host_gui_layout = true;
        }
        host.advance(delta);
        self.frame_index += 1;
        Ok(SimulatedFrame {
            core_left: host.engine().core_gui_leave_requested(),
            core_muted: host.engine().core_gui_muted(),
        })
    }

    /// Advances the host one scheduler frame and builds its presented work.
    ///
    /// Input is queued before the advance and dispatched at the client input
    /// row of that frame. The GUI is rebuilt after the advance, so it reflects
    /// the tree the frame produced. The returned [`FrameInput`] carries the
    /// monotonic frame counter, the measured delta, the logical viewport and
    /// [`QualityLevel::AUTOMATIC`].
    pub fn advance(
        &mut self,
        host: &mut dyn PlayHost,
        delta: f64,
        input: Vec<rbx_input::HostEvent>,
        font: &dyn FontMetrics,
    ) -> Result<DrivenFrame, PlayError> {
        self.advance_profiled(host, delta, input, font, None)
    }

    /// Advances the host one scheduler frame, filling the optional per-frame
    /// timing breakdown.
    ///
    /// The clocks are only read when `profile` is `Some`.
    pub fn advance_profiled(
        &mut self,
        host: &mut dyn PlayHost,
        delta: f64,
        input: Vec<rbx_input::HostEvent>,
        font: &dyn FontMetrics,
        mut profile: Option<&mut FrameProfile>,
    ) -> Result<DrivenFrame, PlayError> {
        let frame_delta = if delta.is_finite() && delta > 0.0 {
            delta as f32
        } else {
            0.0
        };
        let input_start = profile.as_ref().map(|_| std::time::Instant::now());
        host.push_input(input);
        if let (Some(profile), Some(start)) = (profile.as_deref_mut(), input_start) {
            profile.input += start.elapsed();
        }
        if !self.host_gui_layout {
            // The driver builds and installs the GUI layout after the advance,
            // so the engine does not need its own map and layout on the first
            // frame either.
            host.engine_mut().set_host_gui_layout();
            self.host_gui_layout = true;
        }
        host.advance_profiled(
            delta,
            profile.as_deref_mut().map(|profile| &mut profile.engine),
        );
        let gui = self.build_gui_profiled(
            host,
            font,
            profile.as_deref_mut().map(|profile| &mut profile.gui),
        )?;
        let core_start = profile.as_ref().map(|_| std::time::Instant::now());
        let core_left = host.engine().core_gui_leave_requested();
        let core_muted = host.engine().core_gui_muted();
        if let (Some(profile), Some(start)) = (profile.as_deref_mut(), core_start) {
            profile.core += start.elapsed();
        }
        let frame_index = self.frame_index;
        let settings = SceneSettings {
            frame_index,
            frame_delta,
            viewport: Viewport::new(self.viewport),
            quality: QualityLevel::AUTOMATIC,
            ..SceneSettings::default()
        };
        let scene_start = profile.as_ref().map(|_| std::time::Instant::now());
        let input = host.engine_mut().build_frame_input(&settings);
        if let (Some(profile), Some(start)) = (profile, scene_start) {
            profile.scene += start.elapsed();
            profile.frame = frame_index;
        }
        self.frame_index += 1;
        Ok(DrivenFrame {
            frame_index,
            frame_delta,
            viewport: self.viewport,
            input,
            gui,
            core_left,
            core_muted,
        })
    }
}

/// Keeps the logical viewport at least one pixel while preserving a finite
/// size.
fn sanitize_viewport(viewport: Vector2) -> Vector2 {
    let axis = |value: f32| {
        if value.is_finite() {
            value.max(1.0)
        } else {
            1.0
        }
    };
    Vector2::new(axis(viewport.x), axis(viewport.y))
}

#[cfg(test)]
mod tests {
    use super::FrameDriver;
    use crate::client::host::{HostOutput, PlayHost};
    use crate::client::runner::PlayError;
    use crate::engine::{Engine, PlaceClasses};
    use rbx_dom::Dom;
    use rbx_math::Vector2;
    use rbx_script::ScriptContextKind;

    /// Counts the scheduler work a minimized frame requests.
    struct SimHost {
        engine: Engine,
        advanced: usize,
        queued: usize,
    }

    impl PlayHost for SimHost {
        fn engine(&self) -> &Engine {
            &self.engine
        }

        fn engine_mut(&mut self) -> &mut Engine {
            &mut self.engine
        }

        fn push_input(&mut self, events: Vec<rbx_input::HostEvent>) {
            self.queued += events.len();
        }

        fn set_client_size(&mut self, _size: Vector2) -> Result<(), PlayError> {
            Ok(())
        }

        fn set_gui_inset(&mut self, _inset: Vector2) {}

        fn advance(&mut self, _delta: f64) {
            self.advanced += 1;
        }

        fn health(&mut self) -> Result<(), PlayError> {
            Ok(())
        }

        fn drain_output(&mut self) -> HostOutput {
            HostOutput::default()
        }
    }

    #[test]
    fn a_minimized_frame_advances_without_building_presented_work() {
        let dom = Dom::new(PlaceClasses::default());
        let engine = Engine::new(dom, ScriptContextKind::Client).expect("engine");
        let mut host = SimHost {
            engine,
            advanced: 0,
            queued: 0,
        };
        let mut driver = FrameDriver::new(Vector2::new(640.0, 480.0));
        let simulated = driver
            .advance_simulation(
                &mut host,
                1.0 / 60.0,
                vec![rbx_input::HostEvent::WindowFocus { focused: true }],
            )
            .expect("simulation");
        assert_eq!(host.advanced, 1);
        assert_eq!(host.queued, 1);
        assert_eq!(driver.frame_index(), 1);
        assert!(!simulated.core_left);
        assert!(!simulated.core_muted);
    }

    #[test]
    fn the_frame_driver_keeps_a_usable_viewport() {
        let driver = FrameDriver::new(Vector2::new(0.0, -4.0));
        assert_eq!(driver.viewport(), Vector2::new(1.0, 1.0));
        let driver = FrameDriver::new(Vector2::new(f32::NAN, 720.0));
        assert_eq!(driver.viewport(), Vector2::new(1.0, 720.0));
        assert_eq!(driver.frame_index(), 0);
        assert_eq!(driver.gui_inset(), Vector2::ZERO);
    }
}
