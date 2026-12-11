//! The windowed client front end behind `player play`.
//!
//! [`run_play`] loads a place into an in-process [`crate::engine::Session`],
//! opens a winit window and drives one scheduler frame per presented frame
//! with the real measured inter-frame delta. The window shows client 1; server
//! scripts run in the same session.
//!
//! The platform-independent parts are separate modules so they are testable
//! without a display or GPU:
//!
//! - [`input`] translates winit keyboard, mouse, wheel, text and focus events
//!   into `rbx-input` host events;
//! - [`timing`] implements the frame-rate cap and the real-time delta;
//! - [`overlay`] maps the client GUI onto `rbx-render`'s overlay pass, lays it
//!   out with system-font metrics and resolves image content;
//! - the audio-output module pins engine playback to the system device with a
//!   bounded ring buffer and a streaming resampler;
//! - the runner module owns the window, the wgpu surface and the session.

mod audio_out;
pub mod input;
pub mod overlay;
mod runner;
pub mod timing;

pub use runner::{
    PlayError, PlayOptions, run_play, run_play_with_image_resolver, run_play_with_services,
};
