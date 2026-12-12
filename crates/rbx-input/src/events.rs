//! The ordered, drainable output of the input pipeline.
//!
//! Every script-visible signal the input subsystem produces is appended to
//! one list in dispatch order. A later script integration drains the list and
//! delivers each entry with the engine's signal behaviour. Guests are
//! ([`InputObject`] handles) that stay live after the event is drained, so a
//! deferred handler observes the object's current properties.

use rbx_math::Vector2;

use crate::enums::{
    InputObjectProperty, PreferredInput, SwipeDirection, UserInputState, UserInputType,
};
use crate::gui::GuiTargetId;
use crate::object::InputObject;

/// One observable input signal in dispatch order.
#[derive(Debug, Clone, PartialEq)]
pub enum InputEvent {
    /// An `InputObject` property changed; the engine's `Changed` and
    /// `GetPropertyChangedSignal` signals fire for `property`.
    InputObjectChanged {
        /// The live object.
        input: InputObject,
        /// The changed property.
        property: InputObjectProperty,
    },
    /// `UserInputService.InputBegan`.
    InputBegan {
        /// The live input object.
        input: InputObject,
        /// Whether an earlier layer consumed the input.
        game_processed_event: bool,
    },
    /// `UserInputService.InputChanged`.
    InputChanged {
        /// The live input object.
        input: InputObject,
        /// Whether an earlier layer consumed the input.
        game_processed_event: bool,
    },
    /// `UserInputService.InputEnded`.
    InputEnded {
        /// The live input object.
        input: InputObject,
        /// Whether an earlier layer consumed the input.
        game_processed_event: bool,
    },
    /// `UserInputService.TouchStarted`.
    TouchStarted {
        /// The live touch object.
        touch: InputObject,
        /// Whether an earlier layer consumed the input.
        game_processed_event: bool,
    },
    /// `UserInputService.TouchMoved`.
    TouchMoved {
        /// The live touch object.
        touch: InputObject,
        /// Whether an earlier layer consumed the input.
        game_processed_event: bool,
    },
    /// `UserInputService.TouchEnded`.
    TouchEnded {
        /// The live touch object.
        touch: InputObject,
        /// Whether an earlier layer consumed the input.
        game_processed_event: bool,
    },
    /// `UserInputService.TouchTap`.
    TouchTap {
        /// The tap positions, in GUI space.
        touch_positions: Vec<Vector2>,
        /// Whether the GUI layer consumed the tap.
        game_processed_event: bool,
    },
    /// `UserInputService.TouchTapInWorld`.
    TouchTapInWorld {
        /// The tap position, in GUI space.
        position: Vector2,
        /// Whether the GUI layer consumed the tap.
        processed_by_ui: bool,
    },
    /// `UserInputService.TouchLongPress`.
    TouchLongPress {
        /// The participating positions, in GUI space.
        touch_positions: Vec<Vector2>,
        /// Begin, End or Cancel.
        state: UserInputState,
        /// Whether a GUI gesture handler under the gesture consumed it.
        game_processed_event: bool,
    },
    /// `UserInputService.TouchDrag`.
    TouchDrag {
        /// The dominant drag direction.
        drag_direction: SwipeDirection,
        /// The number of participating contacts.
        number_of_touches: u32,
        /// Whether a GUI gesture handler under the gesture consumed it.
        game_processed_event: bool,
    },
    /// `UserInputService.TouchSwipe`.
    TouchSwipe {
        /// The dominant swipe direction.
        swipe_direction: SwipeDirection,
        /// The number of participating contacts.
        number_of_touches: u32,
        /// Whether a GUI gesture handler under the gesture consumed it.
        game_processed_event: bool,
    },
    /// `UserInputService.TouchPan`.
    TouchPan {
        /// The participating positions, in GUI space.
        touch_positions: Vec<Vector2>,
        /// Translation since the gesture began.
        total_translation: Vector2,
        /// Translation velocity in pixels per second.
        velocity: Vector2,
        /// Begin, Change or End.
        state: UserInputState,
        /// Whether a GUI gesture handler under the gesture consumed it.
        game_processed_event: bool,
    },
    /// `UserInputService.TouchPinch`.
    TouchPinch {
        /// The participating positions, in GUI space.
        touch_positions: Vec<Vector2>,
        /// Current distance divided by the distance when the gesture began.
        scale: f32,
        /// Scale change per second.
        velocity: f32,
        /// Begin, Change or End.
        state: UserInputState,
        /// Whether a GUI gesture handler under the gesture consumed it.
        game_processed_event: bool,
    },
    /// `UserInputService.PointerAction`.
    ///
    /// A pointer gesture, such as a wheel detent or a trackpad pan/pinch.
    PointerAction {
        /// Wheel motion in notches; positive is away from the user.
        wheel: f32,
        /// Pan translation in pixels.
        pan: Vector2,
        /// Pinch scale change.
        pinch: f32,
        /// Whether the GUI layer consumed the gesture.
        game_processed_event: bool,
    },
    /// `UserInputService.TouchRotate`.
    TouchRotate {
        /// The participating positions, in GUI space.
        touch_positions: Vec<Vector2>,
        /// Signed angle change in degrees.
        rotation: f32,
        /// Angle change per second, in degrees.
        velocity: f32,
        /// Begin, Change or End.
        state: UserInputState,
        /// Whether a GUI gesture handler under the gesture consumed it.
        game_processed_event: bool,
    },
    /// `UserInputService.GamepadConnected`.
    GamepadConnected {
        /// The occupied slot.
        gamepad: UserInputType,
    },
    /// `UserInputService.GamepadDisconnected`.
    GamepadDisconnected {
        /// The freed slot.
        gamepad: UserInputType,
    },
    /// A `UserInputService` property changed.
    ///
    /// The script layer fires `GetPropertyChangedSignal(property)`; the
    /// engine also emits `Changed` when the instance API forwards it.
    UserInputServicePropertyChanged {
        /// The property name.
        property: String,
    },
    /// `UserInputService.LastInputTypeChanged`.
    LastInputTypeChanged {
        /// The new last input type.
        last_input_type: UserInputType,
    },
    /// The read-only `PreferredInput` property changed.
    PreferredInputChanged {
        /// The new value.
        preferred_input: PreferredInput,
    },
    /// `UserInputService.TextBoxFocused`.
    TextBoxFocused {
        /// The focused `TextBox` identity.
        text_box: GuiTargetId,
    },
    /// `UserInputService.TextBoxFocusReleased`.
    TextBoxFocusReleased {
        /// The released `TextBox` identity.
        text_box: GuiTargetId,
    },
    /// `UserInputService.WindowFocused`.
    WindowFocused,
    /// `UserInputService.WindowFocusReleased`.
    WindowFocusReleased,
}
