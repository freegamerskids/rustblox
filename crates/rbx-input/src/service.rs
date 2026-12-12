//! `UserInputService`, the dispatch pipeline and the device state it owns.
//!
//! [`UserInputService::dispatch_batch`] runs the canonical layer sequence for
//! every host event: object mutation, last/preferred input bookkeeping, core
//! UI and GUI sink decisions, `ContextActionService`, world input and finally
//! the `UserInputService` signal. Every script-visible signal is appended to
//! the list returned by [`UserInputService::drain_events`].

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use rbx_math::{Vector2, Vector3};

use crate::context_action::ContextActionService;
use crate::enums::{
    InputObjectProperty, KeyCode, ModifierKey, MouseBehavior, PreferredInput, UserInputState,
    UserInputType,
};
use crate::events::InputEvent;
use crate::gui::{
    GuiDelivery, GuiHitTest, GuiLayerObserver, GuiNavigationDirection, GuiNavigationTarget,
    GuiPointer, GuiPointerKind, GuiTarget, GuiTargetId, NoGui, SelectionBehavior, WorldInput,
};
use crate::host::{
    GamepadKind, HostEvent, HostGamepadAxis, HostGamepadButton, HostKey, HostMouseButton,
    HostTouchPhase,
};
use crate::object::InputObject;
use crate::touch::{LONG_PRESS_DURATION, TAP_MAX_DURATION, TOUCH_SLOP, TouchTracker};

/// Device classes available on the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceCapabilities {
    /// Whether the device has a touch screen.
    pub touch_screen: bool,
    /// Whether a keyboard and mouse are present.
    pub keyboard_mouse: bool,
    /// Whether gamepads are supported.
    pub gamepads: bool,
}

impl Default for DeviceCapabilities {
    fn default() -> Self {
        Self {
            touch_screen: false,
            keyboard_mouse: true,
            gamepads: true,
        }
    }
}

/// A malformed or out-of-order host event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputError {
    /// A gamepad slot outside `1..=8`.
    InvalidGamepadSlot(u8),
    /// A connection for an already occupied slot.
    GamepadSlotOccupied(u8),
    /// A disconnect or control event for a slot with no pad.
    GamepadSlotEmpty(u8),
}

impl fmt::Display for InputError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidGamepadSlot(slot) => {
                write!(formatter, "gamepad slot {slot} is outside 1..=8")
            }
            Self::GamepadSlotOccupied(slot) => {
                write!(formatter, "gamepad slot {slot} is already occupied")
            }
            Self::GamepadSlotEmpty(slot) => {
                write!(formatter, "gamepad slot {slot} has no connected pad")
            }
        }
    }
}

impl std::error::Error for InputError {}

#[derive(Debug, Clone)]
struct HeldKey {
    code: KeyCode,
    input: InputObject,
}

#[derive(Debug, Clone)]
struct HeldMouseButton {
    button: UserInputType,
    input: InputObject,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveKind {
    Key(KeyCode),
    MouseButton(UserInputType),
    Touch(u64),
    Gamepad(KeyCode),
}

#[derive(Debug, Clone)]
struct ActiveInput {
    input: InputObject,
    kind: ActiveKind,
    last_processed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaptureKey {
    Mouse(UserInputType),
}

#[derive(Debug, Clone)]
struct GuiCapture {
    key: CaptureKey,
    target: GuiTarget,
    /// Whether the press was claimed for the processed flag. A right-button
    /// activation capture may be delivered without being claimed by
    /// `InputSink.Activate`.
    claimed: bool,
}

struct PadState {
    kind: GamepadKind,
    controls: Vec<(KeyCode, InputObject)>,
    held: Vec<KeyCode>,
    trigger_active: [bool; 2],
    trigger_pressure: [f32; 2],
    trigger_reported: [f32; 2],
    stick_raw: [[f32; 2]; 2],
    stick_reported: [[f32; 2]; 2],
    stick_sampled: [bool; 2],
}

impl fmt::Debug for PadState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PadState")
            .field("kind", &self.kind)
            .field("controls", &self.controls.len())
            .field("held", &self.held)
            .finish()
    }
}

/// The standardized controls every recognized pad exposes.
const GAMEPAD_CONTROLS: [KeyCode; 18] = [
    KeyCode::ButtonX,
    KeyCode::ButtonY,
    KeyCode::ButtonA,
    KeyCode::ButtonB,
    KeyCode::ButtonR1,
    KeyCode::ButtonL1,
    KeyCode::ButtonR2,
    KeyCode::ButtonL2,
    KeyCode::ButtonR3,
    KeyCode::ButtonL3,
    KeyCode::ButtonStart,
    KeyCode::ButtonSelect,
    KeyCode::DPadLeft,
    KeyCode::DPadRight,
    KeyCode::DPadUp,
    KeyCode::DPadDown,
    KeyCode::Thumbstick1,
    KeyCode::Thumbstick2,
];

/// The client input service and its dispatch pipeline.
pub struct UserInputService {
    capabilities: DeviceCapabilities,
    client_size: Vector2,
    gui_inset: Vector2,
    window_focused: bool,
    mouse_enabled: bool,
    keyboard_enabled: bool,
    touch_enabled: bool,
    gamepads_enabled: bool,
    mouse_behavior: MouseBehavior,
    mouse_delta_sensitivity: f32,
    mouse_location: Vector2,
    lock_position: Vector2,
    mouse_delta_raw: Vector2,
    wheel_accumulator: f32,
    mouse_movement: Option<InputObject>,
    mouse_wheel: Option<InputObject>,
    held_keys: Vec<HeldKey>,
    held_mouse_buttons: Vec<HeldMouseButton>,
    active: Vec<ActiveInput>,
    touches: TouchTracker,
    pads: [Option<PadState>; 8],
    captures: Vec<GuiCapture>,
    suppressed_keys: Vec<KeyCode>,
    last_input_type: UserInputType,
    preferred_input: PreferredInput,
    keyboard_mouse_used: bool,
    focused_text_box: Option<GuiTarget>,
    motion: Vec<(crate::host::DeviceMotionKind, InputObject)>,
    navigation_gamepads: Vec<UserInputType>,
    last_click: Vec<(GuiTargetId, f32, u32)>,
    last_gamepad_kind: GamepadKind,
    events: Vec<InputEvent>,
    context_action: ContextActionService,
    gui: Box<dyn GuiHitTest>,
    gui_observer: Option<Rc<RefCell<dyn GuiLayerObserver>>>,
    selected: Option<GuiTarget>,
    navigation_enabled: bool,
    auto_select_gui_enabled: bool,
    stick_direction: Option<GuiNavigationDirection>,
    world: Option<Box<dyn WorldInput>>,
    now: f32,
    pending_touch_moves: Vec<u64>,
    moved_touch_ids: Vec<u64>,
    touch_core_consumed: bool,
}

impl fmt::Debug for UserInputService {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UserInputService")
            .field("capabilities", &self.capabilities)
            .field("client_size", &self.client_size)
            .field("gui_inset", &self.gui_inset)
            .field("window_focused", &self.window_focused)
            .field("mouse_behavior", &self.mouse_behavior)
            .field("held_keys", &self.held_keys.len())
            .field("held_mouse_buttons", &self.held_mouse_buttons.len())
            .field("active", &self.active.len())
            .field("events", &self.events.len())
            .finish()
    }
}

impl UserInputService {
    /// Creates a service with no GUI objects and no world input.
    pub fn new(capabilities: DeviceCapabilities) -> Self {
        let preferred_input = initial_preferred_input(capabilities);
        Self {
            capabilities,
            client_size: Vector2::ZERO,
            gui_inset: Vector2::ZERO,
            window_focused: true,
            mouse_enabled: capabilities.keyboard_mouse,
            keyboard_enabled: capabilities.keyboard_mouse,
            touch_enabled: capabilities.touch_screen,
            gamepads_enabled: capabilities.gamepads,
            mouse_behavior: MouseBehavior::Default,
            mouse_delta_sensitivity: 1.0,
            mouse_location: Vector2::ZERO,
            lock_position: Vector2::ZERO,
            mouse_delta_raw: Vector2::ZERO,
            wheel_accumulator: 0.0,
            mouse_movement: None,
            mouse_wheel: None,
            held_keys: Vec::new(),
            held_mouse_buttons: Vec::new(),
            active: Vec::new(),
            touches: TouchTracker::default(),
            pads: std::array::from_fn(|_| None),
            captures: Vec::new(),
            suppressed_keys: Vec::new(),
            last_input_type: UserInputType::None,
            preferred_input,
            keyboard_mouse_used: false,
            focused_text_box: None,
            motion: Vec::new(),
            navigation_gamepads: Vec::new(),
            last_click: Vec::new(),
            last_gamepad_kind: GamepadKind::Xbox,
            events: Vec::new(),
            context_action: ContextActionService::new(),
            gui: Box::new(NoGui),
            gui_observer: None,
            selected: None,
            navigation_enabled: false,
            auto_select_gui_enabled: false,
            stick_direction: None,
            world: None,
            now: 0.0,
            pending_touch_moves: Vec::new(),
            moved_touch_ids: Vec::new(),
            touch_core_consumed: false,
        }
    }

    /// Replaces the GUI layer implementation.
    pub fn set_gui(&mut self, gui: Box<dyn GuiHitTest>) {
        self.gui = gui;
    }

    /// Installs the synchronous GUI-layer observer.
    ///
    /// The observer runs inside the dispatch, before the same input reaches
    /// `ContextActionService` or `UserInputService`.
    pub fn set_gui_observer(&mut self, observer: Option<Rc<RefCell<dyn GuiLayerObserver>>>) {
        self.gui_observer = observer;
    }

    /// The current gamepad-navigation selection.
    pub fn selected_object(&self) -> Option<&GuiTarget> {
        self.selected.as_ref()
    }

    /// Replaces the gamepad-navigation selection without firing a delivery.
    ///
    /// A script write to `GuiService.SelectedObject` uses this path; the
    /// script layer fires the selection pair itself.
    pub fn set_selected_object(&mut self, target: Option<GuiTarget>) {
        self.selected = target;
    }

    /// Whether gamepad GUI navigation is enabled.
    pub fn gui_navigation_enabled(&self) -> bool {
        self.navigation_enabled
    }

    /// Sets whether gamepad GUI navigation is enabled.
    pub fn set_gui_navigation_enabled(&mut self, enabled: bool) {
        self.navigation_enabled = enabled;
    }

    /// Whether the Select button or Backslash starts a selection.
    pub fn auto_select_gui_enabled(&self) -> bool {
        self.auto_select_gui_enabled
    }

    /// Sets whether the Select button or Backslash starts a selection.
    pub fn set_auto_select_gui_enabled(&mut self, enabled: bool) {
        self.auto_select_gui_enabled = enabled;
    }

    /// Delivers one GUI-layer action, notifying the observer synchronously.
    fn deliver_gui(&mut self, delivery: GuiDelivery<'_>) {
        if let Some(observer) = self.gui_observer.clone() {
            observer.borrow_mut().observe_delivery(&delivery);
        }
        self.gui.deliver(delivery);
    }

    /// Runs one pointer hit test, notifying the observer synchronously.
    fn query_gui_hits(&mut self, pointer: GuiPointer) -> Vec<GuiTarget> {
        let hits = self.gui.hit_test(pointer);
        if let Some(observer) = self.gui_observer.clone() {
            observer.borrow_mut().observe_hit_test(pointer, &hits);
        }
        hits
    }

    /// Replaces the world input layer implementation.
    pub fn set_world_input(&mut self, world: Box<dyn WorldInput>) {
        self.world = Some(world);
    }

    /// The `ContextActionService` driven by this pipeline.
    pub fn context_action(&mut self) -> &mut ContextActionService {
        &mut self.context_action
    }

    /// The `ContextActionService` without mutable access.
    pub fn context_action_ref(&self) -> &ContextActionService {
        &self.context_action
    }

    /// Takes the ordered observable events accumulated so far.
    pub fn drain_events(&mut self) -> Vec<InputEvent> {
        std::mem::take(&mut self.events)
    }

    /// The observable events accumulated so far, without draining them.
    pub fn events(&self) -> &[InputEvent] {
        &self.events
    }

    /// Sets the client-area size in pixels; the centre used by
    /// `MouseBehavior.LockCenter`.
    pub fn set_client_size(&mut self, size: Vector2) {
        self.client_size = size;
        if self.mouse_behavior == MouseBehavior::LockCenter {
            self.lock_position = self.centre();
        }
    }

    /// Sets the top-left GUI inset.
    pub fn set_gui_inset(&mut self, inset: Vector2) {
        self.gui_inset = inset;
    }

    /// The configured `MouseBehavior` property.
    pub fn mouse_behavior(&self) -> MouseBehavior {
        self.mouse_behavior
    }

    /// Whether the client window has keyboard focus.
    pub fn is_window_focused(&self) -> bool {
        self.window_focused
    }

    /// Whether core UI (top bar, menu, chat) owns the keyboard.
    pub fn core_ui_has_keyboard_focus(&mut self) -> bool {
        self.gui.core_ui_has_keyboard_focus()
    }

    /// Whether the configured lock is in force right now.
    ///
    /// A window backend uses this to grab and hide the OS pointer; it is
    /// false while the window is unfocused, while a modal button overrides the
    /// lock and while the behavior is `Default`.
    pub fn is_effectively_locked(&self) -> bool {
        self.effective_locked()
    }

    /// Sets `MouseBehavior`. The property value is kept even while a modal
    /// button or an unfocused window makes the effective behaviour `Default`.
    pub fn set_mouse_behavior(&mut self, behavior: MouseBehavior) {
        match behavior {
            MouseBehavior::Default => {
                if self.mouse_behavior != MouseBehavior::Default && self.effective_locked() {
                    self.mouse_location = self.lock_position;
                }
                self.mouse_behavior = MouseBehavior::Default;
            }
            MouseBehavior::LockCenter => {
                self.mouse_behavior = MouseBehavior::LockCenter;
                self.lock_position = self.centre();
            }
            MouseBehavior::LockCurrentPosition => {
                self.lock_position = if self.effective_locked() {
                    self.lock_position
                } else {
                    self.mouse_location
                };
                self.mouse_behavior = MouseBehavior::LockCurrentPosition;
            }
        }
    }

    /// The clamped `MouseDeltaSensitivity` property.
    pub fn mouse_delta_sensitivity(&self) -> f32 {
        self.mouse_delta_sensitivity
    }

    /// Sets `MouseDeltaSensitivity`, clamped to `0..=10`.
    pub fn set_mouse_delta_sensitivity(&mut self, sensitivity: f32) {
        self.mouse_delta_sensitivity = sensitivity.clamp(0.0, 10.0);
    }

    /// The full-window mouse location, in client pixels.
    pub fn get_mouse_location(&self) -> Vector2 {
        self.current_reported_position()
    }

    /// The scaled accumulated mouse motion since the previous frame, and only
    /// while the mouse is effectively locked.
    pub fn get_mouse_delta(&self) -> Vector2 {
        if self.effective_locked() {
            self.mouse_delta_raw * self.mouse_delta_sensitivity
        } else {
            Vector2::ZERO
        }
    }

    /// Starts a rendered frame: resets the per-frame `GetMouseDelta`
    /// accumulator.
    pub fn begin_frame(&mut self) {
        self.mouse_delta_raw = Vector2::ZERO;
    }

    /// The most recent low-level input type.
    pub fn get_last_input_type(&self) -> UserInputType {
        self.last_input_type
    }

    /// The computed read-only `PreferredInput` value.
    pub fn preferred_input(&self) -> PreferredInput {
        self.preferred_input
    }

    /// Whether a keyboard key is held.
    pub fn is_key_down(&self, key_code: KeyCode) -> bool {
        self.held_keys.iter().any(|held| held.code == key_code)
    }

    /// The held keyboard inputs in press order.
    pub fn get_keys_pressed(&self) -> Vec<InputObject> {
        self.held_keys
            .iter()
            .map(|held| held.input.clone())
            .collect()
    }

    /// Whether a specific mouse button is held.
    pub fn is_mouse_button_pressed(&self, button: UserInputType) -> bool {
        matches!(
            button,
            UserInputType::MouseButton1 | UserInputType::MouseButton2 | UserInputType::MouseButton3
        ) && self
            .held_mouse_buttons
            .iter()
            .any(|held| held.button == button)
    }

    /// The held mouse-button inputs in press order.
    pub fn get_mouse_buttons_pressed(&self) -> Vec<InputObject> {
        self.held_mouse_buttons
            .iter()
            .map(|held| held.input.clone())
            .collect()
    }

    /// Whether a modifier class is held anywhere on the keyboard.
    pub fn is_modifier_key_down(&self, modifier: ModifierKey) -> bool {
        match modifier {
            ModifierKey::Shift => {
                self.is_key_down(KeyCode::LeftShift) || self.is_key_down(KeyCode::RightShift)
            }
            ModifierKey::Ctrl => {
                self.is_key_down(KeyCode::LeftControl) || self.is_key_down(KeyCode::RightControl)
            }
            ModifierKey::Alt => {
                self.is_key_down(KeyCode::LeftAlt) || self.is_key_down(KeyCode::RightAlt)
            }
            ModifierKey::Meta => {
                self.is_key_down(KeyCode::LeftMeta) || self.is_key_down(KeyCode::RightMeta)
            }
        }
    }

    /// The focused `TextBox`, if any.
    pub fn get_focused_text_box(&self) -> Option<GuiTargetId> {
        self.focused_text_box.as_ref().map(|target| target.id)
    }

    /// Focuses a `TextBox`, firing `TextBox.Focused` then
    /// `UserInputService.TextBoxFocused`. Another focused box is released
    /// first.
    pub fn capture_text_box_focus(&mut self, target: GuiTarget) {
        self.focus_text_box(target);
    }

    /// Releases the focused `TextBox`, firing `TextBox.FocusLost` then
    /// `UserInputService.TextBoxFocusReleased`.
    pub fn release_text_box_focus(&mut self, enter_pressed: bool) {
        self.release_focused_text_box(enter_pressed, None);
    }

    /// The device capabilities supplied at construction.
    pub fn capabilities(&self) -> DeviceCapabilities {
        self.capabilities
    }

    /// Whether mouse input delivery is enabled.
    pub fn mouse_enabled(&self) -> bool {
        self.mouse_enabled
    }

    /// Whether keyboard input delivery is enabled.
    pub fn keyboard_enabled(&self) -> bool {
        self.keyboard_enabled
    }

    /// Whether touch input delivery is enabled.
    pub fn touch_enabled(&self) -> bool {
        self.touch_enabled
    }

    /// Whether the device has a touch screen, independent of
    /// `TouchEnabled`.
    pub fn touch_screen_enabled(&self) -> bool {
        self.capabilities.touch_screen
    }

    /// Whether gamepad input delivery is enabled.
    pub fn gamepads_enabled(&self) -> bool {
        self.gamepads_enabled
    }

    /// Sets the mouse capability. Disabling cancels held buttons and clears
    /// the query state.
    pub fn set_mouse_enabled(&mut self, enabled: bool) {
        if self.mouse_enabled == enabled {
            return;
        }
        self.mouse_enabled = enabled;
        if !enabled {
            self.cancel_active_where(|input| {
                matches!(
                    input.user_input_type(),
                    UserInputType::MouseButton1
                        | UserInputType::MouseButton2
                        | UserInputType::MouseButton3
                )
            });
            self.held_mouse_buttons.clear();
            self.captures
                .retain(|capture| !matches!(capture.key, CaptureKey::Mouse(_)));
            self.mouse_delta_raw = Vector2::ZERO;
            self.wheel_accumulator = 0.0;
        }
    }

    /// Sets the keyboard capability. Disabling cancels held keys.
    pub fn set_keyboard_enabled(&mut self, enabled: bool) {
        if self.keyboard_enabled == enabled {
            return;
        }
        self.keyboard_enabled = enabled;
        if !enabled {
            self.cancel_active_where(|input| input.user_input_type() == UserInputType::Keyboard);
            self.held_keys.clear();
        }
    }

    /// Sets the touch capability. Disabling cancels active contacts.
    pub fn set_touch_enabled(&mut self, enabled: bool) {
        if self.touch_enabled == enabled {
            return;
        }
        self.touch_enabled = enabled;
        if !enabled {
            self.cancel_all_touches(true);
        }
        self.events
            .push(InputEvent::UserInputServicePropertyChanged {
                property: "TouchEnabled".to_owned(),
            });
    }

    /// Marks the platform as having a touch screen.
    ///
    /// A host calls this when the window delivers its first touch contact or
    /// when it boots a touch-capable profile. `TouchScreenEnabled` changes to
    /// `true`, touch delivery is switched on unless a script already disabled
    /// it, and both property-changed signals are queued.
    pub fn enable_touch_screen(&mut self) {
        if self.capabilities.touch_screen {
            return;
        }
        self.capabilities.touch_screen = true;
        self.events
            .push(InputEvent::UserInputServicePropertyChanged {
                property: "TouchScreenEnabled".to_owned(),
            });
        if !self.touch_enabled {
            self.touch_enabled = true;
            self.events
                .push(InputEvent::UserInputServicePropertyChanged {
                    property: "TouchEnabled".to_owned(),
                });
        }
        self.recompute_preferred_input();
    }

    /// Sets the gamepad capability. Disabling cancels held pad inputs and
    /// forgets connected pads.
    pub fn set_gamepads_enabled(&mut self, enabled: bool) {
        if self.gamepads_enabled == enabled {
            return;
        }
        self.gamepads_enabled = enabled;
        if !enabled {
            self.cancel_active_where(|input| input.user_input_type().is_gamepad());
            for pad in &mut self.pads {
                *pad = None;
            }
            self.navigation_gamepads.clear();
            self.recompute_preferred_input();
        }
    }

    /// Whether at least one gamepad is connected and gamepads are enabled.
    pub fn gamepad_enabled(&self) -> bool {
        self.gamepads_enabled && self.capabilities.gamepads && self.pads.iter().any(Option::is_some)
    }

    /// The occupied gamepad slots, ascending.
    pub fn get_connected_gamepads(&self) -> Vec<UserInputType> {
        (1..=8_u8)
            .filter_map(|slot| {
                self.pads[usize::from(slot - 1)]
                    .as_ref()
                    .map(|_| UserInputType::from_gamepad_slot(slot).expect("slot is valid"))
            })
            .collect()
    }

    /// Whether a specific slot is occupied.
    pub fn get_gamepad_connected(&self, pad: UserInputType) -> bool {
        pad.gamepad_slot()
            .and_then(|slot| self.pads[usize::from(slot - 1)].as_ref())
            .is_some()
    }

    /// Whether a pad supports a normalized control.
    pub fn gamepad_supports(&self, pad: UserInputType, key_code: KeyCode) -> bool {
        self.pad(pad)
            .is_some_and(|state| state.controls.iter().any(|(code, _)| *code == key_code))
    }

    /// The supported normalized controls of a pad, ascending.
    pub fn get_supported_gamepad_key_codes(&self, pad: UserInputType) -> Vec<KeyCode> {
        self.pad(pad)
            .map(|state| state.controls.iter().map(|(code, _)| *code).collect())
            .unwrap_or_default()
    }

    /// Whether a digital button or trigger is held on a pad.
    pub fn is_gamepad_button_down(&self, pad: UserInputType, key_code: KeyCode) -> bool {
        let Some(state) = self.pad(pad) else {
            return false;
        };
        if key_code == KeyCode::ButtonL2 {
            return state.trigger_active[0];
        }
        if key_code == KeyCode::ButtonR2 {
            return state.trigger_active[1];
        }
        state.held.contains(&key_code)
    }

    /// Every supported control's last reported `InputObject`, ascending by
    /// `KeyCode`. An unconnected pad returns an empty array.
    pub fn get_gamepad_state(&self, pad: UserInputType) -> Vec<InputObject> {
        self.pad(pad)
            .map(|state| {
                state
                    .controls
                    .iter()
                    .map(|(_, input)| input.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Gamepad slots enabled for GUI navigation, newest first.
    pub fn get_navigation_gamepads(&self) -> Vec<UserInputType> {
        self.navigation_gamepads.clone()
    }

    /// Enables or disables a slot for GUI navigation only.
    pub fn set_navigation_gamepad(&mut self, pad: UserInputType, enabled: bool) {
        if !self.get_gamepad_connected(pad) {
            return;
        }
        self.navigation_gamepads.retain(|entry| *entry != pad);
        if enabled {
            self.navigation_gamepads.insert(0, pad);
        }
    }

    /// Whether a slot is enabled for GUI navigation.
    pub fn is_navigation_gamepad(&self, pad: UserInputType) -> bool {
        self.navigation_gamepads.contains(&pad)
    }

    /// A display label for a key code. The label never affects matching.
    pub fn get_string_for_key_code(&self, key_code: KeyCode) -> String {
        if key_code.is_gamepad() {
            return gamepad_label(key_code, self.last_gamepad_kind).to_owned();
        }
        key_code.name().to_owned()
    }

    /// The last reported device-motion object for a sensor, if any.
    pub fn get_device_motion(&self, kind: crate::host::DeviceMotionKind) -> Option<InputObject> {
        self.motion
            .iter()
            .find(|(entry_kind, _)| *entry_kind == kind)
            .map(|(_, input)| input.clone())
    }

    fn pad(&self, pad: UserInputType) -> Option<&PadState> {
        pad.gamepad_slot()
            .and_then(|slot| self.pads[usize::from(slot - 1)].as_ref())
    }

    fn pad_mut(&mut self, pad: UserInputType) -> Option<&mut PadState> {
        pad.gamepad_slot()
            .and_then(|slot| self.pads[usize::from(slot - 1)].as_mut())
    }

    fn centre(&self) -> Vector2 {
        self.client_size / 2.0
    }

    /// The configured lock is effective when the window is focused, a modal
    /// button is absent or the right button is held, and the behavior is not
    /// `Default`.
    fn effective_locked(&self) -> bool {
        if !self.window_focused || self.mouse_behavior == MouseBehavior::Default {
            return false;
        }
        let right_down = self
            .held_mouse_buttons
            .iter()
            .any(|held| held.button == UserInputType::MouseButton2);
        !self.gui.has_modal_button() || right_down
    }

    fn current_reported_position(&self) -> Vector2 {
        if self.effective_locked() {
            self.lock_position
        } else {
            self.mouse_location
        }
    }

    fn gui_pointer_position(&self) -> Vector2 {
        self.current_reported_position() - self.gui_inset
    }

    fn emit_changes(&mut self, input: &InputObject, changed: Vec<InputObjectProperty>) {
        for property in changed {
            self.events.push(InputEvent::InputObjectChanged {
                input: input.clone(),
                property,
            });
        }
    }

    fn push_active(&mut self, kind: ActiveKind, input: &InputObject) {
        self.active.push(ActiveInput {
            input: input.clone(),
            kind,
            last_processed: false,
        });
    }

    fn mark_active_processed(&mut self, input: &InputObject, processed: bool) {
        if let Some(active) = self
            .active
            .iter_mut()
            .find(|active| active.input.ptr_eq(input))
        {
            active.last_processed = processed;
        }
    }

    fn remove_active(&mut self, input: &InputObject) {
        self.active.retain(|active| !active.input.ptr_eq(input));
    }

    fn observe_input_type(&mut self, input_type: UserInputType) {
        if input_type == UserInputType::Keyboard
            || matches!(
                input_type,
                UserInputType::MouseButton1
                    | UserInputType::MouseButton2
                    | UserInputType::MouseButton3
                    | UserInputType::MouseWheel
                    | UserInputType::MouseMovement
            )
        {
            self.keyboard_mouse_used = true;
        }
        if self.last_input_type != input_type {
            self.last_input_type = input_type;
            self.events.push(InputEvent::LastInputTypeChanged {
                last_input_type: input_type,
            });
        }
        self.recompute_preferred_input();
    }

    fn recompute_preferred_input(&mut self) {
        let candidate = match self.last_input_type {
            UserInputType::Gamepad1
            | UserInputType::Gamepad2
            | UserInputType::Gamepad3
            | UserInputType::Gamepad4
            | UserInputType::Gamepad5
            | UserInputType::Gamepad6
            | UserInputType::Gamepad7
            | UserInputType::Gamepad8 => PreferredInput::Gamepad,
            UserInputType::Touch => {
                if self.keyboard_mouse_used {
                    PreferredInput::KeyboardAndMouse
                } else {
                    PreferredInput::Touch
                }
            }
            UserInputType::Keyboard
            | UserInputType::MouseButton1
            | UserInputType::MouseButton2
            | UserInputType::MouseButton3
            | UserInputType::MouseWheel
            | UserInputType::MouseMovement => PreferredInput::KeyboardAndMouse,
            _ => self.preferred_input,
        };
        let candidate = self.fallback_if_unavailable(candidate);
        self.set_preferred_input(candidate);
    }

    fn fallback_if_unavailable(&self, candidate: PreferredInput) -> PreferredInput {
        let available = match candidate {
            PreferredInput::KeyboardAndMouse => self.capabilities.keyboard_mouse,
            PreferredInput::Gamepad => {
                self.gamepads_enabled
                    && self.capabilities.gamepads
                    && self.pads.iter().any(Option::is_some)
            }
            PreferredInput::Touch => self.capabilities.touch_screen,
            PreferredInput::MicroGamepad => false,
        };
        if available {
            return candidate;
        }
        if self.capabilities.touch_screen && !self.capabilities.keyboard_mouse {
            PreferredInput::Touch
        } else if self.capabilities.keyboard_mouse {
            PreferredInput::KeyboardAndMouse
        } else if self.capabilities.gamepads && self.pads.iter().any(Option::is_some) {
            PreferredInput::Gamepad
        } else {
            candidate
        }
    }

    fn set_preferred_input(&mut self, value: PreferredInput) {
        if self.preferred_input != value {
            self.preferred_input = value;
            self.events.push(InputEvent::PreferredInputChanged {
                preferred_input: value,
            });
        }
    }

    /// Dispatches one host batch with the given timestamp in milliseconds.
    pub fn dispatch_batch(
        &mut self,
        time_ms: f32,
        host_events: &[HostEvent],
    ) -> Result<(), InputError> {
        self.now = time_ms;
        self.touches.begin_batch(time_ms);
        self.touch_core_consumed = false;
        self.moved_touch_ids.clear();
        // Cursor motion coalesces across the whole batch, so at most one
        // `MouseMovement` change is emitted. The physical position is updated
        // as the moves are read so later discrete events see it.
        let mut motion: Option<(f32, f32, f32, f32)> = None;
        let mut index = 0;
        while index < host_events.len() {
            match &host_events[index] {
                HostEvent::CursorMove { x, y, dx, dy } => {
                    if self.mouse_enabled && self.window_focused {
                        self.mouse_location = Vector2::new(*x, *y);
                    }
                    motion = Some(match motion {
                        Some((_, _, sum_dx, sum_dy)) => (*x, *y, sum_dx + *dx, sum_dy + *dy),
                        None => (*x, *y, *dx, *dy),
                    });
                    index += 1;
                }
                HostEvent::GamepadButton { .. } | HostEvent::GamepadAxis { .. } => {
                    let end = gamepad_run_end(host_events, index);
                    let mut run: Vec<HostEvent> = host_events[index..end].to_vec();
                    run.sort_by_key(gamepad_event_order);
                    for event in &run {
                        self.handle_host_event(event)?;
                    }
                    index = end;
                }
                event => {
                    if matches!(
                        event,
                        HostEvent::Touch { .. } | HostEvent::WindowFocus { .. }
                    ) && !matches!(
                        event,
                        HostEvent::Touch {
                            phase: HostTouchPhase::Move,
                            ..
                        }
                    ) {
                        self.flush_pending_touch_moves();
                    }
                    self.handle_host_event(event)?;
                    index += 1;
                }
            }
        }
        self.flush_pending_touch_moves();
        if let Some((x, y, dx, dy)) = motion.take() {
            self.handle_cursor_move(x, y, dx, dy);
        }
        if self.touches.has_contacts() {
            let core_consumed = self.touch_core_consumed;
            self.touches
                .evaluate(time_ms, self.gui.as_mut(), &mut self.events, core_consumed);
            self.touches.remove_ended();
        }
        self.reset_stationary_touch_deltas();
        Ok(())
    }

    fn handle_host_event(&mut self, event: &HostEvent) -> Result<(), InputError> {
        if !self.window_focused && !matches!(event, HostEvent::WindowFocus { .. }) {
            return Ok(());
        }
        match event {
            HostEvent::Key {
                physical,
                state,
                repeat,
            } => self.handle_key(*physical, *state, *repeat),
            HostEvent::Text { text } => self.handle_text(text),
            HostEvent::CursorMove { .. } => {}
            HostEvent::MouseButton { button, state } => match state {
                crate::host::HostButtonState::Down => self.press_mouse_button(*button),
                crate::host::HostButtonState::Up => self.release_mouse_button(*button),
            },
            HostEvent::Wheel { notches } => self.handle_wheel(*notches),
            HostEvent::Touch { id, phase, x, y } => self.handle_touch(*id, *phase, *x, *y),
            HostEvent::GamepadConnected { slot, kind } => self.connect_gamepad(*slot, *kind)?,
            HostEvent::GamepadDisconnected { slot } => self.disconnect_gamepad(*slot)?,
            HostEvent::GamepadButton {
                slot,
                button,
                value,
            } => self.handle_gamepad_button(*slot, *button, *value)?,
            HostEvent::GamepadAxis { slot, axis, value } => {
                self.handle_gamepad_axis(*slot, *axis, *value)?;
            }
            HostEvent::WindowFocus { focused } => self.handle_window_focus(*focused),
            HostEvent::DeviceMotion { kind, value } => self.handle_device_motion(*kind, *value),
        }
        Ok(())
    }

    fn handle_key(&mut self, physical: HostKey, state: crate::host::HostButtonState, repeat: bool) {
        if !self.keyboard_enabled || !self.window_focused {
            return;
        }
        let Some(code) = KeyCode::from_host_key(physical) else {
            return;
        };
        if repeat {
            // An auto-repeat never produces a second `InputBegan`/`InputEnded`
            // pair, but a focused `TextBox` repeats the edit the key performs.
            if self.suppressed_keys.contains(&code) {
                return;
            }
            if let Some(target) = self.focused_text_box.clone()
                && !self.gui.core_ui_has_keyboard_focus()
            {
                let input = InputObject::fresh(
                    UserInputType::Keyboard,
                    code,
                    UserInputState::Begin,
                    Vector3::ZERO,
                    Vector3::ZERO,
                );
                self.deliver_gui(GuiDelivery::KeyRepeat {
                    target: &target,
                    input: &input,
                });
            }
            return;
        }
        match state {
            crate::host::HostButtonState::Down => {
                if repeat || self.suppressed_keys.contains(&code) {
                    return;
                }
                if self.held_keys.iter().any(|held| held.code == code) {
                    return;
                }
                let input = InputObject::fresh(
                    UserInputType::Keyboard,
                    code,
                    UserInputState::Begin,
                    Vector3::ZERO,
                    Vector3::ZERO,
                );
                self.held_keys.push(HeldKey {
                    code,
                    input: input.clone(),
                });
                self.push_active(ActiveKind::Key(code), &input);
                let processed = self.dispatch_input(&input);
                self.mark_active_processed(&input, processed);
            }
            crate::host::HostButtonState::Up => {
                if self
                    .suppressed_keys
                    .iter()
                    .position(|key| *key == code)
                    .is_some()
                {
                    self.suppressed_keys.retain(|key| *key != code);
                    return;
                }
                let Some(position) = self.held_keys.iter().position(|held| held.code == code)
                else {
                    return;
                };
                let held = self.held_keys.remove(position);
                let changed = held.input.update(None, None, Some(UserInputState::End));
                self.emit_changes(&held.input, changed);
                self.dispatch_input(&held.input);
                self.remove_active(&held.input);
            }
        }
    }

    fn handle_text(&mut self, text: &str) {
        if !self.keyboard_enabled || !self.window_focused {
            return;
        }
        if self.gui.core_ui_has_keyboard_focus() {
            return;
        }
        let Some(target) = self.focused_text_box.clone() else {
            return;
        };
        self.deliver_gui(GuiDelivery::TextInput {
            target: &target,
            text,
        });
    }

    fn handle_cursor_move(&mut self, x: f32, y: f32, dx: f32, dy: f32) {
        if !self.mouse_enabled || !self.window_focused {
            return;
        }
        self.mouse_location = Vector2::new(x, y);
        let locked = self.effective_locked();
        let reported = if locked {
            self.lock_position
        } else {
            self.mouse_location
        };
        let scaled = Vector2::new(dx, dy) * self.mouse_delta_sensitivity;
        if locked {
            self.mouse_delta_raw = self.mouse_delta_raw + Vector2::new(dx, dy);
        }
        let position = Vector3::new(
            reported.x - self.gui_inset.x,
            reported.y - self.gui_inset.y,
            0.0,
        );
        let delta = Vector3::new(scaled.x, scaled.y, 0.0);
        let existing = self.mouse_movement.clone();
        let input = if let Some(input) = existing {
            let changed = input.update(Some(position), Some(delta), None);
            self.emit_changes(&input, changed);
            input
        } else {
            let input = InputObject::fresh(
                UserInputType::MouseMovement,
                KeyCode::None,
                UserInputState::Change,
                position,
                delta,
            );
            self.mouse_movement = Some(input.clone());
            input
        };
        self.dispatch_input(&input);
    }

    fn handle_wheel(&mut self, notches: f32) {
        if !self.mouse_enabled || !self.window_focused || !notches.is_finite() {
            return;
        }
        let notches = notches.clamp(-1000.0, 1000.0);
        let total = self.wheel_accumulator + notches;
        let whole = if total >= 0.0 {
            total.floor()
        } else {
            total.ceil()
        };
        self.wheel_accumulator = total - whole;
        let count = whole.abs() as u64;
        let direction = if whole >= 0.0 { 1.0 } else { -1.0 };
        for _ in 0..count {
            let reported = self.current_reported_position() - self.gui_inset;
            let position = Vector3::new(reported.x, reported.y, direction);
            let delta = Vector3::new(0.0, 0.0, direction);
            let existing = self.mouse_wheel.clone();
            let input = if let Some(input) = existing {
                let changed = input.update(Some(position), Some(delta), None);
                self.emit_changes(&input, changed);
                input
            } else {
                let input = InputObject::fresh(
                    UserInputType::MouseWheel,
                    KeyCode::None,
                    UserInputState::Change,
                    position,
                    delta,
                );
                self.mouse_wheel = Some(input.clone());
                input
            };
            let processed = self.dispatch_input(&input);
            self.events.push(InputEvent::PointerAction {
                wheel: direction,
                pan: Vector2::ZERO,
                pinch: 0.0,
                game_processed_event: processed,
            });
        }
    }

    fn press_mouse_button(&mut self, button: HostMouseButton) {
        if !self.mouse_enabled || !self.window_focused {
            return;
        }
        let kind = button.user_input_type();
        if self.is_mouse_button_pressed(kind) {
            return;
        }
        let position = self.gui_pointer_position();
        let input = InputObject::fresh(
            kind,
            KeyCode::None,
            UserInputState::Begin,
            Vector3::new(position.x, position.y, 0.0),
            Vector3::ZERO,
        );
        self.held_mouse_buttons.push(HeldMouseButton {
            button: kind,
            input: input.clone(),
        });
        self.push_active(ActiveKind::MouseButton(kind), &input);
        let processed = self.dispatch_input(&input);
        self.mark_active_processed(&input, processed);
    }

    fn release_mouse_button(&mut self, button: HostMouseButton) {
        if !self.mouse_enabled || !self.window_focused {
            return;
        }
        let kind = button.user_input_type();
        let Some(position) = self
            .held_mouse_buttons
            .iter()
            .position(|held| held.button == kind)
        else {
            return;
        };
        let held = self.held_mouse_buttons.remove(position);
        let pointer = self.gui_pointer_position();
        let changed = held.input.update(
            Some(Vector3::new(pointer.x, pointer.y, 0.0)),
            None,
            Some(UserInputState::End),
        );
        self.emit_changes(&held.input, changed);
        self.dispatch_input(&held.input);
        self.remove_active(&held.input);
    }

    fn handle_touch(&mut self, id: u64, phase: HostTouchPhase, x: f32, y: f32) {
        if !self.touch_enabled || !self.window_focused {
            return;
        }
        let position = Vector2::new(x, y) - self.gui_inset;
        match phase {
            HostTouchPhase::Start => {
                self.flush_pending_touch_moves();
                if self.touches.get(id).is_some() {
                    self.cancel_touch_contact(id);
                }
                let input = InputObject::fresh(
                    UserInputType::Touch,
                    KeyCode::None,
                    UserInputState::Begin,
                    Vector3::new(position.x, position.y, 0.0),
                    Vector3::ZERO,
                );
                self.touches
                    .start_contact(id, input.clone(), position, self.now);
                self.push_active(ActiveKind::Touch(id), &input);
                let processed = self.dispatch_input(&input);
                self.mark_active_processed(&input, processed);
            }
            HostTouchPhase::Move => {
                if self.touches.get(id).is_some_and(|contact| !contact.ended) {
                    self.touches.move_contact(id, position, self.now);
                    if !self.pending_touch_moves.contains(&id) {
                        self.pending_touch_moves.push(id);
                    }
                    if !self.moved_touch_ids.contains(&id) {
                        self.moved_touch_ids.push(id);
                    }
                }
            }
            HostTouchPhase::End | HostTouchPhase::Cancel => {
                self.flush_pending_touch_moves();
                let Some(contact) = self.touches.get(id).cloned() else {
                    return;
                };
                if contact.ended {
                    return;
                }
                let cancelled = phase == HostTouchPhase::Cancel;
                let moved = contact.position != contact.batch_start_position;
                let changed = contact.input.update(
                    None,
                    if moved { None } else { Some(Vector3::ZERO) },
                    Some(if cancelled {
                        UserInputState::Cancel
                    } else {
                        UserInputState::End
                    }),
                );
                self.emit_changes(&contact.input, changed);
                let processed = self.dispatch_input(&contact.input);
                self.touches.end_contact(id, cancelled, processed, self.now);
                self.remove_active(&contact.input);
            }
        }
    }

    fn flush_pending_touch_moves(&mut self) {
        let pending = std::mem::take(&mut self.pending_touch_moves);
        for id in pending {
            let Some(contact) = self.touches.get(id).cloned() else {
                continue;
            };
            if contact.ended {
                continue;
            }
            let delta = contact.position - contact.previous_reported;
            if delta == Vector2::ZERO {
                continue;
            }
            if let Some(contact) = self.touches.get_mut(id) {
                contact.previous_reported = contact.position;
            }
            let changed = contact.input.update(
                Some(Vector3::new(contact.position.x, contact.position.y, 0.0)),
                Some(Vector3::new(delta.x, delta.y, 0.0)),
                Some(UserInputState::Change),
            );
            self.emit_changes(&contact.input, changed);
            self.dispatch_input(&contact.input);
        }
    }

    fn reset_stationary_touch_deltas(&mut self) {
        let moved = std::mem::take(&mut self.moved_touch_ids);
        let contacts = self.touches.contacts().to_vec();
        for contact in contacts {
            if contact.ended || moved.contains(&contact.id) {
                continue;
            }
            let changed = contact.input.update(None, Some(Vector3::ZERO), None);
            self.emit_changes(&contact.input, changed);
        }
    }

    fn connect_gamepad(&mut self, slot: u8, kind: GamepadKind) -> Result<(), InputError> {
        if !(1..=8).contains(&slot) {
            return Err(InputError::InvalidGamepadSlot(slot));
        }
        let index = usize::from(slot - 1);
        if self.pads[index].is_some() {
            return Err(InputError::GamepadSlotOccupied(slot));
        }
        if !self.gamepads_enabled || !self.capabilities.gamepads || !self.window_focused {
            return Ok(());
        }
        let pad = UserInputType::from_gamepad_slot(slot).expect("slot is valid");
        let controls = GAMEPAD_CONTROLS
            .iter()
            .map(|&code| {
                (
                    code,
                    InputObject::fresh(
                        pad,
                        code,
                        UserInputState::None,
                        Vector3::ZERO,
                        Vector3::ZERO,
                    ),
                )
            })
            .collect();
        self.last_gamepad_kind = kind;
        self.pads[index] = Some(PadState {
            kind,
            controls,
            held: Vec::new(),
            trigger_active: [false; 2],
            trigger_pressure: [0.0; 2],
            trigger_reported: [0.0; 2],
            stick_raw: [[0.0; 2]; 2],
            stick_reported: [[0.0; 2]; 2],
            stick_sampled: [false; 2],
        });
        self.events
            .push(InputEvent::GamepadConnected { gamepad: pad });
        Ok(())
    }

    fn disconnect_gamepad(&mut self, slot: u8) -> Result<(), InputError> {
        if !(1..=8).contains(&slot) {
            return Err(InputError::InvalidGamepadSlot(slot));
        }
        let index = usize::from(slot - 1);
        if self.pads[index].is_none() {
            return Err(InputError::GamepadSlotEmpty(slot));
        }
        let pad = UserInputType::from_gamepad_slot(slot).expect("slot is valid");
        self.cancel_active_where(|input| input.user_input_type() == pad);
        self.pads[index] = None;
        self.navigation_gamepads.retain(|entry| *entry != pad);
        self.events
            .push(InputEvent::GamepadDisconnected { gamepad: pad });
        if self.preferred_input == PreferredInput::Gamepad && !self.pads.iter().any(Option::is_some)
        {
            let fallback = if self.capabilities.touch_screen && !self.capabilities.keyboard_mouse {
                PreferredInput::Touch
            } else {
                PreferredInput::KeyboardAndMouse
            };
            self.set_preferred_input(fallback);
        }
        Ok(())
    }

    fn handle_gamepad_button(
        &mut self,
        slot: u8,
        button: HostGamepadButton,
        value: f32,
    ) -> Result<(), InputError> {
        if !(1..=8).contains(&slot) {
            return Err(InputError::InvalidGamepadSlot(slot));
        }
        if !self.gamepads_enabled || !self.window_focused {
            return Ok(());
        }
        let pad = UserInputType::from_gamepad_slot(slot).expect("slot is valid");
        if self.pad(pad).is_none() {
            return Err(InputError::GamepadSlotEmpty(slot));
        }
        let value = if value.is_finite() { value } else { 0.0 };
        if button.is_trigger() {
            let index = if button == HostGamepadButton::LeftTrigger {
                0
            } else {
                1
            };
            self.update_trigger(pad, index, value.clamp(0.0, 1.0));
        } else {
            self.update_digital_button(pad, button.key_code(), value >= 0.5);
        }
        Ok(())
    }

    fn handle_gamepad_axis(
        &mut self,
        slot: u8,
        axis: HostGamepadAxis,
        value: f32,
    ) -> Result<(), InputError> {
        if !(1..=8).contains(&slot) {
            return Err(InputError::InvalidGamepadSlot(slot));
        }
        if !self.gamepads_enabled || !self.window_focused {
            return Ok(());
        }
        let pad = UserInputType::from_gamepad_slot(slot).expect("slot is valid");
        if self.pad(pad).is_none() {
            return Err(InputError::GamepadSlotEmpty(slot));
        }
        let value = if value.is_finite() { value } else { 0.0 };
        match axis {
            HostGamepadAxis::LeftTrigger => {
                self.update_trigger(pad, 0, value.clamp(0.0, 1.0));
            }
            HostGamepadAxis::RightTrigger => {
                self.update_trigger(pad, 1, value.clamp(0.0, 1.0));
            }
            HostGamepadAxis::LeftX => self.update_stick(pad, 0, 0, value),
            HostGamepadAxis::LeftY => self.update_stick(pad, 0, 1, value),
            HostGamepadAxis::RightX => self.update_stick(pad, 1, 0, value),
            HostGamepadAxis::RightY => self.update_stick(pad, 1, 1, value),
        }
        Ok(())
    }

    fn update_digital_button(&mut self, pad: UserInputType, key_code: KeyCode, pressed: bool) {
        let Some(state) = self.pad_mut(pad) else {
            return;
        };
        let held = state.held.contains(&key_code);
        if pressed == held {
            return;
        }
        if pressed {
            let input = InputObject::fresh(
                pad,
                key_code,
                UserInputState::Begin,
                Vector3::ZERO,
                Vector3::ZERO,
            );
            state.held.push(key_code);
            replace_control(state, key_code, input.clone());
            self.push_active(ActiveKind::Gamepad(key_code), &input);
            let processed = self.dispatch_input(&input);
            self.mark_active_processed(&input, processed);
        } else {
            state.held.retain(|code| *code != key_code);
            let Some(input) = control_object(state, key_code).cloned() else {
                return;
            };
            let changed = input.update(None, None, Some(UserInputState::End));
            self.emit_changes(&input, changed);
            self.dispatch_input(&input);
            self.remove_active(&input);
        }
    }

    fn update_trigger(&mut self, pad: UserInputType, index: usize, pressure: f32) {
        let Some(state) = self.pad_mut(pad) else {
            return;
        };
        let key_code = if index == 0 {
            KeyCode::ButtonL2
        } else {
            KeyCode::ButtonR2
        };
        let active = state.trigger_active[index];
        if !active {
            if pressure < 0.5 {
                return;
            }
            let input = InputObject::fresh(
                pad,
                key_code,
                UserInputState::Begin,
                Vector3::new(0.0, 0.0, pressure),
                Vector3::new(0.0, 0.0, pressure),
            );
            state.trigger_active[index] = true;
            state.trigger_pressure[index] = pressure;
            state.trigger_reported[index] = pressure;
            replace_control(state, key_code, input.clone());
            self.push_active(ActiveKind::Gamepad(key_code), &input);
            let processed = self.dispatch_input(&input);
            self.mark_active_processed(&input, processed);
            return;
        }
        let previous = state.trigger_reported[index];
        if pressure < 0.5 {
            let Some(input) = control_object(state, key_code).cloned() else {
                return;
            };
            state.trigger_active[index] = false;
            state.trigger_pressure[index] = pressure;
            state.trigger_reported[index] = pressure;
            let changed = input.update(
                Some(Vector3::new(0.0, 0.0, pressure)),
                Some(Vector3::new(0.0, 0.0, pressure - previous)),
                Some(UserInputState::End),
            );
            self.emit_changes(&input, changed);
            self.dispatch_input(&input);
            self.remove_active(&input);
            return;
        }
        if (pressure - previous).abs() <= 0.01 {
            return;
        }
        let Some(input) = control_object(state, key_code).cloned() else {
            return;
        };
        state.trigger_pressure[index] = pressure;
        state.trigger_reported[index] = pressure;
        let changed = input.update(
            Some(Vector3::new(0.0, 0.0, pressure)),
            Some(Vector3::new(0.0, 0.0, pressure - previous)),
            Some(UserInputState::Change),
        );
        self.emit_changes(&input, changed);
        self.dispatch_input(&input);
    }

    fn update_stick(&mut self, pad: UserInputType, stick: usize, axis: usize, value: f32) {
        let Some(state) = self.pad_mut(pad) else {
            return;
        };
        state.stick_raw[stick][axis] = value.clamp(-1.0, 1.0);
        let raw_x = state.stick_raw[stick][0];
        let raw_y = state.stick_raw[stick][1];
        let mut reported = Vector2::new(raw_x, -raw_y);
        if reported.magnitude() < 0.15 {
            reported = Vector2::ZERO;
        }
        let previous = Vector2::new(
            state.stick_reported[stick][0],
            state.stick_reported[stick][1],
        );
        let delta = reported - previous;
        let position_changed =
            (reported.x - previous.x).abs() > 0.001 || (reported.y - previous.y).abs() > 0.001;
        if !position_changed && state.stick_sampled[stick] {
            return;
        }
        state.stick_reported[stick] = [reported.x, reported.y];
        let sampled = state.stick_sampled[stick];
        state.stick_sampled[stick] = true;
        let key_code = if stick == 0 {
            KeyCode::Thumbstick1
        } else {
            KeyCode::Thumbstick2
        };
        let position = Vector3::new(reported.x, reported.y, 0.0);
        let delta3 = Vector3::new(delta.x, delta.y, 0.0);
        let input = if sampled {
            let Some(input) = control_object(state, key_code).cloned() else {
                return;
            };
            let changed = input.update(Some(position), Some(delta3), None);
            self.emit_changes(&input, changed);
            input
        } else {
            let input = InputObject::fresh(pad, key_code, UserInputState::Change, position, delta3);
            replace_control(state, key_code, input.clone());
            input
        };
        self.dispatch_input(&input);
    }

    fn handle_window_focus(&mut self, focused: bool) {
        if focused {
            if !self.window_focused {
                self.window_focused = true;
                self.events.push(InputEvent::WindowFocused);
            }
            return;
        }
        if !self.window_focused {
            return;
        }
        self.window_focused = false;
        while let Some(active) = self.active.first().cloned() {
            if let ActiveKind::Key(code) = active.kind
                && !self.suppressed_keys.contains(&code)
            {
                self.suppressed_keys.push(code);
            }
            self.cancel_active_input(&active);
        }
        if self.touches.has_contacts() {
            self.touches
                .cancel_all(self.now, self.gui.as_mut(), &mut self.events, false);
            self.touches.clear();
        }
        self.held_keys.clear();
        self.held_mouse_buttons.clear();
        self.captures.clear();
        for pad in self.pads.iter_mut().flatten() {
            pad.held.clear();
            pad.trigger_active = [false; 2];
            pad.trigger_pressure = [0.0; 2];
            pad.trigger_reported = [0.0; 2];
            pad.stick_raw = [[0.0; 2]; 2];
            pad.stick_reported = [[0.0; 2]; 2];
            pad.stick_sampled = [false; 2];
        }
        self.mouse_delta_raw = Vector2::ZERO;
        self.wheel_accumulator = 0.0;
        self.events.push(InputEvent::WindowFocusReleased);
    }

    fn cancel_all_touches(&mut self, clear: bool) {
        while let Some(active) = self
            .active
            .iter()
            .find(|active| matches!(active.kind, ActiveKind::Touch(_)))
            .cloned()
        {
            self.cancel_active_input(&active);
        }
        if clear && self.touches.has_contacts() {
            self.touches
                .cancel_all(self.now, self.gui.as_mut(), &mut self.events, false);
            self.touches.clear();
        }
    }

    fn cancel_active_where(&mut self, predicate: impl Fn(&InputObject) -> bool) {
        let mut index = 0;
        while index < self.active.len() {
            if predicate(&self.active[index].input) {
                let active = self.active.remove(index);
                self.cancel_active_input(&active);
            } else {
                index += 1;
            }
        }
    }

    fn cancel_active_input(&mut self, active: &ActiveInput) {
        let input = active.input.clone();
        let changed = input.update(None, None, Some(UserInputState::Cancel));
        self.emit_changes(&input, changed);
        match active.kind {
            ActiveKind::Key(code) => {
                self.held_keys.retain(|held| held.code != code);
                if let Some(target) = self.focused_text_box.clone() {
                    self.deliver_gui(GuiDelivery::InputEnded {
                        target: &target,
                        input: &input,
                    });
                }
            }
            ActiveKind::MouseButton(button) => {
                self.held_mouse_buttons.retain(|held| held.button != button);
                if let Some(capture) = self.take_capture(CaptureKey::Mouse(button)) {
                    self.deliver_gui(GuiDelivery::InputEnded {
                        target: &capture.target,
                        input: &input,
                    });
                }
            }
            ActiveKind::Touch(id) => {
                if let Some(contact) = self.touches.get(id).cloned() {
                    if let Some(capture) = contact.capture.clone() {
                        self.deliver_gui(GuiDelivery::InputEnded {
                            target: &capture,
                            input: &input,
                        });
                    }
                    self.touches
                        .end_contact(id, true, active.last_processed, self.now);
                }
            }
            ActiveKind::Gamepad(_) => {
                if let Some(state) = self.pad_mut(input.user_input_type()) {
                    state.held.retain(|code| *code != input.key_code());
                    if input.key_code() == KeyCode::ButtonL2 {
                        state.trigger_active[0] = false;
                    }
                    if input.key_code() == KeyCode::ButtonR2 {
                        state.trigger_active[1] = false;
                    }
                }
            }
        }
        self.context_action.cancel_input(&input);
        self.events.push(InputEvent::InputEnded {
            input: input.clone(),
            game_processed_event: active.last_processed,
        });
        if input.user_input_type() == UserInputType::Touch {
            self.events.push(InputEvent::TouchEnded {
                touch: input.clone(),
                game_processed_event: active.last_processed,
            });
        }
        self.active.retain(|entry| !entry.input.ptr_eq(&input));
    }

    fn take_capture(&mut self, key: CaptureKey) -> Option<GuiCapture> {
        let index = self
            .captures
            .iter()
            .position(|capture| capture.key == key)?;
        Some(self.captures.remove(index))
    }

    fn dispatch_input(&mut self, input: &InputObject) -> bool {
        let input_type = input.user_input_type();
        self.observe_input_type(input_type);
        let state = input.user_input_state();
        let mut processed = self.gui_phase(input);
        if processed {
            self.context_action.abandon(input);
        } else {
            processed = self.context_action.dispatch(input);
        }
        if !processed && let Some(world) = self.world.as_mut() {
            processed = world.world_consumes(input);
        }
        match state {
            UserInputState::Begin => self.events.push(InputEvent::InputBegan {
                input: input.clone(),
                game_processed_event: processed,
            }),
            UserInputState::Change => self.events.push(InputEvent::InputChanged {
                input: input.clone(),
                game_processed_event: processed,
            }),
            UserInputState::End | UserInputState::Cancel => {
                self.events.push(InputEvent::InputEnded {
                    input: input.clone(),
                    game_processed_event: processed,
                });
            }
            UserInputState::None => {}
        }
        if input_type == UserInputType::Touch {
            let event = match state {
                UserInputState::Begin => Some(InputEvent::TouchStarted {
                    touch: input.clone(),
                    game_processed_event: processed,
                }),
                UserInputState::Change => Some(InputEvent::TouchMoved {
                    touch: input.clone(),
                    game_processed_event: processed,
                }),
                UserInputState::End | UserInputState::Cancel => Some(InputEvent::TouchEnded {
                    touch: input.clone(),
                    game_processed_event: processed,
                }),
                UserInputState::None => None,
            };
            if let Some(event) = event {
                self.events.push(event);
            }
        }
        processed
    }

    fn gui_phase(&mut self, input: &InputObject) -> bool {
        if self.gui.core_ui_consumes(input) {
            if input.user_input_type() == UserInputType::Touch {
                self.touch_core_consumed = true;
            }
            return true;
        }
        match input.user_input_type() {
            UserInputType::Keyboard => self.gui_keyboard(input),
            UserInputType::MouseMovement => self.gui_mouse_movement(input),
            UserInputType::MouseWheel => self.gui_wheel(input),
            UserInputType::MouseButton1
            | UserInputType::MouseButton2
            | UserInputType::MouseButton3 => self.gui_mouse_button(input),
            UserInputType::Touch => self.gui_touch(input),
            UserInputType::Gamepad1
            | UserInputType::Gamepad2
            | UserInputType::Gamepad3
            | UserInputType::Gamepad4
            | UserInputType::Gamepad5
            | UserInputType::Gamepad6
            | UserInputType::Gamepad7
            | UserInputType::Gamepad8 => self.gui_gamepad(input),
            _ => false,
        }
    }

    /// Handles gamepad GUI navigation.
    ///
    /// Navigation is active only while `GuiService.GuiNavigationEnabled` is
    /// true. With a selection, the D-pad and the left stick move it, `A`
    /// activates a selected button and `B` clears it. The Select button (and
    /// the Backslash key) starts a selection when
    /// `GuiService.AutoSelectGuiEnabled` is true.
    fn gui_gamepad(&mut self, input: &InputObject) -> bool {
        if !self.navigation_enabled {
            return false;
        }
        let state = input.user_input_state();
        let pressed = state == UserInputState::Begin;
        match input.key_code() {
            KeyCode::ButtonA => {
                if pressed
                    && let Some(target) = self.selected.clone()
                    && target.is_button
                    && target.interactable
                    && self.is_navigation_candidate(target.id)
                {
                    let click_count = self.click_count(target.id);
                    self.deliver_gui(GuiDelivery::ButtonActivated {
                        target: &target,
                        input,
                        click_count,
                    });
                    return true;
                }
                self.selected.is_some()
            }
            KeyCode::ButtonB => {
                if pressed && let Some(previous) = self.selected.take() {
                    self.deliver_gui(GuiDelivery::SelectionChanged {
                        previous: Some(&previous),
                        next: None,
                        direction: GuiNavigationDirection::None,
                    });
                    return true;
                }
                false
            }
            KeyCode::ButtonSelect => {
                if !self.auto_select_gui_enabled {
                    return false;
                }
                if pressed
                    && let Some(target) = self.first_selection_target()
                    && self.selected.as_ref().map(|selected| selected.id) != Some(target.id)
                {
                    let previous = self.selected.replace(target.clone());
                    self.deliver_gui(GuiDelivery::SelectionChanged {
                        previous: previous.as_ref(),
                        next: Some(&target),
                        direction: GuiNavigationDirection::None,
                    });
                }
                true
            }
            KeyCode::DPadUp | KeyCode::DPadDown | KeyCode::DPadLeft | KeyCode::DPadRight => {
                let direction = match input.key_code() {
                    KeyCode::DPadUp => GuiNavigationDirection::Up,
                    KeyCode::DPadDown => GuiNavigationDirection::Down,
                    KeyCode::DPadLeft => GuiNavigationDirection::Left,
                    _ => GuiNavigationDirection::Right,
                };
                if !pressed {
                    return self.selected.is_some();
                }
                let Some(current) = self.selected.clone() else {
                    return false;
                };
                if let Some(next) = self.navigation_next(&current, direction) {
                    self.selected = Some(next.clone());
                    self.deliver_gui(GuiDelivery::SelectionChanged {
                        previous: Some(&current),
                        next: Some(&next),
                        direction,
                    });
                }
                true
            }
            KeyCode::Thumbstick1 => {
                if state != UserInputState::Change {
                    return false;
                }
                let Some(current) = self.selected.clone() else {
                    self.stick_direction = None;
                    return false;
                };
                let position = input.position();
                let magnitude = (position.x * position.x + position.y * position.y).sqrt();
                if magnitude < 0.3 {
                    self.stick_direction = None;
                    return true;
                }
                if magnitude < 0.5 {
                    return true;
                }
                let direction = if position.x.abs() >= position.y.abs() {
                    if position.x > 0.0 {
                        GuiNavigationDirection::Right
                    } else {
                        GuiNavigationDirection::Left
                    }
                } else if position.y > 0.0 {
                    GuiNavigationDirection::Up
                } else {
                    GuiNavigationDirection::Down
                };
                if self.stick_direction == Some(direction) {
                    return true;
                }
                self.stick_direction = Some(direction);
                if let Some(next) = self.navigation_next(&current, direction) {
                    self.selected = Some(next.clone());
                    self.deliver_gui(GuiDelivery::SelectionChanged {
                        previous: Some(&current),
                        next: Some(&next),
                        direction,
                    });
                }
                true
            }
            _ => false,
        }
    }

    /// Whether an identity is still a visible navigation candidate.
    fn is_navigation_candidate(&mut self, id: GuiTargetId) -> bool {
        self.gui
            .navigation_targets()
            .iter()
            .any(|candidate| candidate.target.id == id)
    }

    /// The first selection target: lowest `SelectionOrder`, then tree order.
    fn first_selection_target(&mut self) -> Option<GuiTarget> {
        let targets = self.gui.navigation_targets();
        targets
            .iter()
            .enumerate()
            .min_by_key(|(index, target)| (target.target.selection_order, *index))
            .map(|(_, target)| target.target.clone())
    }

    /// The next selection from `current` in `direction`.
    fn navigation_next(
        &mut self,
        current: &GuiTarget,
        direction: GuiNavigationDirection,
    ) -> Option<GuiTarget> {
        let targets = self.gui.navigation_targets();
        let Some(current_target) = targets
            .iter()
            .find(|candidate| candidate.target.id == current.id)
            .cloned()
        else {
            // The selected object set `Selectable = false`, became invisible
            // or was destroyed. Restart from the first candidate.
            return targets
                .iter()
                .enumerate()
                .min_by_key(|(index, target)| (target.target.selection_order, *index))
                .map(|(_, target)| target.target.clone());
        };
        let group = current_target.target.selection_groups.first().copied();
        let behavior = match direction {
            GuiNavigationDirection::Up => current_target.target.selection_behavior_up,
            GuiNavigationDirection::Down => current_target.target.selection_behavior_down,
            GuiNavigationDirection::Left => current_target.target.selection_behavior_left,
            GuiNavigationDirection::Right => current_target.target.selection_behavior_right,
            GuiNavigationDirection::None => return None,
        };
        let inside = |candidate: &GuiNavigationTarget| {
            group.is_some_and(|group| candidate.target.selection_groups.contains(&group))
        };
        let override_id = match direction {
            GuiNavigationDirection::Up => current_target.target.next_selection_up,
            GuiNavigationDirection::Down => current_target.target.next_selection_down,
            GuiNavigationDirection::Left => current_target.target.next_selection_left,
            GuiNavigationDirection::Right => current_target.target.next_selection_right,
            GuiNavigationDirection::None => None,
        };
        if let Some(id) = override_id
            && let Some(candidate) = targets.iter().find(|candidate| candidate.target.id == id)
            && candidate.target.id != current_target.target.id
            && (group.is_none() || behavior == SelectionBehavior::Escape || inside(candidate))
        {
            return Some(candidate.target.clone());
        }
        let center = current_target.center();
        let current_id = current_target.target.id;
        if group.is_some() {
            let mut inner = targets
                .iter()
                .filter(|candidate| candidate.target.id != current_id && inside(candidate));
            if let Some(next) = nearest_in_direction(&mut inner, center, direction) {
                return Some(next);
            }
            if behavior == SelectionBehavior::Stop {
                return None;
            }
            let mut outer = targets
                .iter()
                .filter(|candidate| candidate.target.id != current_id && !inside(candidate));
            nearest_in_direction(&mut outer, center, direction)
        } else {
            let mut all = targets
                .iter()
                .filter(|candidate| candidate.target.id != current_id);
            nearest_in_direction(&mut all, center, direction)
        }
    }

    fn gui_keyboard(&mut self, input: &InputObject) -> bool {
        if self.gui.core_ui_has_keyboard_focus() {
            return true;
        }
        if input.key_code() == KeyCode::BackSlash
            && input.user_input_state() == UserInputState::Begin
            && self.navigation_enabled
            && self.auto_select_gui_enabled
            && self.focused_text_box.is_none()
        {
            if self.selected.is_none()
                && let Some(target) = self.first_selection_target()
            {
                self.selected = Some(target.clone());
                self.deliver_gui(GuiDelivery::SelectionChanged {
                    previous: None,
                    next: Some(&target),
                    direction: GuiNavigationDirection::None,
                });
            }
            return true;
        }
        let Some(target) = self.focused_text_box.clone() else {
            return false;
        };
        match input.user_input_state() {
            UserInputState::Begin => {
                self.deliver_gui(GuiDelivery::InputBegan {
                    target: &target,
                    input,
                });
                if input.key_code() == KeyCode::Escape {
                    self.release_focused_text_box(false, Some(input));
                } else if input.key_code() == KeyCode::Return && !target.multiline {
                    self.release_focused_text_box(true, Some(input));
                }
            }
            UserInputState::End => {
                self.deliver_gui(GuiDelivery::InputEnded {
                    target: &target,
                    input,
                });
            }
            _ => {}
        }
        true
    }

    fn gui_mouse_movement(&mut self, input: &InputObject) -> bool {
        let position = self.gui_pointer_position();
        let hits = self.query_gui_hits(GuiPointer {
            position,
            kind: GuiPointerKind::Mouse,
        });
        let mut consumed = false;
        for target in &hits {
            self.deliver_gui(GuiDelivery::InputChanged { target, input });
            if target.effective_sink() == crate::enums::InputSink::All {
                consumed = true;
            }
        }
        consumed
    }

    fn gui_wheel(&mut self, input: &InputObject) -> bool {
        let position = self.gui_pointer_position();
        let hits = self.query_gui_hits(GuiPointer {
            position,
            kind: GuiPointerKind::Mouse,
        });
        let mut consumed = false;
        for target in &hits {
            self.deliver_gui(GuiDelivery::InputChanged { target, input });
            if target.effective_sink() == crate::enums::InputSink::All || target.wheel_scrollable {
                consumed = true;
            }
        }
        consumed
    }

    fn gui_mouse_button(&mut self, input: &InputObject) -> bool {
        let button = input.user_input_type();
        let press = input.user_input_state() == UserInputState::Begin;
        let position = self.gui_pointer_position();
        let hits = self.query_gui_hits(GuiPointer {
            position,
            kind: GuiPointerKind::Mouse,
        });
        if press {
            if self.focused_text_box.is_some()
                && !self
                    .focused_text_box
                    .as_ref()
                    .is_some_and(|focused| hits.iter().any(|hit| hit.id == focused.id))
            {
                self.release_focused_text_box(false, Some(input));
                if let Some(text_box) = hits.iter().find(|target| target.is_text_box) {
                    for target in &hits {
                        self.deliver_gui(GuiDelivery::InputBegan { target, input });
                    }
                    self.focus_text_box_with_input(text_box.clone(), Some(input));
                }
                return true;
            }
            if let Some(button_target) = hits.iter().find(|target| target.is_button) {
                self.deliver_gui(GuiDelivery::ButtonDown {
                    target: button_target,
                    button,
                    position,
                });
            }
            for target in &hits {
                self.deliver_gui(GuiDelivery::InputBegan { target, input });
            }
            let primary = button == UserInputType::MouseButton1;
            if primary && let Some(text_box) = hits.iter().find(|target| target.is_text_box) {
                self.focus_text_box_with_input(text_box.clone(), Some(input));
            }
            let sink_target = hits
                .iter()
                .find(|target| {
                    pointer_press_consumes(target, button) || (primary && target.is_text_box)
                })
                .cloned();
            let activation_target = if matches!(
                button,
                UserInputType::MouseButton1 | UserInputType::MouseButton2
            ) {
                hits.iter()
                    .find(|target| {
                        target.is_button
                            && target.interactable
                            && target.effective_sink() != crate::enums::InputSink::None
                    })
                    .cloned()
            } else {
                None
            };
            let claimed = sink_target.is_some();
            if let Some(target) = sink_target.or(activation_target) {
                self.captures.push(GuiCapture {
                    key: CaptureKey::Mouse(button),
                    target,
                    claimed,
                });
                claimed
            } else {
                false
            }
        } else {
            let capture = self.take_capture(CaptureKey::Mouse(button));
            if let Some(capture) = capture {
                let inside = hits.iter().any(|hit| hit.id == capture.target.id);
                if capture.target.is_button {
                    self.deliver_gui(GuiDelivery::ButtonUp {
                        target: &capture.target,
                        button,
                        position,
                    });
                }
                self.deliver_gui(GuiDelivery::InputEnded {
                    target: &capture.target,
                    input,
                });
                if capture.target.is_button
                    && inside
                    && capture.target.interactable
                    && capture.target.effective_sink() != crate::enums::InputSink::None
                {
                    self.activate_button(&capture.target, input, button, true);
                }
                capture.claimed
            } else {
                let mut consumed = false;
                for target in &hits {
                    self.deliver_gui(GuiDelivery::InputEnded { target, input });
                    if pointer_press_consumes(target, button) {
                        consumed = true;
                    }
                }
                consumed
            }
        }
    }

    fn gui_touch(&mut self, input: &InputObject) -> bool {
        let Some(contact) = self
            .touches
            .contacts()
            .iter()
            .find(|contact| contact.input.ptr_eq(input))
            .cloned()
        else {
            return false;
        };
        let id = contact.id;
        let position = contact.position;
        let pointer = GuiPointer {
            position,
            kind: GuiPointerKind::Touch,
        };
        let hits = self.query_gui_hits(pointer);
        match input.user_input_state() {
            UserInputState::Begin => {
                if self.focused_text_box.is_some()
                    && !self
                        .focused_text_box
                        .as_ref()
                        .is_some_and(|focused| hits.iter().any(|hit| hit.id == focused.id))
                {
                    self.release_focused_text_box(false, Some(input));
                    if let Some(text_box) = hits.iter().find(|target| target.is_text_box) {
                        for target in &hits {
                            self.deliver_gui(GuiDelivery::InputBegan { target, input });
                        }
                        self.focus_text_box_with_input(text_box.clone(), Some(input));
                    }
                    return true;
                }
                for target in &hits {
                    self.deliver_gui(GuiDelivery::InputBegan { target, input });
                }
                if let Some(text_box) = hits.iter().find(|target| target.is_text_box) {
                    self.focus_text_box_with_input(text_box.clone(), Some(input));
                }
                let capture = hits
                    .iter()
                    .find(|target| {
                        pointer_press_consumes(target, UserInputType::MouseButton1)
                            || target.is_text_box
                    })
                    .cloned();
                if let Some(target) = capture {
                    if let Some(contact) = self.touches.get_mut(id) {
                        contact.capture = Some(target);
                    }
                    true
                } else {
                    false
                }
            }
            UserInputState::Change => {
                let mut consumed = false;
                for target in &hits {
                    self.deliver_gui(GuiDelivery::InputChanged { target, input });
                    if target.effective_sink() == crate::enums::InputSink::All {
                        consumed = true;
                    }
                }
                consumed
            }
            UserInputState::End | UserInputState::Cancel => {
                let capture = self.touches.get_mut(id).and_then(|c| c.capture.take());
                if let Some(target) = capture {
                    self.deliver_gui(GuiDelivery::InputEnded {
                        target: &target,
                        input,
                    });
                    let inside = hits.iter().any(|hit| hit.id == target.id);
                    if target.is_button
                        && inside
                        && input.user_input_state() == UserInputState::End
                        && target.interactable
                        && target.effective_sink() != crate::enums::InputSink::None
                    {
                        let duration = self.now - contact.start_time;
                        let moved = (contact.position - contact.start_position).magnitude();
                        if moved <= TOUCH_SLOP && duration <= TAP_MAX_DURATION {
                            self.activate_button(
                                &target,
                                input,
                                UserInputType::MouseButton1,
                                false,
                            );
                        } else if duration >= LONG_PRESS_DURATION && moved <= TOUCH_SLOP {
                            self.deliver_gui(GuiDelivery::SecondaryActivated {
                                target: &target,
                                input,
                            });
                        }
                    }
                    true
                } else {
                    let mut consumed = false;
                    for target in &hits {
                        self.deliver_gui(GuiDelivery::InputEnded { target, input });
                        if target.effective_sink() != crate::enums::InputSink::None {
                            consumed = true;
                        }
                    }
                    consumed
                }
            }
            UserInputState::None => false,
        }
    }

    fn activate_button(
        &mut self,
        target: &GuiTarget,
        input: &InputObject,
        button: UserInputType,
        clicked: bool,
    ) {
        if button == UserInputType::MouseButton1 {
            if clicked {
                self.deliver_gui(GuiDelivery::ButtonClicked { target, button });
            }
            let click_count = self.click_count(target.id);
            self.deliver_gui(GuiDelivery::ButtonActivated {
                target,
                input,
                click_count,
            });
        } else if button == UserInputType::MouseButton2 {
            if clicked {
                self.deliver_gui(GuiDelivery::ButtonClicked { target, button });
            }
            self.deliver_gui(GuiDelivery::SecondaryActivated { target, input });
        }
    }

    fn click_count(&mut self, id: GuiTargetId) -> u32 {
        let now = self.now;
        if let Some(entry) = self.last_click.iter_mut().find(|entry| entry.0 == id) {
            if now - entry.1 <= 300.0 {
                entry.2 += 1;
                entry.1 = now;
                return entry.2;
            }
            entry.1 = now;
            entry.2 = 0;
            return 0;
        }
        self.last_click.push((id, now, 0));
        0
    }

    fn focus_text_box(&mut self, target: GuiTarget) {
        self.focus_text_box_with_input(target, None);
    }

    fn focus_text_box_with_input(&mut self, target: GuiTarget, input: Option<&InputObject>) {
        if self
            .focused_text_box
            .as_ref()
            .is_some_and(|focused| focused.id == target.id)
        {
            return;
        }
        if self.focused_text_box.is_some() {
            self.release_focused_text_box(false, input);
        }
        self.focused_text_box = Some(target.clone());
        self.deliver_gui(GuiDelivery::TextBoxFocused { target: &target });
        self.events.push(InputEvent::TextBoxFocused {
            text_box: target.id,
        });
    }

    fn release_focused_text_box(&mut self, enter_pressed: bool, input: Option<&InputObject>) {
        let Some(target) = self.focused_text_box.take() else {
            return;
        };
        self.deliver_gui(GuiDelivery::TextBoxFocusReleased {
            text_box: target.id,
            enter_pressed,
            input,
        });
        self.events.push(InputEvent::TextBoxFocusReleased {
            text_box: target.id,
        });
    }

    fn handle_device_motion(&mut self, kind: crate::host::DeviceMotionKind, value: Vector3) {
        if !self.window_focused {
            return;
        }
        let input_type = match kind {
            crate::host::DeviceMotionKind::Accelerometer => UserInputType::Accelerometer,
            crate::host::DeviceMotionKind::Gyro => UserInputType::Gyro,
        };
        let existing = self
            .motion
            .iter()
            .find(|(entry_kind, _)| *entry_kind == kind)
            .map(|(_, input)| input.clone());
        let input = if let Some(input) = existing {
            let delta = value - input.position();
            let changed = input.update(Some(value), Some(delta), None);
            self.emit_changes(&input, changed);
            input
        } else {
            let input = InputObject::fresh(
                input_type,
                KeyCode::None,
                UserInputState::Change,
                value,
                Vector3::ZERO,
            );
            self.motion.push((kind, input.clone()));
            input
        };
        self.dispatch_input(&input);
    }

    fn cancel_touch_contact(&mut self, id: u64) {
        let Some(contact) = self.touches.get(id).cloned() else {
            return;
        };
        if contact.ended {
            return;
        }
        let input = contact.input.clone();
        let changed = input.update(None, None, Some(UserInputState::Cancel));
        self.emit_changes(&input, changed);
        let processed = self.dispatch_input(&input);
        self.touches.end_contact(id, true, processed, self.now);
        self.remove_active(&input);
    }
}

fn replace_control(state: &mut PadState, key_code: KeyCode, input: InputObject) {
    if let Some(entry) = state
        .controls
        .iter_mut()
        .find(|(code, _)| *code == key_code)
    {
        entry.1 = input;
    }
}

fn control_object(state: &PadState, key_code: KeyCode) -> Option<&InputObject> {
    state
        .controls
        .iter()
        .find(|(code, _)| *code == key_code)
        .map(|(_, input)| input)
}

/// Whether a pointer press or release over a target is claimed by its sink.
/// `Activate` claims only the primary button; `All` claims every button.
fn pointer_press_consumes(target: &GuiTarget, button: UserInputType) -> bool {
    match target.effective_sink() {
        crate::enums::InputSink::All => true,
        crate::enums::InputSink::Activate => button == UserInputType::MouseButton1,
        crate::enums::InputSink::None => false,
    }
}

fn initial_preferred_input(capabilities: DeviceCapabilities) -> PreferredInput {
    if capabilities.keyboard_mouse {
        PreferredInput::KeyboardAndMouse
    } else if capabilities.touch_screen {
        PreferredInput::Touch
    } else if capabilities.gamepads {
        PreferredInput::Gamepad
    } else {
        PreferredInput::KeyboardAndMouse
    }
}

fn gamepad_run_end(events: &[HostEvent], start: usize) -> usize {
    let mut end = start;
    while end < events.len()
        && matches!(
            events[end],
            HostEvent::GamepadButton { .. } | HostEvent::GamepadAxis { .. }
        )
    {
        end += 1;
    }
    end
}

fn gamepad_event_order(event: &HostEvent) -> (u8, u32) {
    let (slot, key) = match event {
        HostEvent::GamepadButton { slot, button, .. } => (*slot, button.key_code()),
        HostEvent::GamepadAxis { slot, axis, .. } => {
            let key = match axis {
                HostGamepadAxis::LeftX | HostGamepadAxis::LeftY => KeyCode::Thumbstick1,
                HostGamepadAxis::RightX | HostGamepadAxis::RightY => KeyCode::Thumbstick2,
                HostGamepadAxis::LeftTrigger => KeyCode::ButtonL2,
                HostGamepadAxis::RightTrigger => KeyCode::ButtonR2,
            };
            (*slot, key)
        }
        _ => (u8::MAX, KeyCode::None),
    };
    (slot, key as u32)
}

fn gamepad_label(key_code: KeyCode, kind: GamepadKind) -> &'static str {
    match kind {
        GamepadKind::PlayStation => match key_code {
            KeyCode::ButtonA => "Cross",
            KeyCode::ButtonB => "Circle",
            KeyCode::ButtonX => "Square",
            KeyCode::ButtonY => "Triangle",
            KeyCode::ButtonL1 => "L1",
            KeyCode::ButtonR1 => "R1",
            KeyCode::ButtonL2 => "L2",
            KeyCode::ButtonR2 => "R2",
            KeyCode::ButtonL3 => "L3",
            KeyCode::ButtonR3 => "R3",
            KeyCode::ButtonStart => "Options",
            KeyCode::ButtonSelect => "Share",
            _ => key_code.name(),
        },
        GamepadKind::Switch => match key_code {
            KeyCode::ButtonA => "B",
            KeyCode::ButtonB => "A",
            KeyCode::ButtonX => "Y",
            KeyCode::ButtonY => "X",
            KeyCode::ButtonL1 => "L",
            KeyCode::ButtonR1 => "R",
            KeyCode::ButtonL2 => "ZL",
            KeyCode::ButtonR2 => "ZR",
            KeyCode::ButtonL3 => "L3",
            KeyCode::ButtonR3 => "R3",
            KeyCode::ButtonStart => "Plus",
            KeyCode::ButtonSelect => "Minus",
            _ => key_code.name(),
        },
        GamepadKind::Xbox | GamepadKind::Generic => match key_code {
            KeyCode::ButtonA => "A",
            KeyCode::ButtonB => "B",
            KeyCode::ButtonX => "X",
            KeyCode::ButtonY => "Y",
            KeyCode::ButtonStart => "Start",
            KeyCode::ButtonSelect => "Select",
            _ => key_code.name(),
        },
    }
}

impl Default for UserInputService {
    fn default() -> Self {
        Self::new(DeviceCapabilities::default())
    }
}

/// The nearest candidate strictly beyond `center` in `direction`.
///
/// Distance is measured centre-to-centre: the component along the direction
/// plus twice the absolute perpendicular offset. Ties break by
/// `SelectionOrder` and then by the host's navigation order.
fn nearest_in_direction<'a>(
    candidates: impl Iterator<Item = &'a GuiNavigationTarget>,
    center: Vector2,
    direction: GuiNavigationDirection,
) -> Option<GuiTarget> {
    let mut best: Option<(&GuiNavigationTarget, f32, usize)> = None;
    for (index, candidate) in candidates.enumerate() {
        let candidate_center = candidate.center();
        let (primary, lateral) = match direction {
            GuiNavigationDirection::Left => {
                (center.x - candidate_center.x, candidate_center.y - center.y)
            }
            GuiNavigationDirection::Right => {
                (candidate_center.x - center.x, candidate_center.y - center.y)
            }
            GuiNavigationDirection::Up => {
                (center.y - candidate_center.y, candidate_center.x - center.x)
            }
            GuiNavigationDirection::Down => {
                (candidate_center.y - center.y, candidate_center.x - center.x)
            }
            GuiNavigationDirection::None => continue,
        };
        if primary <= 0.0 {
            continue;
        }
        let score = primary + 2.0 * lateral.abs();
        let replace = match best {
            None => true,
            Some((best_target, best_score, best_index)) => {
                if score < best_score - 1e-6 {
                    true
                } else if (score - best_score).abs() <= 1e-6 {
                    (candidate.target.selection_order, index)
                        < (best_target.target.selection_order, best_index)
                } else {
                    false
                }
            }
        };
        if replace {
            best = Some((candidate, score, index));
        }
    }
    best.map(|(candidate, _, _)| candidate.target.clone())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use rbx_math::Vector2;

    use super::{DeviceCapabilities, GuiDelivery, GuiHitTest, GuiPointer, GuiTarget, GuiTargetId};
    use crate::{HostButtonState, HostEvent, HostKey, KeyCode, UserInputService};

    /// Records the GUI deliveries the service produces.
    #[derive(Default)]
    struct DeliveryLog {
        repeats: Rc<RefCell<Vec<u32>>>,
    }

    impl GuiHitTest for DeliveryLog {
        fn hit_test(&mut self, _pointer: GuiPointer) -> Vec<GuiTarget> {
            Vec::new()
        }

        fn deliver(&mut self, delivery: GuiDelivery<'_>) {
            if let GuiDelivery::KeyRepeat { input, .. } = delivery {
                self.repeats.borrow_mut().push(input.key_code() as u32);
            }
        }

        fn core_ui_has_keyboard_focus(&mut self) -> bool {
            false
        }
    }

    fn focused_text_box(service: &mut UserInputService) -> Rc<RefCell<Vec<u32>>> {
        let repeats = Rc::new(RefCell::new(Vec::new()));
        service.set_gui(Box::new(DeliveryLog {
            repeats: Rc::clone(&repeats),
        }));
        service.capture_text_box_focus(GuiTarget {
            id: GuiTargetId::new(1),
            is_text_box: true,
            ..GuiTarget::default()
        });
        let _ = service.drain_events();
        repeats
    }

    #[test]
    fn a_key_repeat_edits_a_focused_text_box_without_a_second_input_event() {
        let mut service = UserInputService::new(DeviceCapabilities::default());
        service.set_client_size(Vector2::new(200.0, 100.0));
        let repeats = focused_text_box(&mut service);
        service
            .dispatch_batch(
                0.0,
                &[HostEvent::Key {
                    physical: HostKey::KeyA,
                    state: HostButtonState::Down,
                    repeat: true,
                }],
            )
            .expect("dispatch");
        assert_eq!(*repeats.borrow(), vec![KeyCode::A as u32]);
        assert!(
            service.drain_events().is_empty(),
            "an auto-repeat must not create a second UserInputService event"
        );
    }

    #[test]
    fn a_key_repeat_without_a_text_box_is_ignored() {
        let mut service = UserInputService::new(DeviceCapabilities::default());
        let repeats = Rc::new(RefCell::new(Vec::new()));
        service.set_gui(Box::new(DeliveryLog {
            repeats: Rc::clone(&repeats),
        }));
        service
            .dispatch_batch(
                0.0,
                &[HostEvent::Key {
                    physical: HostKey::KeyA,
                    state: HostButtonState::Down,
                    repeat: true,
                }],
            )
            .expect("dispatch");
        assert!(repeats.borrow().is_empty());
    }
}
