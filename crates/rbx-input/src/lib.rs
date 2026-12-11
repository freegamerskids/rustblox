//! Keyboard, mouse, gamepad and touch input.
//!
//! The crate is independent of the GUI and DOM: a window backend normalizes
//! platform events into [`HostEvent`] values, a GUI implementation supplies
//! hit lists through [`GuiHitTest`], and [`UserInputService`] runs the layer
//! sequence and appends every script-visible signal to one ordered,
//! drainable list.
//!
//! The observable contract is described in `docs/spec/input.md`; the vectors
//! V1–V14 in that document are exercised by `tests/vectors.rs`.

mod context_action;
mod enums;
mod events;
mod gui;
mod host;
mod object;
mod service;
mod touch;

pub use context_action::{
    ActionCall, ActionHandler, ActionInput, BoundActionInfo, ContextActionService, TouchButtonId,
    TouchButtonInfo,
};
pub use enums::{
    ContextActionPriority, ContextActionResult, InputObjectProperty, InputSink, KeyCode,
    ModifierKey, MouseBehavior, PreferredInput, SwipeDirection, UserInputState, UserInputType,
};
pub use events::InputEvent;
pub use gui::{
    GuiDelivery, GuiHitTest, GuiLayerObserver, GuiNavigationDirection, GuiNavigationTarget,
    GuiPointer, GuiPointerKind, GuiTarget, GuiTargetId, NoGui, SelectionBehavior, WorldInput,
};
pub use host::{
    DeviceMotionKind, GamepadKind, HostButtonState, HostEvent, HostGamepadAxis, HostGamepadButton,
    HostKey, HostMouseButton, HostTouchPhase,
};
pub use object::InputObject;
pub use service::{DeviceCapabilities, InputError, UserInputService};
pub use touch::{
    GESTURE_END_GRACE, LONG_PRESS_DURATION, PINCH_MIN_SCALE, ROTATE_MIN_ANGLE, SWIPE_MIN_DISTANCE,
    SWIPE_MIN_SPEED, TAP_MAX_DURATION, TOUCH_SLOP,
};
