//! The windowed client front end behind `player play`.
//!
//! [`run_play`] loads a place into an in-process [`crate::engine::Session`],
//! opens a winit window and drives one scheduler frame per presented frame
//! with the real measured inter-frame delta. The window shows client 1; server
//! scripts run in the same session. [`run_play_live`] opens the same window
//! over an already-joined [`crate::engine::LiveClient`] replica.
//!
//! The platform-independent parts are separate modules so they are testable
//! without a display or GPU:
//!
//! - [`host`] is the [`PlayHost`] seam between the window and the displayed
//!   client view: per-frame advance, input, client size, GUI inset, health and
//!   output drain, implemented by `SessionClientView` and `LiveClient`;
//! - [`frame`] advances a host and builds the render [`rbx_render::FrameInput`] and GUI
//!   draw list without a window or GPU;
//! - [`input`] translates winit keyboard, mouse, wheel, text and focus events
//!   into `rbx-input` host events;
//! - [`timing`] implements the frame-rate cap and the real-time delta;
//! - [`overlay`] maps the client GUI onto `rbx-render`'s overlay pass, lays it
//!   out with system-font metrics and resolves image content;
//! - the audio-output module pins engine playback to the system device with a
//!   bounded ring buffer and a streaming resampler;
//! - the runner module owns the window, the wgpu surface and the event loop.

mod audio_out;
mod clipboard;
pub mod frame;
pub mod headless;
pub mod host;
pub mod input;
mod input_script;
pub mod overlay;
pub(crate) mod runner;
pub mod timing;
pub mod window;

pub use audio_out::AudioMode;
pub use frame::{DrivenFrame, FrameDriver, GuiFrameDraws, SimulatedFrame};
pub use headless::{
    HeadlessCapture, HeadlessLimit, HeadlessOptions, HeadlessReport, run_join_headless,
    run_play_headless,
};
pub use host::{HostOutput, PlayHost, SessionClientView};
pub use runner::{
    PlayError, PlayOptions, default_scripts, run_play, run_play_live,
    run_play_live_with_event_loop, run_play_with_image_resolver, run_play_with_services,
};
