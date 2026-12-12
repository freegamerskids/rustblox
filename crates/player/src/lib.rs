//! rustblox player: engine wiring and the headless place runner.
//!
//! The reusable entry point is [`engine`]. It loads binary and XML places into
//! a reflection-backed [`rbx_dom::Dom`], adapts the reflection database to the
//! [`rbx_script::ScriptMetadata`] surface, and drives the Luau host frame by
//! frame while exposing captured output incrementally. The windowed
//! `play` front end in [`client`] reuses the same session module; the `player`
//! binary is a thin CLI over both.

pub mod app;
pub mod client;
pub mod engine;
pub mod launcher;
