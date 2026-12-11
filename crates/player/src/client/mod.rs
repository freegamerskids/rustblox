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
//! - the runner module owns the window, the wgpu surface and the session.
//!
//! GUI drawing is not part of this module. [`GuiOverlayRenderer`] is the seam
//! where the overlay pass being built in `rbx-render` plugs into the frame.

pub mod input;
mod runner;
pub mod timing;

pub use runner::{
    GuiOverlayFrame, GuiOverlayRenderer, PlayError, PlayOptions, run_play,
    run_play_with_gui_overlay,
};
