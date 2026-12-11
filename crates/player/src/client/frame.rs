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

use crate::engine::SceneSettings;

use super::host::PlayHost;
use super::overlay::GuiFrame;
use super::runner::PlayError;

/// The GUI output of one driven frame.
#[derive(Debug, Clone, PartialEq)]
pub struct GuiFrameDraws {
    /// The ordered draw list for the overlay conversion.
    pub draw_list: DrawList,
    /// The `Image` content id of each image command, in draw order.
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
        let inset = host.engine().gui_inset();
        self.gui_inset = inset;
        let viewport = GuiViewport::desktop(self.viewport, inset);
        let dom = host.engine().context().dom();
        let selected = host
            .engine()
            .selected_gui_object()
            .map(|referent| rbx_gui::NodeId(referent.get()));
        let frame = GuiFrame::build_with_selection(&dom, font, &viewport, inset, selected)?;
        let GuiFrame {
            draw_list,
            hit_test,
            image_owners,
        } = frame;
        host.engine_mut().set_gui_inset(inset);
        host.engine_mut().set_gui_hit_test(hit_test);
        Ok(GuiFrameDraws {
            draw_list,
            image_owners,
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
        let frame_delta = if delta.is_finite() && delta > 0.0 {
            delta as f32
        } else {
            0.0
        };
        host.push_input(input);
        host.advance(delta);
        let gui = self.build_gui(host, font)?;
        let core_left = host.engine().core_gui_leave_requested();
        let core_muted = host.engine().core_gui_muted();
        let frame_index = self.frame_index;
        let settings = SceneSettings {
            frame_index,
            frame_delta,
            viewport: Viewport::new(self.viewport),
            quality: QualityLevel::AUTOMATIC,
        };
        let input = host.engine_mut().build_frame_input(&settings);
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
    use rbx_math::Vector2;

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
