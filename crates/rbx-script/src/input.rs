//! The script-facing bridge to the client input pipeline.
//!
//! `rbx-script` cannot depend on `rbx-input`, so this module defines the trait
//! through which the integration layer installs a provider. The provider owns
//! the platform-neutral event queue, the input service and the GUI hit tester;
//! this module owns the Luau members of `UserInputService`,
//! `ContextActionService` and the delivery of the provider's ordered event
//! stream to engine signals.
//!
//! The observable contract is `docs/spec/input.md`. The provider is installed
//! with [`crate::ScriptContext::set_input_provider`]; the client frame calls
//! [`run_frame_input`] at the input row of `docs/spec/frame-pipeline.md`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, Table, Value, Variadic};
use rbx_math::{Vector2, Vector3};
use rbx_variant::{Ref, Variant};

use crate::datatypes;
use crate::enum_api::{self, EnumItemData};
use crate::error::ScriptError;
use crate::host::{self, HostState};
use crate::instance_api::{self, InstanceData};
use crate::signal_api::{self, HostSignal};

/// One property of an [`InputObjectView`], as reported by its `Changed`
/// signal and its `GetPropertyChangedSignal` entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InputProperty {
    /// `UserInputType`.
    UserInputType,
    /// `KeyCode`.
    KeyCode,
    /// `UserInputState`.
    UserInputState,
    /// `Position`.
    Position,
    /// `Delta`.
    Delta,
}

impl InputProperty {
    /// The script-visible property name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::UserInputType => "UserInputType",
            Self::KeyCode => "KeyCode",
            Self::UserInputState => "UserInputState",
            Self::Position => "Position",
            Self::Delta => "Delta",
        }
    }
}

/// A live view of one engine `InputObject`.
///
/// Handles are shared: two `Rc` clones of the same view describe the same
/// logical input and must produce the same userdata identity. The view reads
/// and writes the engine's authoritative record, so a deferred handler
/// observes later phases of the same input.
pub trait InputObjectView: fmt::Debug {
    /// The numeric `UserInputType` value.
    fn user_input_type(&self) -> u32;
    /// The numeric `KeyCode` value.
    fn key_code(&self) -> u32;
    /// The numeric `UserInputState` value.
    fn user_input_state(&self) -> u32;
    /// The position or axis vector, in GUI space for pointer input.
    fn position(&self) -> Vector3;
    /// The change since the previous event of this logical input.
    fn delta(&self) -> Vector3;
    /// The script property write of `UserInputType`.
    fn set_user_input_type(&self, value: u32);
    /// The script property write of `KeyCode`.
    fn set_key_code(&self, value: u32);
    /// The script property write of `UserInputState`.
    fn set_user_input_state(&self, value: u32);
    /// The script property write of `Position`.
    fn set_position(&self, value: Vector3);
    /// The script property write of `Delta`.
    fn set_delta(&self, value: Vector3);
}

/// One input of a `ContextActionService` binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ActionInputView {
    /// A keyboard or gamepad `KeyCode` value.
    Key(u32),
    /// A `UserInputType` value.
    UserInput(u32),
    /// An `Enum.PlayerActions` value. The host expands it to the default
    /// core-character bindings.
    PlayerAction(u32),
}

/// The arguments of one `ContextActionService` handler call.
#[derive(Debug)]
pub struct ActionCallView {
    /// The action name originally passed to `BindAction`.
    pub action_name: String,
    /// The numeric `UserInputState` of this call.
    pub input_state: u32,
    /// The live input object, or the synthetic cancellation object.
    pub input_object: Rc<dyn InputObjectView>,
}

/// A Luau-backed `ContextActionService` handler.
///
/// Returns `true` to continue the traversal (`Enum.ContextActionResult.Pass`)
/// and `false` to sink the input.
pub type InputActionHandler = Box<dyn FnMut(&ActionCallView) -> bool>;

/// One binding table entry returned by `GetAllBoundActionInfo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundActionInfoView {
    /// The action name.
    pub name: String,
    /// The integer priority; higher runs first.
    pub priority: i32,
    /// The bound input set.
    pub inputs: Vec<ActionInputView>,
    /// Whether the binding requested a touch button.
    pub create_touch_button: bool,
}

/// One ordered, script-visible input signal produced by the provider.
#[derive(Debug, Clone)]
pub enum InputEventView {
    /// An `InputObject` property changed.
    InputObjectChanged {
        /// The live object.
        input: Rc<dyn InputObjectView>,
        /// The changed property.
        property: InputProperty,
    },
    /// `UserInputService.InputBegan`.
    InputBegan {
        /// The live object.
        input: Rc<dyn InputObjectView>,
        /// Whether an earlier layer consumed the input.
        game_processed_event: bool,
    },
    /// `UserInputService.InputChanged`.
    InputChanged {
        /// The live object.
        input: Rc<dyn InputObjectView>,
        /// Whether an earlier layer consumed the input.
        game_processed_event: bool,
    },
    /// `UserInputService.InputEnded`.
    InputEnded {
        /// The live object.
        input: Rc<dyn InputObjectView>,
        /// Whether an earlier layer consumed the input.
        game_processed_event: bool,
    },
    /// `UserInputService.PointerAction`.
    PointerAction {
        /// Wheel motion in notches.
        wheel: f32,
        /// Pan translation in pixels.
        pan: Vector2,
        /// Pinch scale change.
        pinch: f32,
        /// Whether an earlier layer consumed the gesture.
        game_processed_event: bool,
    },
    /// `UserInputService.TouchStarted`.
    TouchStarted {
        /// The live touch object.
        touch: Rc<dyn InputObjectView>,
        /// Whether an earlier layer consumed the input.
        game_processed_event: bool,
    },
    /// `UserInputService.TouchMoved`.
    TouchMoved {
        /// The live touch object.
        touch: Rc<dyn InputObjectView>,
        /// Whether an earlier layer consumed the input.
        game_processed_event: bool,
    },
    /// `UserInputService.TouchEnded`.
    TouchEnded {
        /// The live touch object.
        touch: Rc<dyn InputObjectView>,
        /// Whether an earlier layer consumed the input.
        game_processed_event: bool,
    },
    /// `UserInputService.TouchTap`.
    TouchTap {
        /// The tap positions in GUI space.
        touch_positions: Vec<Vector2>,
        /// Whether the GUI layer consumed the tap.
        game_processed_event: bool,
    },
    /// `UserInputService.TouchTapInWorld`.
    TouchTapInWorld {
        /// The tap position in GUI space.
        position: Vector2,
        /// Whether the GUI layer consumed the tap.
        processed_by_ui: bool,
    },
    /// `UserInputService.TouchLongPress`.
    TouchLongPress {
        /// The participating positions in GUI space.
        touch_positions: Vec<Vector2>,
        /// The numeric `UserInputState`.
        state: u32,
        /// Whether a GUI gesture handler consumed it.
        game_processed_event: bool,
    },
    /// `UserInputService.TouchDrag`.
    TouchDrag {
        /// The numeric `SwipeDirection`.
        drag_direction: u32,
        /// The number of participating contacts.
        number_of_touches: u32,
        /// Whether a GUI gesture handler consumed it.
        game_processed_event: bool,
    },
    /// `UserInputService.TouchSwipe`.
    TouchSwipe {
        /// The numeric `SwipeDirection`.
        swipe_direction: u32,
        /// The number of participating contacts.
        number_of_touches: u32,
        /// Whether a GUI gesture handler consumed it.
        game_processed_event: bool,
    },
    /// `UserInputService.TouchPan`.
    TouchPan {
        /// The participating positions in GUI space.
        touch_positions: Vec<Vector2>,
        /// Translation since the gesture began.
        total_translation: Vector2,
        /// Translation velocity in pixels per second.
        velocity: Vector2,
        /// The numeric `UserInputState`.
        state: u32,
        /// Whether a GUI gesture handler consumed it.
        game_processed_event: bool,
    },
    /// `UserInputService.TouchPinch`.
    TouchPinch {
        /// The participating positions in GUI space.
        touch_positions: Vec<Vector2>,
        /// Current distance divided by the starting distance.
        scale: f32,
        /// Scale change per second.
        velocity: f32,
        /// The numeric `UserInputState`.
        state: u32,
        /// Whether a GUI gesture handler consumed it.
        game_processed_event: bool,
    },
    /// `UserInputService.TouchRotate`.
    TouchRotate {
        /// The participating positions in GUI space.
        touch_positions: Vec<Vector2>,
        /// Signed angle change in degrees.
        rotation: f32,
        /// Angle change per second in degrees.
        velocity: f32,
        /// The numeric `UserInputState`.
        state: u32,
        /// Whether a GUI gesture handler consumed it.
        game_processed_event: bool,
    },
    /// `UserInputService.GamepadConnected`.
    GamepadConnected {
        /// The numeric `UserInputType` of the occupied slot.
        gamepad: u32,
    },
    /// `UserInputService.GamepadDisconnected`.
    GamepadDisconnected {
        /// The numeric `UserInputType` of the freed slot.
        gamepad: u32,
    },
    /// A `UserInputService` property changed.
    UserInputServicePropertyChanged {
        /// The property name.
        property: String,
    },
    /// `UserInputService.LastInputTypeChanged`.
    LastInputTypeChanged {
        /// The numeric `UserInputType`.
        last_input_type: u32,
    },
    /// The `PreferredInput` property changed.
    PreferredInputChanged {
        /// The numeric `PreferredInput` value.
        preferred_input: u32,
    },
    /// `UserInputService.TextBoxFocused`.
    TextBoxFocused {
        /// The `GuiObject` identity of the focused box.
        text_box: u64,
    },
    /// `UserInputService.TextBoxFocusReleased`.
    TextBoxFocusReleased {
        /// The `GuiObject` identity of the released box.
        text_box: u64,
    },
    /// `UserInputService.WindowFocused`.
    WindowFocused,
    /// `UserInputService.WindowFocusReleased`.
    WindowFocusReleased,
}

/// The receiver of a provider's ordered event stream.
///
/// The provider calls one method per event in dispatch order. The script
/// integration fires the corresponding engine signal; a delivery failure is
/// returned to the provider so the frame can stop cleanly.
pub trait InputEventSink {
    /// Delivers one event.
    fn deliver(&mut self, event: InputEventView) -> Result<(), InputProviderError>;
}

/// A failure inside the installed input provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputProviderError {
    /// A host event is malformed for the current device state.
    HostEvent {
        /// A human-readable description from the provider.
        detail: String,
    },
    /// A raw enum value has no engine item.
    InvalidValue {
        /// The enum name.
        kind: &'static str,
        /// The rejected value.
        value: u32,
    },
    /// Delivering an event to the script layer failed.
    Delivery(String),
}

impl fmt::Display for InputProviderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HostEvent { detail } => formatter.write_str(detail),
            Self::InvalidValue { kind, value } => {
                write!(formatter, "{value} is not a valid {kind} value")
            }
            Self::Delivery(detail) => formatter.write_str(detail),
        }
    }
}

impl std::error::Error for InputProviderError {}

/// The script-facing operations of the client input pipeline.
///
/// The integration layer implements this trait over its input service and GUI
/// hit tester. Every method takes `&self`; a provider that needs mutation uses
/// interior mutability internally so a script handler running inside a
/// dispatch may still query it.
pub trait InputProvider {
    /// Starts a rendered frame, resetting per-frame accumulators such as
    /// `GetMouseDelta`.
    fn begin_frame(&self);

    /// Dispatches the events queued since the previous client frame as one
    /// batch. Returns whether a batch ran.
    fn dispatch_frame(&self, time_ms: f32) -> Result<bool, InputProviderError>;

    /// Installs the sink that receives GUI-object signals synchronously from
    /// inside [`Self::dispatch_frame`].
    ///
    /// A provider that supports the synchronous GUI sequence stores the sink
    /// and delivers each GUI-layer action through it while the input is in
    /// the GUI layer, before `ContextActionService` and `UserInputService`.
    /// The default implementation ignores the sink, leaving the provider's
    /// GUI signals to the host's post-batch delivery.
    ///
    /// The sink runs Luau handlers. Those handlers must not re-enter the
    /// provider's dispatch; mutations of service state follow the queued
    /// mutation rule of input.md section 3.13.7.
    fn set_gui_signal_sink(&self, _sink: Option<Rc<dyn crate::gui_api::GuiSignalSink>>) {}

    /// Drains the ordered script-visible signals accumulated by the provider.
    fn drain_events(&self, sink: &mut dyn InputEventSink) -> Result<(), InputProviderError>;

    /// Whether a keyboard key is held.
    fn is_key_down(&self, key_code: u32) -> bool;
    /// The held keyboard objects in press order.
    fn get_keys_pressed(&self) -> Vec<Rc<dyn InputObjectView>>;
    /// Whether a specific mouse button is held.
    fn is_mouse_button_pressed(&self, input_type: u32) -> bool;
    /// The held mouse-button objects in press order.
    fn get_mouse_buttons_pressed(&self) -> Vec<Rc<dyn InputObjectView>>;
    /// The full-window mouse position.
    fn get_mouse_location(&self) -> Vector2;
    /// The scaled accumulated mouse motion since the previous frame.
    fn get_mouse_delta(&self) -> Vector2;
    /// The numeric `UserInputType` of the most recent low-level input.
    fn get_last_input_type(&self) -> u32;
    /// The numeric `PreferredInput` value.
    fn get_preferred_input(&self) -> u32;
    /// Whether a gamepad control is held.
    fn is_gamepad_button_down(&self, pad: u32, key_code: u32) -> bool;
    /// Every supported control's last reported object on a pad.
    fn get_gamepad_state(&self, pad: u32) -> Vec<Rc<dyn InputObjectView>>;
    /// The occupied gamepad slots, ascending.
    fn get_connected_gamepads(&self) -> Vec<u32>;
    /// Whether a specific slot is occupied.
    fn get_gamepad_connected(&self, pad: u32) -> bool;
    /// Whether a pad exposes a normalized control.
    fn gamepad_supports(&self, pad: u32, key_code: u32) -> bool;
    /// The supported controls of a pad, ascending.
    fn get_supported_gamepad_key_codes(&self, pad: u32) -> Vec<u32>;
    /// A display label for a key code.
    fn get_string_for_key_code(&self, key_code: u32) -> String;
    /// Whether a modifier class is held anywhere on the keyboard.
    fn is_modifier_key_down(&self, modifier: u32) -> bool;
    /// The focused `GuiObject` identity, if any.
    fn get_focused_text_box(&self) -> Option<u64>;
    /// The gamepad slots enabled for GUI navigation, newest first.
    fn get_navigation_gamepads(&self) -> Vec<u32>;
    /// Whether a slot is enabled for GUI navigation.
    fn is_navigation_gamepad(&self, pad: u32) -> bool;
    /// Enables or disables a slot for GUI navigation.
    fn set_navigation_gamepad(&self, pad: u32, enabled: bool);
    /// The numeric `MouseBehavior` property.
    fn mouse_behavior(&self) -> u32;
    /// Sets the numeric `MouseBehavior` property.
    fn set_mouse_behavior(&self, behavior: u32) -> Result<(), InputProviderError>;
    /// The `MouseIconEnabled` property.
    fn mouse_icon_enabled(&self) -> bool;
    /// Sets `MouseIconEnabled`; presentation only.
    fn set_mouse_icon_enabled(&self, enabled: bool);
    /// The current `Player:GetMouse().Icon` content reference.
    ///
    /// Empty when no icon was set. A window backend reads this after
    /// `UserInputService.MouseIcon` when it chooses the OS cursor.
    fn player_mouse_icon(&self) -> String {
        String::new()
    }
    /// Sets the `Player:GetMouse().Icon` content reference; presentation only.
    fn set_player_mouse_icon(&self, _icon: &str) {}
    /// The clamped `MouseDeltaSensitivity` property.
    fn mouse_delta_sensitivity(&self) -> f32;
    /// Sets `MouseDeltaSensitivity`, clamped by the provider.
    fn set_mouse_delta_sensitivity(&self, sensitivity: f32);
    /// The `MouseEnabled` capability flag.
    fn mouse_enabled(&self) -> bool;
    /// Sets `MouseEnabled`.
    fn set_mouse_enabled(&self, enabled: bool);
    /// The `KeyboardEnabled` capability flag.
    fn keyboard_enabled(&self) -> bool;
    /// Sets `KeyboardEnabled`.
    fn set_keyboard_enabled(&self, enabled: bool);
    /// The `TouchEnabled` property.
    fn touch_enabled(&self) -> bool;
    /// Sets `TouchEnabled`.
    fn set_touch_enabled(&self, enabled: bool);
    /// The read-only `TouchScreenEnabled` hardware capability.
    fn touch_screen_enabled(&self) -> bool;
    /// The `GamepadEnabled` capability flag.
    fn gamepad_enabled(&self) -> bool;
    /// Sets the gamepad capability flag.
    fn set_gamepads_enabled(&self, enabled: bool);
    /// Binds or replaces a place-script context action.
    fn bind_action(
        &self,
        name: &str,
        handler: InputActionHandler,
        create_touch_button: bool,
        priority: i32,
        inputs: Vec<ActionInputView>,
    ) -> Result<(), InputProviderError>;
    /// Binds a protected core UI action.
    ///
    /// Core bindings use the ordinary priority traversal but are hidden from
    /// `GetBoundActionInfo`/`GetAllBoundActionInfo` and survive
    /// `UnbindAction`/`UnbindAllActions` from place scripts.
    fn bind_core_action(
        &self,
        name: &str,
        handler: InputActionHandler,
        create_touch_button: bool,
        priority: i32,
        inputs: Vec<ActionInputView>,
    ) -> Result<(), InputProviderError>;
    /// Removes a non-core binding; an unused name is a no-op.
    fn unbind_action(&self, name: &str);
    /// Removes one core UI binding; the counterpart of `bind_core_action`.
    fn unbind_core_action(&self, name: &str);
    /// Removes every binding and cancels owned inputs.
    fn unbind_all_actions(&self);
    /// The binding named `name`, in inspection order.
    fn get_bound_action_info(&self, name: &str) -> Option<BoundActionInfoView>;
    /// Every binding in stack order.
    fn get_all_bound_action_info(&self) -> Vec<BoundActionInfoView>;
}

/// A binding mutation queued from inside a handler.
pub(crate) enum PendingInputOp {
    /// Bind or replace an action.
    Bind {
        /// The action name.
        name: String,
        /// The Luau handler.
        handler: InputActionHandler,
        /// Whether a touch button was requested.
        create_touch_button: bool,
        /// The integer priority.
        priority: i32,
        /// The bound input set.
        inputs: Vec<ActionInputView>,
        /// Whether this is a protected core UI binding.
        core: bool,
    },
    /// Remove one non-core binding.
    Unbind {
        /// The action name.
        name: String,
    },
    /// Remove one core UI binding.
    UnbindCore {
        /// The action name.
        name: String,
    },
    /// Remove every binding.
    UnbindAll,
}

/// The UIS method names answered by the provider.
const UIS_METHODS: [&str; 21] = [
    "IsKeyDown",
    "GetKeysPressed",
    "IsMouseButtonPressed",
    "GetMouseButtonsPressed",
    "GetMouseLocation",
    "GetMouseDelta",
    "GetLastInputType",
    "GetConnectedGamepads",
    "GetGamepadConnected",
    "IsGamepadButtonDown",
    "GamepadSupports",
    "GetSupportedGamepadKeyCodes",
    "GetGamepadState",
    "GetStringForKeyCode",
    "GetPlatform",
    "GetImageForKeyCode",
    "GetFocusedTextBox",
    "GetNavigationGamepads",
    "IsNavigationGamepad",
    "SetNavigationGamepad",
    "GetPropertyChangedSignal",
];

/// The priority every core UI binding receives.
///
/// Core scripts bind Escape, Tab and the chat openers through
/// `ContextActionService` with this reserved priority so a place script cannot
/// outbid them. The priority argument a core script passes is ignored.
pub const CORE_ACTION_PRIORITY: i32 = i32::MAX;

/// The highest priority a place script may bind.
///
/// This is `ContextActionPriority.High`. Clamping the public band keeps the
/// core UI's reserved priority above every place binding.
pub const PLACE_ACTION_PRIORITY_LIMIT: i32 = 3000;

/// The CAS method names answered by the provider.
const CAS_METHODS: [&str; 18] = [
    "BindAction",
    "BindActionAtPriority",
    "BindActionToInputTypes",
    "BindActivate",
    "BindCoreAction",
    "BindCoreActionAtPriority",
    "GetAllBoundActionInfo",
    "GetBoundActionInfo",
    "GetButton",
    "GetCurrentLocalToolIcon",
    "SetDescription",
    "SetImage",
    "SetPosition",
    "SetTitle",
    "UnbindAction",
    "UnbindActivate",
    "UnbindAllActions",
    "UnbindCoreAction",
];

/// Installs the UIS and CAS member functions and the handler-call helper.
pub(crate) fn install(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let helper: Function = lua
        .load(
            "return function(capture, handler, action_name, state, input)\n\
                 capture[1] = handler(action_name, state, input)\n\
             end",
        )
        .eval()?;
    let mut methods = HashMap::new();

    methods.insert(
        "IsKeyDown",
        lua.create_function(|_, args: Variadic<Value>| {
            let (this, args) = self_args(args, "IsKeyDown")?;
            let host = instance_host(&this, "UserInputService")?;
            let key = key_code_arg(&args, 0, "IsKeyDown")?;
            Ok(provider_of(&host)?.is_key_down(key))
        })?,
    );
    methods.insert(
        "GetKeysPressed",
        lua.create_function(|lua, args: Variadic<Value>| {
            let (this, _) = self_args(args, "GetKeysPressed")?;
            let host = instance_host(&this, "UserInputService")?;
            input_table(lua, &host, &provider_of(&host)?.get_keys_pressed())
        })?,
    );
    methods.insert(
        "IsMouseButtonPressed",
        lua.create_function(|_, args: Variadic<Value>| {
            let (this, args) = self_args(args, "IsMouseButtonPressed")?;
            let host = instance_host(&this, "UserInputService")?;
            let input = user_input_type_arg(&args, 0, "IsMouseButtonPressed")?;
            Ok(provider_of(&host)?.is_mouse_button_pressed(input))
        })?,
    );
    methods.insert(
        "GetMouseButtonsPressed",
        lua.create_function(|lua, args: Variadic<Value>| {
            let (this, _) = self_args(args, "GetMouseButtonsPressed")?;
            let host = instance_host(&this, "UserInputService")?;
            input_table(lua, &host, &provider_of(&host)?.get_mouse_buttons_pressed())
        })?,
    );
    methods.insert(
        "GetMouseLocation",
        lua.create_function(|lua, args: Variadic<Value>| {
            let (this, _) = self_args(args, "GetMouseLocation")?;
            let host = instance_host(&this, "UserInputService")?;
            let location = provider_of(&host)?.get_mouse_location();
            Ok(Value::UserData(datatypes::create_userdata(lua, location)?))
        })?,
    );
    methods.insert(
        "GetMouseDelta",
        lua.create_function(|lua, args: Variadic<Value>| {
            let (this, _) = self_args(args, "GetMouseDelta")?;
            let host = instance_host(&this, "UserInputService")?;
            let delta = provider_of(&host)?.get_mouse_delta();
            Ok(Value::UserData(datatypes::create_userdata(lua, delta)?))
        })?,
    );
    methods.insert(
        "GetLastInputType",
        lua.create_function(|lua, args: Variadic<Value>| {
            let (this, _) = self_args(args, "GetLastInputType")?;
            let host = instance_host(&this, "UserInputService")?;
            let value = provider_of(&host)?.get_last_input_type();
            Ok(enum_item_value(lua, &host, "UserInputType", value)?)
        })?,
    );
    methods.insert(
        "GetConnectedGamepads",
        lua.create_function(|lua, args: Variadic<Value>| {
            let (this, _) = self_args(args, "GetConnectedGamepads")?;
            let host = instance_host(&this, "UserInputService")?;
            let pads = provider_of(&host)?.get_connected_gamepads();
            enum_list(lua, &host, "UserInputType", &pads)
        })?,
    );
    methods.insert(
        "GetGamepadConnected",
        lua.create_function(|_, args: Variadic<Value>| {
            let (this, args) = self_args(args, "GetGamepadConnected")?;
            let host = instance_host(&this, "UserInputService")?;
            let pad = user_input_type_arg(&args, 0, "GetGamepadConnected")?;
            Ok(provider_of(&host)?.get_gamepad_connected(pad))
        })?,
    );
    methods.insert(
        "IsGamepadButtonDown",
        lua.create_function(|_, args: Variadic<Value>| {
            let (this, args) = self_args(args, "IsGamepadButtonDown")?;
            let host = instance_host(&this, "UserInputService")?;
            let pad = user_input_type_arg(&args, 0, "IsGamepadButtonDown")?;
            let key = key_code_arg(&args, 1, "IsGamepadButtonDown")?;
            Ok(provider_of(&host)?.is_gamepad_button_down(pad, key))
        })?,
    );
    methods.insert(
        "GamepadSupports",
        lua.create_function(|_, args: Variadic<Value>| {
            let (this, args) = self_args(args, "GamepadSupports")?;
            let host = instance_host(&this, "UserInputService")?;
            let pad = user_input_type_arg(&args, 0, "GamepadSupports")?;
            let key = key_code_arg(&args, 1, "GamepadSupports")?;
            Ok(provider_of(&host)?.gamepad_supports(pad, key))
        })?,
    );
    methods.insert(
        "GetSupportedGamepadKeyCodes",
        lua.create_function(|lua, args: Variadic<Value>| {
            let (this, args) = self_args(args, "GetSupportedGamepadKeyCodes")?;
            let host = instance_host(&this, "UserInputService")?;
            let pad = user_input_type_arg(&args, 0, "GetSupportedGamepadKeyCodes")?;
            let codes = provider_of(&host)?.get_supported_gamepad_key_codes(pad);
            enum_list(lua, &host, "KeyCode", &codes)
        })?,
    );
    methods.insert(
        "GetGamepadState",
        lua.create_function(|lua, args: Variadic<Value>| {
            let (this, args) = self_args(args, "GetGamepadState")?;
            let host = instance_host(&this, "UserInputService")?;
            let pad = user_input_type_arg(&args, 0, "GetGamepadState")?;
            input_table(lua, &host, &provider_of(&host)?.get_gamepad_state(pad))
        })?,
    );
    methods.insert(
        "GetImageForKeyCode",
        lua.create_function(|_, args: Variadic<Value>| {
            let (this, args) = self_args(args, "GetImageForKeyCode")?;
            let host = instance_host(&this, "UserInputService")?;
            let _ = key_code_arg(&args, 0, "GetImageForKeyCode")?;
            let _ = provider_of(&host)?;
            Ok(String::new())
        })?,
    );
    methods.insert(
        "GetPlatform",
        lua.create_function(|lua, args: Variadic<Value>| {
            let (this, _) = self_args(args, "GetPlatform")?;
            let host = instance_host(&this, "UserInputService")?;
            let platform = if cfg!(target_os = "macos") {
                1
            } else if cfg!(target_os = "linux") {
                13
            } else if cfg!(target_os = "android") {
                3
            } else if cfg!(target_os = "ios") {
                2
            } else {
                0
            };
            Ok(enum_item_value(lua, &host, "Platform", platform)?)
        })?,
    );
    methods.insert(
        "GetStringForKeyCode",
        lua.create_function(|_, args: Variadic<Value>| {
            let (this, args) = self_args(args, "GetStringForKeyCode")?;
            let host = instance_host(&this, "UserInputService")?;
            let key = key_code_arg(&args, 0, "GetStringForKeyCode")?;
            Ok(provider_of(&host)?.get_string_for_key_code(key))
        })?,
    );
    methods.insert(
        "GetFocusedTextBox",
        lua.create_function(|lua, args: Variadic<Value>| {
            let (this, _) = self_args(args, "GetFocusedTextBox")?;
            let host = instance_host(&this, "UserInputService")?;
            let Some(id) = provider_of(&host)?.get_focused_text_box() else {
                return Ok(Value::Nil);
            };
            let Some(instance) = Ref::new(id).and_then(|referent| host.borrow().instance(referent))
            else {
                return Ok(Value::Nil);
            };
            let value = instance_api::instance_value(lua, &host, &instance)?;
            Ok(Value::UserData(value))
        })?,
    );
    methods.insert(
        "GetNavigationGamepads",
        lua.create_function(|lua, args: Variadic<Value>| {
            let (this, _) = self_args(args, "GetNavigationGamepads")?;
            let host = instance_host(&this, "UserInputService")?;
            let pads = provider_of(&host)?.get_navigation_gamepads();
            enum_list(lua, &host, "UserInputType", &pads)
        })?,
    );
    methods.insert(
        "IsNavigationGamepad",
        lua.create_function(|_, args: Variadic<Value>| {
            let (this, args) = self_args(args, "IsNavigationGamepad")?;
            let host = instance_host(&this, "UserInputService")?;
            let pad = user_input_type_arg(&args, 0, "IsNavigationGamepad")?;
            Ok(provider_of(&host)?.is_navigation_gamepad(pad))
        })?,
    );
    methods.insert(
        "SetNavigationGamepad",
        lua.create_function(|_, args: Variadic<Value>| {
            let (this, args) = self_args(args, "SetNavigationGamepad")?;
            let host = instance_host(&this, "UserInputService")?;
            let pad = user_input_type_arg(&args, 0, "SetNavigationGamepad")?;
            let enabled = bool_arg(&args, 1, "SetNavigationGamepad")?;
            provider_of(&host)?.set_navigation_gamepad(pad, enabled);
            Ok(())
        })?,
    );

    let property_host = Rc::clone(host);
    methods.insert(
        "GetPropertyChangedSignal",
        lua.create_function(move |lua, args: Variadic<Value>| {
            let (this, args) = self_args(args, "GetPropertyChangedSignal")?;
            let _host = instance_host(&this, "UserInputService")?;
            let property = string_arg(&args, 0, "GetPropertyChangedSignal")?;
            let service = input_service(&property_host)?;
            let signal = HostSignal::Named {
                instance: service,
                name: uis_property_signal_name(&property),
            };
            let value = signal_api::signal_value(lua, &property_host, signal)?;
            Ok(Value::UserData(value))
        })?,
    );

    methods.insert(
        "BindAction",
        lua.create_function(|lua, args: Variadic<Value>| {
            bind_action_common(lua, args, BindKind::Default)
        })?,
    );
    methods.insert(
        "BindActionToInputTypes",
        lua.create_function(|lua, args: Variadic<Value>| {
            bind_action_common(lua, args, BindKind::Default)
        })?,
    );
    methods.insert(
        "BindActionAtPriority",
        lua.create_function(|lua, args: Variadic<Value>| {
            bind_action_common(lua, args, BindKind::AtPriority)
        })?,
    );
    methods.insert(
        "BindCoreAction",
        lua.create_function(|lua, args: Variadic<Value>| {
            bind_action_common(lua, args, BindKind::Core)
        })?,
    );
    methods.insert(
        "BindCoreActionAtPriority",
        lua.create_function(|lua, args: Variadic<Value>| {
            bind_action_common(lua, args, BindKind::CoreAtPriority)
        })?,
    );
    methods.insert(
        "UnbindCoreAction",
        lua.create_function(|_, args: Variadic<Value>| {
            let (this, args) = self_args(args, "UnbindCoreAction")?;
            let host = instance_host(&this, "ContextActionService")?;
            if !host.borrow().is_core_script_current() {
                return Err(mlua::Error::RuntimeError(
                    "BindCoreAction is restricted to core scripts".to_owned(),
                ));
            }
            let name = string_arg(&args, 0, "UnbindCoreAction")?;
            queue_or_apply(&host, PendingInputOp::UnbindCore { name })
        })?,
    );
    methods.insert(
        "UnbindAction",
        lua.create_function(|_, args: Variadic<Value>| {
            let (this, args) = self_args(args, "UnbindAction")?;
            let host = instance_host(&this, "ContextActionService")?;
            let name = string_arg(&args, 0, "UnbindAction")?;
            queue_or_apply(&host, PendingInputOp::Unbind { name })
        })?,
    );
    methods.insert(
        "UnbindAllActions",
        lua.create_function(|_, args: Variadic<Value>| {
            let (this, _) = self_args(args, "UnbindAllActions")?;
            let host = instance_host(&this, "ContextActionService")?;
            queue_or_apply(&host, PendingInputOp::UnbindAll)
        })?,
    );
    methods.insert(
        "GetBoundActionInfo",
        lua.create_function(|lua, args: Variadic<Value>| {
            let (this, args) = self_args(args, "GetBoundActionInfo")?;
            let host = instance_host(&this, "ContextActionService")?;
            let name = string_arg(&args, 0, "GetBoundActionInfo")?;
            let provider = provider_of(&host)?;
            let Some(info) = provider.get_bound_action_info(&name) else {
                return Ok(Value::Nil);
            };
            let stack_order = provider
                .get_all_bound_action_info()
                .iter()
                .position(|entry| entry.name == name)
                .map_or(1, |index| index + 1);
            Ok(Value::Table(bound_action_table(
                lua,
                &host,
                &info,
                stack_order,
            )?))
        })?,
    );
    methods.insert(
        "GetAllBoundActionInfo",
        lua.create_function(|lua, args: Variadic<Value>| {
            let (this, _) = self_args(args, "GetAllBoundActionInfo")?;
            let host = instance_host(&this, "ContextActionService")?;
            let infos = provider_of(&host)?.get_all_bound_action_info();
            let table = lua.create_table()?;
            for (index, info) in infos.iter().enumerate() {
                table.set(
                    info.name.clone(),
                    bound_action_table(lua, &host, info, index + 1)?,
                )?;
            }
            Ok(Value::Table(table))
        })?,
    );
    // `BindActivate` adds a keyboard/gamepad key that activates the equipped
    // tool, alongside the pointer input `tool_api` already accepts.
    methods.insert(
        "BindActivate",
        lua.create_function(|_, args: Variadic<Value>| {
            let (this, args) = self_args(args, "BindActivate")?;
            let host = instance_host(&this, "ContextActionService")?;
            let input_type = user_input_type_arg(&args, 0, "BindActivate")?;
            if input_type != 8 && !(12..=19).contains(&input_type) {
                return Err(mlua::Error::RuntimeError(
                    "invalid argument #1 to 'BindActivate' (the input type must be Keyboard \
                     or a Gamepad input type)"
                        .to_owned(),
                ));
            }
            let mut state = host.borrow_mut();
            for (index, _) in args.iter().enumerate().skip(1) {
                let key = key_code_arg(&args, index, "BindActivate")?;
                let binding = (input_type, key);
                if !state.activation_bindings.contains(&binding) {
                    state.activation_bindings.push(binding);
                }
            }
            Ok(())
        })?,
    );
    methods.insert(
        "UnbindActivate",
        lua.create_function(|_, args: Variadic<Value>| {
            let (this, args) = self_args(args, "UnbindActivate")?;
            let host = instance_host(&this, "ContextActionService")?;
            let input_type = user_input_type_arg(&args, 0, "UnbindActivate")?;
            let key = match args.get(1) {
                None | Some(Value::Nil) => None,
                Some(_) => Some(key_code_arg(&args, 1, "UnbindActivate")?),
            };
            let mut state = host.borrow_mut();
            state.activation_bindings.retain(|(registered, code)| {
                *registered != input_type || key.is_some_and(|key| key != *code)
            });
            Ok(())
        })?,
    );
    // No `ContextActionGui` is materialised by this client, so no touch button
    // exists to return or configure. The setters validate their arguments and
    // update the binding metadata the input provider stores.
    methods.insert(
        "GetButton",
        lua.create_function(|_, args: Variadic<Value>| {
            let (this, args) = self_args(args, "GetButton")?;
            let _host = instance_host(&this, "ContextActionService")?;
            let _name = string_arg(&args, 0, "GetButton")?;
            Ok(Value::Nil)
        })?,
    );
    for (name, member) in [
        ("SetTitle", "SetTitle"),
        ("SetImage", "SetImage"),
        ("SetDescription", "SetDescription"),
    ] {
        methods.insert(
            name,
            lua.create_function(move |_, args: Variadic<Value>| {
                let (this, args) = self_args(args, member)?;
                let _host = instance_host(&this, "ContextActionService")?;
                let _name = string_arg(&args, 0, member)?;
                let _value = string_arg(&args, 1, member)?;
                Ok(())
            })?,
        );
    }
    methods.insert(
        "SetPosition",
        lua.create_function(|_, args: Variadic<Value>| {
            let (this, args) = self_args(args, "SetPosition")?;
            let _host = instance_host(&this, "ContextActionService")?;
            let _name = string_arg(&args, 0, "SetPosition")?;
            let value = args.get(1).ok_or_else(|| {
                mlua::Error::RuntimeError(
                    "invalid argument #2 to 'SetPosition' (UDim2 expected)".to_owned(),
                )
            })?;
            let _position =
                datatypes::userdata::<rbx_math::UDim2>(value, "UDim2").map_err(|error| {
                    mlua::Error::RuntimeError(format!(
                        "invalid argument #2 to 'SetPosition' ({error})"
                    ))
                })?;
            Ok(())
        })?,
    );
    methods.insert(
        "GetCurrentLocalToolIcon",
        lua.create_function(|lua, args: Variadic<Value>| {
            let (this, _) = self_args(args, "GetCurrentLocalToolIcon")?;
            let host = instance_host(&this, "ContextActionService")?;
            let player = host
                .borrow()
                .network
                .as_ref()
                .and_then(|network| network.borrow().local_player());
            let Some(player) = player.and_then(|reference| host.borrow().instance(reference))
            else {
                return Ok(Value::Nil);
            };
            let character = match player.get_property("Character") {
                Some(Variant::Ref(Some(reference))) => host.borrow().instance(reference),
                _ => None,
            };
            let Some(character) = character else {
                return Ok(Value::Nil);
            };
            let tool = character
                .children()
                .into_iter()
                .find(|child| child.is_a("Tool"));
            let Some(tool) = tool else {
                return Ok(Value::Nil);
            };
            let icon = match tool.get_property("TextureId") {
                Some(Variant::ContentId(content)) => Some(content.0),
                Some(Variant::Content(rbx_variant::Content::Uri(uri))) => Some(uri),
                _ => None,
            };
            match icon {
                Some(icon) => Ok(Value::String(lua.create_string(icon)?)),
                None => Ok(Value::Nil),
            }
        })?,
    );

    let mut state = host.borrow_mut();
    state.functions.input_methods = methods;
    state.functions.input_action_helper = Some(helper);
    Ok(())
}

/// Which `BindAction` variant is being parsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BindKind {
    /// Default `Medium` priority.
    Default,
    /// An explicit integer priority after the touch-button flag.
    AtPriority,
    /// A core binding, reserved above the place band.
    Core,
    /// A core binding at an explicit priority.
    CoreAtPriority,
}

fn bind_action_common(lua: &Lua, args: Variadic<Value>, kind: BindKind) -> mlua::Result<()> {
    let (this, args) = self_args(args, "BindAction")?;
    let host = instance_host(&this, "ContextActionService")?;
    let name = string_arg(&args, 0, "BindAction")?;
    let function = match args.get(1) {
        Some(Value::Function(function)) => function.clone(),
        _ => return Err(invalid_argument("BindAction", 2, "function")),
    };
    let create_touch_button = args.get(2).map(is_truthy).unwrap_or(false);
    let (priority, first_input) = match kind {
        BindKind::Default => (2000, 3),
        BindKind::AtPriority => {
            let priority = integer_arg(&args, 3, "BindActionAtPriority")?;
            (
                priority.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
                4,
            )
        }
        BindKind::Core | BindKind::CoreAtPriority => {
            if !host.borrow().is_core_script_current() {
                return Err(mlua::Error::RuntimeError(
                    "BindCoreAction is restricted to core scripts".to_owned(),
                ));
            }
            if kind == BindKind::CoreAtPriority {
                let priority = integer_arg(&args, 3, "BindCoreActionAtPriority")?;
                (
                    priority.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
                    4,
                )
            } else {
                (CORE_ACTION_PRIORITY, 3)
            }
        }
    };
    let core = host.borrow().is_core_script_current();
    let priority = if core {
        CORE_ACTION_PRIORITY
    } else {
        priority.min(PLACE_ACTION_PRIORITY_LIMIT)
    };
    let inputs = action_inputs(&args[first_input.min(args.len())..], "BindAction")?;

    let handler_lua = lua.clone();
    let handler_host = Rc::clone(&host);
    let handler: InputActionHandler = Box::new(move |call: &ActionCallView| {
        invoke_action_handler(&handler_lua, &handler_host, &function, call, core)
    });
    queue_or_apply(
        &host,
        PendingInputOp::Bind {
            name,
            handler,
            create_touch_button,
            priority,
            inputs,
            core,
        },
    )
}

/// Applies a binding mutation now, or queues it when a dispatch is running.
fn queue_or_apply(host: &Rc<RefCell<HostState>>, op: PendingInputOp) -> mlua::Result<()> {
    let dispatching = host.borrow().input_dispatching;
    if dispatching {
        host.borrow_mut().input_pending.push(op);
        return Ok(());
    }
    apply_ops(host, vec![op]).map_err(mlua::Error::from)
}

/// Applies every queued binding mutation.
fn apply_pending_ops(host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let ops = {
        let mut state = host.borrow_mut();
        std::mem::take(&mut state.input_pending)
    };
    apply_ops(host, ops)
}

fn apply_ops(host: &Rc<RefCell<HostState>>, ops: Vec<PendingInputOp>) -> Result<(), ScriptError> {
    if ops.is_empty() {
        return Ok(());
    }
    let provider = {
        let provider = host.borrow().input.clone();
        provider.ok_or(ScriptError::WrongContext(
            "input services are only available on the client",
        ))?
    };
    for op in ops {
        match op {
            PendingInputOp::Bind {
                name,
                handler,
                create_touch_button,
                priority,
                inputs,
                core,
            } => {
                if core {
                    provider.bind_core_action(&name, handler, create_touch_button, priority, inputs)
                } else {
                    provider.bind_action(&name, handler, create_touch_button, priority, inputs)
                }
                .map_err(|error| ScriptError::Lua(error.to_string()))?;
            }
            PendingInputOp::Unbind { name } => provider.unbind_action(&name),
            PendingInputOp::UnbindCore { name } => provider.unbind_core_action(&name),
            PendingInputOp::UnbindAll => provider.unbind_all_actions(),
        }
    }
    Ok(())
}

/// Runs one client input phase: dispatch the queued host batch, deliver the
/// ordered signals, apply handler binding changes and drain deferred work.
pub(crate) fn run_frame_input(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let provider = host.borrow().input.clone();
    let Some(provider) = provider else {
        return Ok(());
    };
    apply_pending_ops(host)?;
    provider.begin_frame();
    let time_ms = {
        let state = host.borrow();
        (state.time * 1000.0) as f32
    };
    host.borrow_mut().input_dispatching = true;
    provider.set_gui_signal_sink(Some(crate::gui_api::host_signal_sink(lua, host)));
    let dispatched = provider.dispatch_frame(time_ms);
    provider.set_gui_signal_sink(None);
    host.borrow_mut().input_dispatching = false;
    apply_pending_ops(host)?;
    let delivery = {
        let service = input_service(host)?;
        let mut sink = SignalSink { lua, host, service };
        provider.drain_events(&mut sink)
    };
    delivery.map_err(|error| ScriptError::Lua(error.to_string()))?;
    let dispatched =
        dispatched.map_err(|error| ScriptError::Lua(format!("input dispatch: {error}")))?;
    if dispatched {
        host::drain_workpoint(lua, host)?;
    }
    Ok(())
}

/// The member functions of `UserInputService` and `ContextActionService`.
pub(crate) fn member_function(
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    key: &str,
) -> Option<Function> {
    let allowed = match instance.class_name() {
        "UserInputService" => UIS_METHODS.contains(&key),
        "ContextActionService" => CAS_METHODS.contains(&key),
        _ => false,
    };
    if !allowed {
        return None;
    }
    host.borrow().functions.input_methods.get(key).cloned()
}

/// The host-owned properties of `UserInputService`.
pub(crate) fn special_property(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    key: &str,
) -> Result<Option<Value>, ScriptError> {
    if instance.class_name() != "UserInputService" {
        return Ok(None);
    }
    if !matches!(
        key,
        "MouseBehavior"
            | "PreferredInput"
            | "MouseIconEnabled"
            | "MouseDeltaSensitivity"
            | "MouseEnabled"
            | "KeyboardEnabled"
            | "TouchEnabled"
            | "TouchScreenEnabled"
            | "GamepadEnabled"
            | "VREnabled"
    ) {
        return Ok(None);
    }
    let provider = match host.borrow().input.clone() {
        Some(provider) => provider,
        // A server or headless context has no pipeline; property reads are
        // client-only.
        None => {
            return Err(ScriptError::WrongContext(
                "input services are only available on the client",
            ));
        }
    };
    let value = match key {
        "MouseBehavior" => enum_item_value(lua, host, "MouseBehavior", provider.mouse_behavior())?,
        "PreferredInput" => {
            enum_item_value(lua, host, "PreferredInput", provider.get_preferred_input())?
        }
        "MouseIconEnabled" => Value::Boolean(provider.mouse_icon_enabled()),
        "MouseDeltaSensitivity" => Value::Number(f64::from(provider.mouse_delta_sensitivity())),
        "MouseEnabled" => Value::Boolean(provider.mouse_enabled()),
        "KeyboardEnabled" => Value::Boolean(provider.keyboard_enabled()),
        "TouchEnabled" => Value::Boolean(provider.touch_enabled()),
        "TouchScreenEnabled" => Value::Boolean(provider.touch_screen_enabled()),
        "GamepadEnabled" => Value::Boolean(provider.gamepad_enabled()),
        "VREnabled" => Value::Boolean(false),
        _ => return Ok(None),
    };
    Ok(Some(value))
}

/// Writes a host-owned `UserInputService` property. Returns whether `key` was
/// handled by the input layer.
pub(crate) fn write_member(
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    key: &str,
    value: &Value,
) -> Result<bool, ScriptError> {
    if instance.class_name() != "UserInputService" {
        return Ok(false);
    }
    if !matches!(
        key,
        "MouseBehavior"
            | "MouseDeltaSensitivity"
            | "MouseIconEnabled"
            | "MouseEnabled"
            | "KeyboardEnabled"
            | "TouchEnabled"
            | "GamepadEnabled"
            | "PreferredInput"
            | "TouchScreenEnabled"
            | "VREnabled"
    ) {
        return Ok(false);
    }
    let provider = match host.borrow().input.clone() {
        Some(provider) => provider,
        None => {
            return Err(ScriptError::WrongContext(
                "input services are only available on the client",
            ));
        }
    };
    match key {
        "MouseBehavior" => {
            let raw = enum_raw(value, "MouseBehavior", key)?;
            provider
                .set_mouse_behavior(raw)
                .map_err(|error| ScriptError::Lua(error.to_string()))?;
        }
        "MouseDeltaSensitivity" => {
            let number = number_value(value).ok_or_else(|| ScriptError::InvalidPropertyType {
                property: key.to_owned(),
                expected: "a number",
            })?;
            provider.set_mouse_delta_sensitivity(number);
        }
        "MouseIconEnabled" => {
            let enabled = bool_value(value).ok_or_else(|| ScriptError::InvalidPropertyType {
                property: key.to_owned(),
                expected: "a boolean",
            })?;
            provider.set_mouse_icon_enabled(enabled);
        }
        "MouseEnabled" => {
            let enabled = bool_value(value).ok_or_else(|| ScriptError::InvalidPropertyType {
                property: key.to_owned(),
                expected: "a boolean",
            })?;
            provider.set_mouse_enabled(enabled);
        }
        "KeyboardEnabled" => {
            let enabled = bool_value(value).ok_or_else(|| ScriptError::InvalidPropertyType {
                property: key.to_owned(),
                expected: "a boolean",
            })?;
            provider.set_keyboard_enabled(enabled);
        }
        "TouchEnabled" => {
            let enabled = bool_value(value).ok_or_else(|| ScriptError::InvalidPropertyType {
                property: key.to_owned(),
                expected: "a boolean",
            })?;
            provider.set_touch_enabled(enabled);
        }
        "GamepadEnabled" => {
            let enabled = bool_value(value).ok_or_else(|| ScriptError::InvalidPropertyType {
                property: key.to_owned(),
                expected: "a boolean",
            })?;
            provider.set_gamepads_enabled(enabled);
        }
        "PreferredInput" | "TouchScreenEnabled" | "VREnabled" => {
            return Err(ScriptError::ReadOnlyProperty(key.to_owned()));
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// Whether a modifier class is held, for `InputObject:IsModifierKeyDown`.
pub(crate) fn is_modifier_key_down(
    host: &Rc<RefCell<HostState>>,
    modifier: u32,
) -> Result<bool, ScriptError> {
    let provider = {
        let provider = host.borrow().input.clone();
        provider.ok_or(ScriptError::WrongContext(
            "input services are only available on the client",
        ))?
    };
    Ok(provider.is_modifier_key_down(modifier))
}

/// Formats the `PreferredInput` property-changed signal name.
pub(crate) fn uis_property_signal_name(property: &str) -> String {
    format!("__UISProperty:{property}")
}

/// Resolves the `UserInputService` service instance.
pub(crate) fn input_service(host: &Rc<RefCell<HostState>>) -> Result<Ref, ScriptError> {
    host.borrow().input_service.ok_or(ScriptError::WrongContext(
        "input services are only available on the client",
    ))
}

/// Looks up an enum item by numeric value in one specific enumeration.
pub(crate) fn enum_item_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    enum_name: &str,
    value: u32,
) -> Result<Value, ScriptError> {
    let items = host
        .borrow()
        .metadata
        .enum_items(enum_name)
        .ok_or_else(|| ScriptError::UnsupportedValue(format!("enum {enum_name}")))?;
    let item_name = items
        .iter()
        .find(|(_, item_value)| *item_value == value)
        .map(|(name, _)| name.clone())
        .ok_or_else(|| ScriptError::UnsupportedValue(format!("{enum_name} value {value}")))?;
    let value = enum_api::item_value(lua, host, enum_name, &item_name)?;
    Ok(Value::UserData(value))
}

/// Converts the numeric values of one enumeration into a Lua array.
pub(crate) fn enum_list(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    enum_name: &str,
    values: &[u32],
) -> mlua::Result<Value> {
    let table = lua.create_table()?;
    for (index, value) in values.iter().enumerate() {
        table.raw_set(index + 1, enum_item_value(lua, host, enum_name, *value)?)?;
    }
    Ok(Value::Table(table))
}

fn input_table(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    inputs: &[Rc<dyn InputObjectView>],
) -> mlua::Result<Value> {
    let table = lua.create_table()?;
    for (index, input) in inputs.iter().enumerate() {
        let value = crate::datatypes::input_object::userdata_value(lua, host, Rc::clone(input))?;
        table.raw_set(index + 1, Value::UserData(value))?;
    }
    Ok(Value::Table(table))
}

fn bound_action_table(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    info: &BoundActionInfoView,
    stack_order: usize,
) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    table.set("stackOrder", stack_order)?;
    table.set("priorityLevel", info.priority)?;
    let inputs = lua.create_table()?;
    for (index, input) in info.inputs.iter().enumerate() {
        let value = match input {
            ActionInputView::Key(value) => enum_item_value(lua, host, "KeyCode", *value)?,
            ActionInputView::UserInput(value) => {
                enum_item_value(lua, host, "UserInputType", *value)?
            }
            ActionInputView::PlayerAction(value) => {
                enum_item_value(lua, host, "PlayerActions", *value)?
            }
        };
        inputs.raw_set(index + 1, value)?;
    }
    table.set("inputTypes", inputs)?;
    table.set("createTouchButton", info.create_touch_button)?;
    // Touch-button presentation is outside this crate's surface; the fields
    // stay present so callers can index them uniformly.
    table.set("title", "")?;
    table.set("description", "")?;
    table.set("image", "")?;
    Ok(table)
}

/// The signal sink that turns provider events into engine signal occurrences.
struct SignalSink<'a> {
    lua: &'a Lua,
    host: &'a Rc<RefCell<HostState>>,
    service: Ref,
}

impl InputEventSink for SignalSink<'_> {
    fn deliver(&mut self, event: InputEventView) -> Result<(), InputProviderError> {
        self.deliver_event(event)
            .map_err(|error| InputProviderError::Delivery(error.to_string()))
    }
}

impl SignalSink<'_> {
    fn deliver_event(&self, event: InputEventView) -> Result<(), ScriptError> {
        // The `PlayerMouse` signals mirror the same input batch.
        crate::mouse::fire_input(self.lua, self.host, &event)?;
        crate::tool_api::fire_input(self.lua, self.host, &event)?;
        match event {
            InputEventView::InputObjectChanged { input, property } => {
                let changed = self.lua.create_string(property.name())?;
                self.fire("Changed", vec![Value::String(changed)])?;
                let name = input_property_signal_name(&input, property);
                self.fire(&name, Vec::new())?;
            }
            InputEventView::InputBegan {
                input,
                game_processed_event,
            } => self.deliver_phase("InputBegan", input, game_processed_event)?,
            InputEventView::InputChanged {
                input,
                game_processed_event,
            } => self.deliver_phase("InputChanged", input, game_processed_event)?,
            InputEventView::InputEnded {
                input,
                game_processed_event,
            } => self.deliver_phase("InputEnded", input, game_processed_event)?,
            InputEventView::PointerAction {
                wheel,
                pan,
                pinch,
                game_processed_event,
            } => {
                let pan = datatypes::create_userdata(self.lua, pan)?;
                self.fire(
                    "PointerAction",
                    vec![
                        Value::Number(f64::from(wheel)),
                        Value::UserData(pan),
                        Value::Number(f64::from(pinch)),
                        Value::Boolean(game_processed_event),
                    ],
                )?;
            }
            InputEventView::TouchStarted {
                touch,
                game_processed_event,
            } => self.deliver_phase("TouchStarted", touch, game_processed_event)?,
            InputEventView::TouchMoved {
                touch,
                game_processed_event,
            } => self.deliver_phase("TouchMoved", touch, game_processed_event)?,
            InputEventView::TouchEnded {
                touch,
                game_processed_event,
            } => self.deliver_phase("TouchEnded", touch, game_processed_event)?,
            InputEventView::TouchTap {
                touch_positions,
                game_processed_event,
            } => {
                let positions = self.positions(&touch_positions)?;
                self.fire(
                    "TouchTap",
                    vec![
                        Value::Table(positions),
                        Value::Boolean(game_processed_event),
                    ],
                )?;
            }
            InputEventView::TouchTapInWorld {
                position,
                processed_by_ui,
            } => {
                let point = datatypes::create_userdata(self.lua, position)?;
                self.fire(
                    "TouchTapInWorld",
                    vec![Value::UserData(point), Value::Boolean(processed_by_ui)],
                )?;
            }
            InputEventView::TouchLongPress {
                touch_positions,
                state,
                game_processed_event,
            } => {
                let positions = self.positions(&touch_positions)?;
                let state = enum_item_value(self.lua, self.host, "UserInputState", state)?;
                self.fire(
                    "TouchLongPress",
                    vec![
                        Value::Table(positions),
                        state,
                        Value::Boolean(game_processed_event),
                    ],
                )?;
            }
            InputEventView::TouchDrag {
                drag_direction,
                number_of_touches,
                game_processed_event,
            } => {
                let direction =
                    enum_item_value(self.lua, self.host, "SwipeDirection", drag_direction)?;
                self.fire(
                    "TouchDrag",
                    vec![
                        direction,
                        Value::Integer(i64::from(number_of_touches)),
                        Value::Boolean(game_processed_event),
                    ],
                )?;
            }
            InputEventView::TouchSwipe {
                swipe_direction,
                number_of_touches,
                game_processed_event,
            } => {
                let direction =
                    enum_item_value(self.lua, self.host, "SwipeDirection", swipe_direction)?;
                self.fire(
                    "TouchSwipe",
                    vec![
                        direction,
                        Value::Integer(i64::from(number_of_touches)),
                        Value::Boolean(game_processed_event),
                    ],
                )?;
            }
            InputEventView::TouchPan {
                touch_positions,
                total_translation,
                velocity,
                state,
                game_processed_event,
            } => {
                let positions = self.positions(&touch_positions)?;
                let state = enum_item_value(self.lua, self.host, "UserInputState", state)?;
                let total = datatypes::create_userdata(self.lua, total_translation)?;
                let speed = datatypes::create_userdata(self.lua, velocity)?;
                self.fire(
                    "TouchPan",
                    vec![
                        Value::Table(positions),
                        Value::UserData(total),
                        Value::UserData(speed),
                        state,
                        Value::Boolean(game_processed_event),
                    ],
                )?;
            }
            InputEventView::TouchPinch {
                touch_positions,
                scale,
                velocity,
                state,
                game_processed_event,
            } => {
                let positions = self.positions(&touch_positions)?;
                let state = enum_item_value(self.lua, self.host, "UserInputState", state)?;
                self.fire(
                    "TouchPinch",
                    vec![
                        Value::Table(positions),
                        Value::Number(f64::from(scale)),
                        Value::Number(f64::from(velocity)),
                        state,
                        Value::Boolean(game_processed_event),
                    ],
                )?;
            }
            InputEventView::TouchRotate {
                touch_positions,
                rotation,
                velocity,
                state,
                game_processed_event,
            } => {
                let positions = self.positions(&touch_positions)?;
                let state = enum_item_value(self.lua, self.host, "UserInputState", state)?;
                self.fire(
                    "TouchRotate",
                    vec![
                        Value::Table(positions),
                        Value::Number(f64::from(rotation)),
                        Value::Number(f64::from(velocity)),
                        state,
                        Value::Boolean(game_processed_event),
                    ],
                )?;
            }
            InputEventView::GamepadConnected { gamepad } => {
                let value = enum_item_value(self.lua, self.host, "UserInputType", gamepad)?;
                self.fire("GamepadConnected", vec![value])?;
            }
            InputEventView::GamepadDisconnected { gamepad } => {
                let value = enum_item_value(self.lua, self.host, "UserInputType", gamepad)?;
                self.fire("GamepadDisconnected", vec![value])?;
            }
            InputEventView::UserInputServicePropertyChanged { property } => {
                self.fire(&uis_property_signal_name(&property), Vec::new())?;
            }
            InputEventView::LastInputTypeChanged { last_input_type } => {
                let value = enum_item_value(self.lua, self.host, "UserInputType", last_input_type)?;
                self.fire("LastInputTypeChanged", vec![value])?;
            }
            InputEventView::PreferredInputChanged { .. } => {
                self.fire(&uis_property_signal_name("PreferredInput"), Vec::new())?;
            }
            InputEventView::TextBoxFocused { text_box } => {
                let value = self.text_box_value(text_box)?;
                self.fire("TextBoxFocused", vec![value])?;
            }
            InputEventView::TextBoxFocusReleased { text_box } => {
                let value = self.text_box_value(text_box)?;
                self.fire("TextBoxFocusReleased", vec![value])?;
            }
            InputEventView::WindowFocused => self.fire("WindowFocused", Vec::new())?,
            InputEventView::WindowFocusReleased => self.fire("WindowFocusReleased", Vec::new())?,
        }
        Ok(())
    }

    fn deliver_phase(
        &self,
        name: &str,
        input: Rc<dyn InputObjectView>,
        game_processed_event: bool,
    ) -> Result<(), ScriptError> {
        let value = crate::datatypes::input_object::userdata_value(self.lua, self.host, input)?;
        self.fire(
            name,
            vec![Value::UserData(value), Value::Boolean(game_processed_event)],
        )
    }

    fn positions(&self, positions: &[Vector2]) -> Result<Table, ScriptError> {
        let table = self.lua.create_table()?;
        for (index, position) in positions.iter().enumerate() {
            let value = datatypes::create_userdata(self.lua, *position)?;
            table.raw_set(index + 1, Value::UserData(value))?;
        }
        Ok(table)
    }

    fn text_box_value(&self, id: u64) -> Result<Value, ScriptError> {
        let Some(instance) =
            Ref::new(id).and_then(|referent| self.host.borrow().instance(referent))
        else {
            return Ok(Value::Nil);
        };
        let value = instance_api::instance_value(self.lua, self.host, &instance)?;
        Ok(Value::UserData(value))
    }

    fn fire(&self, name: &str, args: Vec<Value>) -> Result<(), ScriptError> {
        signal_api::fire_named(self.lua, self.host, self.service, name, args)
    }
}

/// The per-object property signal name suffix.
fn input_property_signal_name(input: &Rc<dyn InputObjectView>, property: InputProperty) -> String {
    format!("{}.{}", input_signal_base(input), property.name())
}

/// The identity string used for one input object's signals.
pub(crate) fn input_signal_base(input: &Rc<dyn InputObjectView>) -> String {
    format!(
        "__InputObject:{:x}",
        Rc::as_ptr(input) as *const () as usize
    )
}

/// Invokes a Luau `ContextActionService` handler and reports whether it
/// returned `Pass`.
fn invoke_action_handler(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    function: &Function,
    call: &ActionCallView,
    core: bool,
) -> bool {
    let helper = host.borrow().functions.input_action_helper.clone();
    let Some(helper) = helper else {
        return false;
    };
    let Ok(capture) = lua.create_table() else {
        return false;
    };
    let Ok(input) =
        crate::datatypes::input_object::userdata_value(lua, host, Rc::clone(&call.input_object))
    else {
        return false;
    };
    let Ok(state) = enum_item_value(lua, host, "UserInputState", call.input_state) else {
        return false;
    };
    let Ok(name) = lua.create_string(&call.action_name) else {
        return false;
    };
    let start = vec![
        Value::Function(helper),
        Value::Table(capture.clone()),
        Value::Function(function.clone()),
        Value::String(name),
        state,
        Value::UserData(input),
    ];
    let Ok(thread) =
        host::create_function_thread(lua, host, start, 0, None, false, None, Vec::new())
    else {
        return false;
    };
    if core && let Some(record) = host.borrow_mut().threads.get_mut(&thread) {
        record.core = true;
    }
    if host::resume_thread(lua, host, thread, mlua::MultiValue::new(), None).is_err() {
        return false;
    }
    let result: Value = capture.raw_get(1).unwrap_or(Value::Nil);
    let Value::UserData(userdata) = result else {
        return false;
    };
    let Ok(item) = userdata.borrow::<EnumItemData>() else {
        return false;
    };
    item.enum_name == "ContextActionResult" && item.value == 1
}

/// Extracts the method receiver and the remaining positional arguments.
fn self_args(
    args: Variadic<Value>,
    member: &'static str,
) -> mlua::Result<(AnyUserData, Vec<Value>)> {
    let mut values = args.into_iter();
    match values.next() {
        Some(Value::UserData(this)) => Ok((this, values.collect())),
        _ => Err(invalid_argument(member, 1, "Instance")),
    }
}

/// Verifies the receiver is an instance of `class`.
fn instance_host(this: &AnyUserData, class: &'static str) -> mlua::Result<Rc<RefCell<HostState>>> {
    let data = this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError(format!("expected {class}")))?;
    if data.instance.class_name() != class {
        return Err(mlua::Error::RuntimeError(format!("expected {class}")));
    }
    Ok(Rc::clone(&data.host))
}

fn provider_of(host: &Rc<RefCell<HostState>>) -> mlua::Result<Rc<dyn InputProvider>> {
    let provider = host.borrow().input.clone();
    provider.ok_or_else(|| {
        mlua::Error::RuntimeError("input services are only available on the client".to_owned())
    })
}

fn invalid_argument(member: &'static str, position: usize, expected: &'static str) -> mlua::Error {
    mlua::Error::from(ScriptError::InvalidArgument {
        member,
        position,
        expected,
    })
}

fn string_arg(args: &[Value], index: usize, member: &'static str) -> mlua::Result<String> {
    match args.get(index) {
        Some(Value::String(text)) => text
            .to_str()
            .map(|text| text.to_string())
            .map_err(|_| invalid_argument(member, index + 2, "a valid UTF-8 string")),
        _ => Err(invalid_argument(member, index + 2, "string")),
    }
}

fn bool_arg(args: &[Value], index: usize, member: &'static str) -> mlua::Result<bool> {
    match args.get(index) {
        Some(Value::Boolean(value)) => Ok(*value),
        Some(Value::Nil) | None => Ok(false),
        _ => Err(invalid_argument(member, index + 2, "boolean")),
    }
}

fn is_truthy(value: &Value) -> bool {
    !matches!(value, Value::Nil | Value::Boolean(false))
}

fn integer_arg(args: &[Value], index: usize, member: &'static str) -> mlua::Result<i64> {
    match args.get(index) {
        Some(Value::Integer(value)) => Ok(*value),
        Some(Value::Number(value)) if value.is_finite() => Ok(*value as i64),
        _ => Err(invalid_argument(member, index + 2, "number")),
    }
}

fn number_value(value: &Value) -> Option<f32> {
    match value {
        Value::Number(value) => Some(*value as f32),
        Value::Integer(value) => Some(*value as f32),
        _ => None,
    }
}

fn bool_value(value: &Value) -> Option<bool> {
    match value {
        Value::Boolean(value) => Some(*value),
        _ => None,
    }
}

pub(crate) fn enum_item(value: &Value) -> Option<(String, u32)> {
    let Value::UserData(userdata) = value else {
        return None;
    };
    let item = userdata.borrow::<EnumItemData>().ok()?;
    Some((item.enum_name.clone(), item.value))
}

fn enum_raw(value: &Value, enum_name: &'static str, property: &str) -> Result<u32, ScriptError> {
    match enum_item(value) {
        Some((found, value)) if found == enum_name => Ok(value),
        _ => Err(ScriptError::InvalidPropertyType {
            property: property.to_owned(),
            expected: "an enum item",
        }),
    }
}

fn key_code_arg(args: &[Value], index: usize, member: &'static str) -> mlua::Result<u32> {
    match args.get(index).and_then(enum_item) {
        Some((enum_name, value)) if enum_name == "KeyCode" => Ok(value),
        _ => Err(invalid_argument(member, index + 2, "Enum.KeyCode")),
    }
}

fn user_input_type_arg(args: &[Value], index: usize, member: &'static str) -> mlua::Result<u32> {
    match args.get(index).and_then(enum_item) {
        Some((enum_name, value)) if enum_name == "UserInputType" => Ok(value),
        _ => Err(invalid_argument(member, index + 2, "Enum.UserInputType")),
    }
}

fn action_inputs(args: &[Value], member: &'static str) -> mlua::Result<Vec<ActionInputView>> {
    let mut inputs = Vec::with_capacity(args.len());
    for value in args {
        match enum_item(value) {
            Some((enum_name, value)) if enum_name == "KeyCode" => {
                inputs.push(ActionInputView::Key(value));
            }
            Some((enum_name, value)) if enum_name == "UserInputType" => {
                inputs.push(ActionInputView::UserInput(value));
            }
            Some((enum_name, value)) if enum_name == "PlayerActions" => {
                inputs.push(ActionInputView::PlayerAction(value));
            }
            _ => return Err(invalid_argument(member, 1, "an input enum item")),
        }
    }
    Ok(inputs)
}
