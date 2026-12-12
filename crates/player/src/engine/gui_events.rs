//! GUI-object signal delivery.
//!
//! `rbx_input` decides which `GuiObject`s receive a pointer or keyboard action
//! and hands each action to a [`GuiLayerObserver`] from inside the dispatch.
//! This module owns the player half of the contract: it mirrors the observable
//! DOM state a GUI action changes (`GuiState`, `AutoButtonColor`,
//! `TextBox.Text`/`HasFocus`, `ScrollingFrame.CanvasPosition`), turns hover,
//! wheel and activation deliveries into the class signals, and fires them
//! through a [`GuiSignalSink`](rbx_script::GuiSignalSink) while the input is
//! still in the GUI layer. That is what gives section 3.6.4 of
//! `docs/spec/input.md` its per-event order:
//! `GuiObject` handler, then `ContextActionService`, then
//! `UserInputService`. A host that dispatches input outside the script frame
//! leaves the recorded [`DeliveredGuiAction`] list for the fallback path,
//! which translates it after the batch instead.

use std::collections::HashMap;
use std::rc::Rc;

use rbx_gui::{GuiLayout, Insets, NodeId, Viewport};
use rbx_input::{
    GuiDelivery, GuiLayerObserver, GuiPointer, GuiPointerKind, GuiTarget, GuiTargetId, InputObject,
    KeyCode, UserInputType,
};
use rbx_math::{Color3, Vector2};
use rbx_script::{GuiInputEvent, GuiMouseEvent, GuiSignal, ScriptContextKind};
use rbx_variant::{EnumValue, Ref, Variant};

use super::Engine;
use super::gui::{
    DeliveredGuiAction, GuiActionKind, GuiScene, MonospaceFontMetrics, delivered_action,
};
use super::input::InputShared;
use super::scene::{bool_property, color3_property, enum_property, i32_property, string_property};

/// Pixels scrolled per wheel notch.
const WHEEL_STEP: f32 = 48.0;
/// Multiplier applied to a button's background while `AutoButtonColor` is on.
const PRESSED_COLOR_SCALE: f32 = 0.7;
/// `GuiState` enum values.
const GUI_STATE_IDLE: u32 = 0;
const GUI_STATE_HOVER: u32 = 1;
const GUI_STATE_PRESS: u32 = 2;
const GUI_STATE_NON_INTERACTABLE: u32 = 3;

/// State that survives one input batch.
#[derive(Debug, Default)]
pub(crate) struct GuiEventState {
    /// The front-most-first objects under the mouse.
    hovered: Vec<GuiTargetId>,
    /// Background colours captured before an `AutoButtonColor` press.
    base_colors: HashMap<GuiTargetId, Color3>,
    /// The scrolling frame currently dragged by a pointer.
    drag: Option<GuiTargetId>,
}

impl Engine {
    /// Translates and delivers the GUI actions of the last input batch when
    /// the synchronous sink is not installed.
    ///
    /// The client input frame installs a [`GuiSignalSink`](rbx_script::GuiSignalSink)
    /// on the input provider, so this path only runs for a host that dispatched
    /// input outside that frame.
    pub(crate) fn dispatch_gui_events(&mut self) {
        let Some(input) = self.input.clone() else {
            return;
        };
        if self.context.kind() != ScriptContextKind::Client {
            return;
        }
        let deliveries = input.take_gui_deliveries();
        if deliveries.is_empty() {
            return;
        }
        let state = std::mem::take(&mut self.gui_events);
        let mut translator = GuiTranslator::with_state(Rc::clone(input.shared()), state);
        translator.begin_batch();
        let mut signals = Vec::new();
        for action in &deliveries {
            signals.extend(translator.push(action));
        }
        self.gui_events = translator.into_state();
        let _ = self.context.dispatch_gui_signals(signals);
    }

    /// The referent of the gamepad-selected object, when one is selected.
    ///
    /// The client overlay uses it to append the selection outline to the GUI
    /// draw list.
    pub fn selected_gui_object(&self) -> Option<Ref> {
        self.input
            .as_ref()
            .and_then(|input| input.selected_object())
    }
}

/// The synchronous GUI observer installed on the input service.
///
/// It translates every GUI-layer action as the service produces it, so the
/// class signals run before the `ContextActionService` handler and the
/// `UserInputService` event of the same input (input.md section 3.6.4).
pub(crate) struct GuiDispatchObserver {
    shared: Rc<InputShared>,
    translator: GuiTranslator,
}

impl GuiDispatchObserver {
    /// Builds an observer over shared runtime state.
    pub(crate) fn new(shared: Rc<InputShared>) -> Self {
        Self {
            translator: GuiTranslator::new(Rc::clone(&shared)),
            shared,
        }
    }

    /// Resets the per-batch caches before a dispatch.
    pub(crate) fn begin_batch(&mut self) {
        self.translator.begin_batch();
    }
}

impl GuiLayerObserver for GuiDispatchObserver {
    fn observe_hit_test(&mut self, pointer: GuiPointer, hits: &[GuiTarget]) {
        let Some(sink) = self.shared.gui_sink() else {
            return;
        };
        let signals = self.translator.observe_hit_test(pointer, hits);
        deliver(&sink, signals);
    }

    fn observe_delivery(&mut self, delivery: &GuiDelivery<'_>) {
        let Some(sink) = self.shared.gui_sink() else {
            return;
        };
        let action = delivered_action(delivery);
        let signals = self.translator.push(&action);
        deliver(&sink, signals);
    }
}

/// Sends one signal chunk to the script sink.
///
/// A handler error is reported through the script error path; it does not
/// abort the input dispatch or change the sink decision.
fn deliver(sink: &Rc<dyn rbx_script::GuiSignalSink>, signals: Vec<GuiSignal>) {
    if signals.is_empty() {
        return;
    }
    let _ = sink.deliver(signals);
}

/// Translates GUI-layer actions into script signals.
///
/// One translator owns the hover, press-colour and drag state across batches.
/// The synchronous observer keeps one for the lifetime of the runtime; the
/// post-batch fallback moves [`Engine::gui_events`] in and out.
pub(crate) struct GuiTranslator {
    shared: Rc<InputShared>,
    state: GuiEventState,
    scene: Option<GuiScene>,
    layout: Option<GuiLayout>,
    /// The index of the current `InputChanged` action within its hit fan-out.
    changed_index: usize,
    /// The front-most-first identities of the most recent pointer hit test.
    last_hits: Vec<GuiTargetId>,
}

impl GuiTranslator {
    /// Builds a translator with fresh persistent state.
    pub(crate) fn new(shared: Rc<InputShared>) -> Self {
        Self::with_state(shared, GuiEventState::default())
    }

    /// Builds a translator over existing persistent state.
    pub(crate) fn with_state(shared: Rc<InputShared>, state: GuiEventState) -> Self {
        Self {
            shared,
            state,
            scene: None,
            layout: None,
            changed_index: 0,
            last_hits: Vec::new(),
        }
    }

    /// Returns the persistent hover/press/drag state.
    pub(crate) fn into_state(self) -> GuiEventState {
        self.state
    }

    /// Drops the per-batch layout caches.
    pub(crate) fn begin_batch(&mut self) {
        self.scene = None;
        self.layout = None;
        self.changed_index = 0;
        self.last_hits.clear();
    }

    /// Records one pointer hit test and returns its hover signals.
    pub(crate) fn observe_hit_test(
        &mut self,
        pointer: GuiPointer,
        hits: &[GuiTarget],
    ) -> Vec<GuiSignal> {
        let ids: Vec<GuiTargetId> = hits.iter().map(|hit| hit.id).collect();
        self.changed_index = 0;
        self.last_hits = ids.clone();
        let mut signals = Vec::new();
        if pointer.kind == GuiPointerKind::Mouse {
            update_hover(&mut signals, &mut self.state, &ids, pointer.position);
        }
        signals
    }

    /// Translates one recorded GUI-layer action.
    pub(crate) fn push(&mut self, action: &DeliveredGuiAction) -> Vec<GuiSignal> {
        let mut signals = Vec::new();
        match action.kind {
            GuiActionKind::HitTest => {
                self.changed_index = 0;
                self.last_hits = action.hits.clone();
                if action.pointer == Some(GuiPointerKind::Mouse) {
                    update_hover(
                        &mut signals,
                        &mut self.state,
                        &action.hits,
                        action.position.unwrap_or(Vector2::ZERO),
                    );
                }
            }
            GuiActionKind::InputChanged => {
                let index = self.changed_index;
                self.changed_index += 1;
                let Some(object) = action.input.as_ref() else {
                    return signals;
                };
                let kind = object.user_input_type();
                if kind == UserInputType::MouseMovement {
                    push_input_signal(&mut signals, &self.shared, action, GuiInputEvent::Changed);
                    let position = object_position(object);
                    push_mouse(&mut signals, action.target, GuiMouseEvent::Moved, position);
                    if index == 0
                        && let Some(target) = self.state.drag
                    {
                        let delta = object.delta();
                        self.scroll_frame(target, Vector2::new(-delta.x, -delta.y));
                    }
                } else if kind == UserInputType::MouseWheel {
                    push_input_signal(&mut signals, &self.shared, action, GuiInputEvent::Changed);
                    let position = object_position(object);
                    let forward = object.position().z >= 0.0;
                    let event = if forward {
                        GuiMouseEvent::WheelForward
                    } else {
                        GuiMouseEvent::WheelBackward
                    };
                    push_mouse(&mut signals, action.target, event, position);
                    if index == 0
                        && let Some(target) = self.scroll_target()
                    {
                        let step = if forward { -WHEEL_STEP } else { WHEEL_STEP };
                        self.scroll_frame(target, Vector2::new(0.0, step));
                    }
                } else {
                    push_input_signal(&mut signals, &self.shared, action, GuiInputEvent::Changed);
                }
            }
            GuiActionKind::KeyRepeat => {
                if let Some(object) = action.input.as_ref() {
                    self.edit_text_box(action, object);
                }
            }
            GuiActionKind::InputBegan => {
                if let Some(object) = action.input.as_ref()
                    && object.user_input_type() == UserInputType::Keyboard
                {
                    self.edit_text_box(action, object);
                }
                push_input_signal(&mut signals, &self.shared, action, GuiInputEvent::Began);
                if self.state.drag.is_none()
                    && let Some(object) = action.input.as_ref()
                    && matches!(
                        object.user_input_type(),
                        UserInputType::MouseButton1 | UserInputType::Touch
                    )
                    && let Some(instance) = self.instance(action.target)
                    && is_scrolling_frame(instance)
                    && scrolling_enabled(instance)
                {
                    self.state.drag = Some(action.target);
                }
            }
            GuiActionKind::InputEnded => {
                push_input_signal(&mut signals, &self.shared, action, GuiInputEvent::Ended);
                if let Some(object) = action.input.as_ref()
                    && matches!(
                        object.user_input_type(),
                        UserInputType::MouseButton1 | UserInputType::Touch
                    )
                {
                    self.state.drag = None;
                }
            }
            GuiActionKind::ButtonDown => {
                let secondary = action.button == Some(UserInputType::MouseButton2);
                let position = action.position.unwrap_or(Vector2::ZERO);
                if let Some(instance) = self.instance(action.target).cloned() {
                    press_button(
                        &instance,
                        &self.shared,
                        &mut self.state,
                        action.target,
                        secondary,
                    );
                }
                signals.push(GuiSignal::MouseButtonPosition {
                    object: referent(action.target),
                    secondary,
                    down: true,
                    x: position.x as i32,
                    y: position.y as i32,
                });
            }
            GuiActionKind::ButtonUp => {
                let secondary = action.button == Some(UserInputType::MouseButton2);
                let position = action.position.unwrap_or(Vector2::ZERO);
                if let Some(instance) = self.instance(action.target).cloned() {
                    release_button(
                        &instance,
                        &self.shared,
                        &mut self.state,
                        action.target,
                        secondary,
                    );
                }
                signals.push(GuiSignal::MouseButtonPosition {
                    object: referent(action.target),
                    secondary,
                    down: false,
                    x: position.x as i32,
                    y: position.y as i32,
                });
            }
            GuiActionKind::ButtonClicked => {
                signals.push(GuiSignal::MouseButtonClick {
                    object: referent(action.target),
                    secondary: action.button == Some(UserInputType::MouseButton2),
                });
            }
            GuiActionKind::ButtonActivated => {
                let Some(object) = action.input.as_ref() else {
                    return signals;
                };
                signals.push(GuiSignal::Activated {
                    object: referent(action.target),
                    input: self.shared.input_view(object),
                    click_count: action.click_count.unwrap_or(0) as i32,
                });
            }
            GuiActionKind::SecondaryActivated => {
                let Some(object) = action.input.as_ref() else {
                    return signals;
                };
                signals.push(GuiSignal::SecondaryActivated {
                    object: referent(action.target),
                    input: self.shared.input_view(object),
                });
            }
            GuiActionKind::TextInput => {
                let Some(text) = action.text.as_deref() else {
                    return signals;
                };
                if let Some(instance) = self.instance(action.target).cloned() {
                    insert_text(&self.shared, &instance, text);
                }
            }
            GuiActionKind::TextBoxFocused => {
                if let Some(instance) = self.instance(action.target).cloned() {
                    let already_focused =
                        matches!(instance.get_property("HasFocus"), Some(Variant::Bool(true)));
                    focus_text_box(&instance, &self.shared);
                    if !already_focused && !self.shared.consume_focus_suppression(action.target) {
                        signals.push(GuiSignal::TextBoxFocused {
                            object: referent(action.target),
                        });
                    }
                }
            }
            GuiActionKind::TextBoxFocusReleased => {
                if let Some(instance) = self.instance(action.target).cloned() {
                    let already_blurred = matches!(
                        instance.get_property("HasFocus"),
                        Some(Variant::Bool(false))
                    );
                    blur_text_box(&instance);
                    if !already_blurred && !self.shared.consume_release_suppression(action.target) {
                        signals.push(GuiSignal::TextBoxFocusLost {
                            object: referent(action.target),
                            enter_pressed: action.enter_pressed.unwrap_or(false),
                            input: action
                                .input
                                .as_ref()
                                .map(|object| self.shared.input_view(object)),
                        });
                    }
                }
            }
            GuiActionKind::SelectionChanged => {
                self.shared.set_selected(action.next_target.clone());
                signals.push(GuiSignal::SelectionChanged {
                    previous: action
                        .previous_target
                        .as_ref()
                        .map(|target| referent(target.id)),
                    next: action
                        .next_target
                        .as_ref()
                        .map(|target| referent(target.id)),
                    direction: action.direction.unwrap_or(0),
                });
            }
        }
        signals
    }

    /// The scene mapped from the current tree, built once per batch.
    fn scene(&mut self) -> Option<&GuiScene> {
        if self.scene.is_none() {
            self.scene = Some(GuiScene::from_dom(self.shared.dom()));
        }
        self.scene.as_ref()
    }

    /// The instance behind one target identity.
    fn instance(&mut self, id: GuiTargetId) -> Option<&rbx_dom::Instance> {
        self.scene()?.instance(NodeId(id.get()))
    }

    /// The front-most wheel-scrollable target of the last hit test.
    fn scroll_target(&mut self) -> Option<GuiTargetId> {
        let ids = self.last_hits.clone();
        let scene = self.scene()?;
        ids.into_iter().find(|id| {
            scene
                .instance(NodeId(id.get()))
                .is_some_and(is_wheel_scrollable)
        })
    }

    /// Edits a text box for one keyboard press.
    fn edit_text_box(&mut self, action: &DeliveredGuiAction, object: &InputObject) {
        let Some(instance) = self.instance(action.target).cloned() else {
            return;
        };
        if !is_text_box(&instance) || !text_editable(&instance, &self.shared) {
            return;
        }
        edit_text_box(&instance, &self.shared, object);
    }

    /// Scrolls one frame by `delta`, clamped to its resolved canvas.
    fn scroll_frame(&mut self, target: GuiTargetId, delta: Vector2) {
        let Some(instance) = self.instance(target).cloned() else {
            return;
        };
        if !is_scrolling_frame(&instance) || !scrolling_enabled(&instance) {
            return;
        }
        let axes = scrolling_direction(&instance);
        let delta = Vector2::new(
            if axes.0 { delta.x } else { 0.0 },
            if axes.1 { delta.y } else { 0.0 },
        );
        if delta == Vector2::ZERO {
            return;
        }
        let shared = Rc::clone(&self.shared);
        let scene = self.scene.as_ref().expect("the scene was built above");
        let layout = self.layout.get_or_insert_with(|| {
            let viewport = Viewport::new(shared.client_size(), Insets::default());
            scene.layout(&viewport, &MonospaceFontMetrics::default())
        });
        let Some(node) = layout
            .nodes
            .iter()
            .find(|node| node.id == NodeId(target.get()))
        else {
            return;
        };
        let (Some(canvas), Some(window)) = (node.canvas_size, node.window_size) else {
            return;
        };
        let maximum = Vector2::new(
            (canvas.x - window.x).max(0.0),
            (canvas.y - window.y).max(0.0),
        );
        let current = super::scene::vector2_property(&instance, "CanvasPosition")
            .or(node.canvas_position)
            .unwrap_or(Vector2::ZERO);
        let next = Vector2::new(
            (current.x + delta.x).clamp(0.0, maximum.x),
            (current.y + delta.y).clamp(0.0, maximum.y),
        );
        if next == current {
            return;
        }
        let _ = instance.set_property("CanvasPosition", Variant::Vector2(next));
        let _ = instance.load_property("AbsoluteCanvasSize", Variant::Vector2(canvas));
        let _ = instance.load_property("AbsoluteWindowSize", Variant::Vector2(window));
    }
}

/// The instance referent of a target identity.
fn referent(id: GuiTargetId) -> Ref {
    Ref::new(id.get()).unwrap_or_else(|| Ref::new(1).expect("one is non-zero"))
}

/// The GUI-space position of one input object.
fn object_position(input: &InputObject) -> Vector2 {
    let position = input.position();
    Vector2::new(position.x, position.y)
}

/// Pushes one `InputBegan`/`InputChanged`/`InputEnded` signal.
fn push_input_signal(
    signals: &mut Vec<GuiSignal>,
    shared: &InputShared,
    action: &DeliveredGuiAction,
    event: GuiInputEvent,
) {
    if let Some(object) = action.input.as_ref() {
        signals.push(GuiSignal::Input {
            object: referent(action.target),
            event,
            input: shared.input_view(object),
        });
    }
}

/// Pushes one fixed-position mouse signal.
fn push_mouse(
    signals: &mut Vec<GuiSignal>,
    target: GuiTargetId,
    event: GuiMouseEvent,
    position: Vector2,
) {
    signals.push(GuiSignal::Mouse {
        object: referent(target),
        event,
        x: position.x as i32,
        y: position.y as i32,
    });
}

/// Updates the hover set and emits the enter/leave pair.
fn update_hover(
    signals: &mut Vec<GuiSignal>,
    state: &mut GuiEventState,
    hits: &[GuiTargetId],
    position: Vector2,
) {
    for old in &state.hovered {
        if !hits.contains(old) {
            push_mouse(signals, *old, GuiMouseEvent::Leave, position);
        }
    }
    for new in hits {
        if !state.hovered.contains(new) {
            push_mouse(signals, *new, GuiMouseEvent::Enter, position);
        }
    }
    state.hovered = hits.to_vec();
}

/// The stored `GuiState` value.
fn gui_state(instance: &rbx_dom::Instance, value: u32) {
    let _ = instance.load_property("GuiState", Variant::Enum(EnumValue(value)));
}

/// Whether the object is a `GuiButton`.
fn is_button(instance: &rbx_dom::Instance) -> bool {
    matches!(
        instance.class_name(),
        "TextButton" | "ImageButton" | "GuiButton"
    )
}

/// Whether the object is a `TextBox`.
fn is_text_box(instance: &rbx_dom::Instance) -> bool {
    instance.class_name() == "TextBox"
}

/// Whether the object is a `ScrollingFrame`.
fn is_scrolling_frame(instance: &rbx_dom::Instance) -> bool {
    instance.class_name() == "ScrollingFrame"
}

/// Whether a text box clears its text on focus.
fn clear_text_on_focus(instance: &rbx_dom::Instance, input: &InputShared) -> bool {
    bool_property(instance, "ClearTextOnFocus")
        .or_else(|| {
            input
                .default_property("TextBox", "ClearTextOnFocus")
                .and_then(|value| match value {
                    Variant::Bool(value) => Some(value),
                    _ => None,
                })
        })
        .unwrap_or(true)
}

/// Whether a text box accepts multiple lines.
fn multiline(instance: &rbx_dom::Instance, input: &InputShared) -> bool {
    bool_property(instance, "MultiLine")
        .or_else(|| {
            input
                .default_property("TextBox", "MultiLine")
                .and_then(|value| match value {
                    Variant::Bool(value) => Some(value),
                    _ => None,
                })
        })
        .unwrap_or(false)
}

/// Whether a text box accepts edits.
fn text_editable(instance: &rbx_dom::Instance, input: &InputShared) -> bool {
    bool_property(instance, "TextEditable")
        .or_else(|| {
            input
                .default_property("TextBox", "TextEditable")
                .and_then(|value| match value {
                    Variant::Bool(value) => Some(value),
                    _ => None,
                })
        })
        .unwrap_or(true)
}

/// Whether a button draws the automatic pressed colour.
fn auto_button_color(instance: &rbx_dom::Instance, input: &InputShared) -> bool {
    bool_property(instance, "AutoButtonColor")
        .or_else(|| {
            input
                .default_property("GuiButton", "AutoButtonColor")
                .and_then(|value| match value {
                    Variant::Bool(value) => Some(value),
                    _ => None,
                })
        })
        .unwrap_or(true)
}

/// Whether a button accepts activation.
fn interactable(instance: &rbx_dom::Instance) -> bool {
    bool_property(instance, "Interactable").unwrap_or(true)
}

/// The current background colour of a button.
fn background_color(instance: &rbx_dom::Instance) -> Color3 {
    color3_property(instance, "BackgroundColor3").unwrap_or(Color3::new(1.0, 1.0, 1.0))
}

/// Sets the background colour of a button.
fn set_background_color(instance: &rbx_dom::Instance, color: Color3) {
    let _ = instance.load_property("BackgroundColor3", Variant::Color3(color));
}

/// Applies the press visual state of one button.
fn press_button(
    instance: &rbx_dom::Instance,
    shared: &InputShared,
    state: &mut GuiEventState,
    target: GuiTargetId,
    _secondary: bool,
) {
    if !is_button(instance) {
        return;
    }
    if !interactable(instance) {
        gui_state(instance, GUI_STATE_NON_INTERACTABLE);
        return;
    }
    gui_state(instance, GUI_STATE_PRESS);
    if auto_button_color(instance, shared) && !state.base_colors.contains_key(&target) {
        let base = background_color(instance);
        state.base_colors.insert(target, base);
        set_background_color(
            instance,
            Color3::new(
                base.r * PRESSED_COLOR_SCALE,
                base.g * PRESSED_COLOR_SCALE,
                base.b * PRESSED_COLOR_SCALE,
            ),
        );
    }
}

/// Applies the release visual state of one button.
fn release_button(
    instance: &rbx_dom::Instance,
    shared: &InputShared,
    state: &mut GuiEventState,
    target: GuiTargetId,
    _secondary: bool,
) {
    if !is_button(instance) {
        return;
    }
    if let Some(base) = state.base_colors.remove(&target)
        && auto_button_color(instance, shared)
    {
        set_background_color(instance, base);
    }
    if !interactable(instance) {
        gui_state(instance, GUI_STATE_NON_INTERACTABLE);
    } else if state.hovered.contains(&target) {
        gui_state(instance, GUI_STATE_HOVER);
    } else {
        gui_state(instance, GUI_STATE_IDLE);
    }
}

/// Applies focus state to a text box delivery.
fn focus_text_box(instance: &rbx_dom::Instance, shared: &InputShared) {
    if !is_text_box(instance) {
        return;
    }
    let cleared = clear_text_on_focus(instance, shared);
    if cleared {
        let _ = instance.load_property("Text", Variant::String(String::new()));
    }
    let cursor = if cleared {
        1
    } else {
        text_of(instance).len() as i32 + 1
    };
    let _ = instance.load_property("HasFocus", Variant::Bool(true));
    let _ = instance.load_property("CursorPosition", Variant::Int32(cursor));
    let _ = instance.load_property("SelectionStart", Variant::Int32(-1));
}

/// Clears focus state on a text box delivery.
fn blur_text_box(instance: &rbx_dom::Instance) {
    if !is_text_box(instance) {
        return;
    }
    let _ = instance.load_property("HasFocus", Variant::Bool(false));
    let _ = instance.load_property("CursorPosition", Variant::Int32(-1));
    let _ = instance.load_property("SelectionStart", Variant::Int32(-1));
}

/// Edits a text box for one keyboard press.
fn edit_text_box(instance: &rbx_dom::Instance, shared: &InputShared, object: &InputObject) {
    if !is_text_box(instance) || !text_editable(instance, shared) {
        return;
    }
    let shift = shared.is_key_down(KeyCode::LeftShift as u32)
        || shared.is_key_down(KeyCode::RightShift as u32);
    let control = shared.is_key_down(KeyCode::LeftControl as u32)
        || shared.is_key_down(KeyCode::RightControl as u32);
    let key = object.key_code();
    match key {
        KeyCode::Backspace => delete_before(instance),
        KeyCode::Delete => delete_after(instance),
        KeyCode::Left => move_cursor(instance, CursorMove::Left),
        KeyCode::Right => move_cursor(instance, CursorMove::Right),
        KeyCode::Home => move_cursor(instance, CursorMove::LineStart),
        KeyCode::End => move_cursor(instance, CursorMove::LineEnd),
        KeyCode::Return | KeyCode::KeypadEnter => {
            if multiline(instance, shared) {
                insert_text(shared, instance, "\n");
            }
        }
        KeyCode::Tab | KeyCode::Escape => {}
        _ => {
            if !control && let Some(character) = key_character(key, shift) {
                let mut buffer = [0u8; 4];
                let text = character.encode_utf8(&mut buffer).to_owned();
                insert_text(shared, instance, &text);
            }
        }
    }
}

/// The printable character a key produces on a US layout.
fn key_character(key: KeyCode, shift: bool) -> Option<char> {
    let value = key as u32;
    if (KeyCode::A as u32..=KeyCode::Z as u32).contains(&value) {
        let lower = char::from_u32(value)?;
        return Some(if shift {
            lower.to_ascii_uppercase()
        } else {
            lower
        });
    }
    if (KeyCode::Zero as u32..=KeyCode::Nine as u32).contains(&value) {
        if !shift {
            return char::from_u32(value);
        }
        return Some(match value - KeyCode::Zero as u32 {
            0 => ')',
            1 => '!',
            2 => '@',
            3 => '#',
            4 => '$',
            5 => '%',
            6 => '^',
            7 => '&',
            8 => '*',
            _ => '(',
        });
    }
    if (KeyCode::KeypadZero as u32..=KeyCode::KeypadNine as u32).contains(&value) {
        return char::from_u32('0' as u32 + (value - KeyCode::KeypadZero as u32));
    }
    Some(match key {
        KeyCode::Space => ' ',
        KeyCode::Comma => {
            if shift {
                '<'
            } else {
                ','
            }
        }
        KeyCode::Period => {
            if shift {
                '>'
            } else {
                '.'
            }
        }
        KeyCode::Slash => {
            if shift {
                '?'
            } else {
                '/'
            }
        }
        KeyCode::Semicolon => {
            if shift {
                ':'
            } else {
                ';'
            }
        }
        KeyCode::Quote => {
            if shift {
                '"'
            } else {
                '\''
            }
        }
        KeyCode::LeftBracket => {
            if shift {
                '{'
            } else {
                '['
            }
        }
        KeyCode::RightBracket => {
            if shift {
                '}'
            } else {
                ']'
            }
        }
        KeyCode::BackSlash => {
            if shift {
                '|'
            } else {
                '\\'
            }
        }
        KeyCode::Backquote => {
            if shift {
                '~'
            } else {
                '`'
            }
        }
        KeyCode::Minus => {
            if shift {
                '_'
            } else {
                '-'
            }
        }
        KeyCode::Equals => {
            if shift {
                '+'
            } else {
                '='
            }
        }
        KeyCode::KeypadPeriod => '.',
        KeyCode::KeypadDivide => '/',
        KeyCode::KeypadMultiply => '*',
        KeyCode::KeypadMinus => '-',
        KeyCode::KeypadPlus => '+',
        _ => return None,
    })
}

/// Where one caret movement goes.
#[derive(Clone, Copy)]
enum CursorMove {
    Left,
    Right,
    LineStart,
    LineEnd,
}

/// The stored text of a box.
fn text_of(instance: &rbx_dom::Instance) -> String {
    string_property(instance, "Text").unwrap_or_default()
}

/// The byte offset of the caret, clamped to the text.
fn cursor_offset(instance: &rbx_dom::Instance, text: &str) -> usize {
    let len = text.len();
    let raw = i32_property(instance, "CursorPosition").unwrap_or(-1);
    if raw <= 0 {
        len
    } else {
        ((raw - 1) as usize).min(len)
    }
}

/// A selection's byte range, when one is active.
fn selection_range(
    instance: &rbx_dom::Instance,
    cursor: usize,
    len: usize,
) -> Option<(usize, usize)> {
    let raw = i32_property(instance, "SelectionStart").unwrap_or(-1);
    if raw <= 0 {
        return None;
    }
    let start = ((raw - 1) as usize).min(len);
    if start == cursor {
        return None;
    }
    Some((start.min(cursor), start.max(cursor)))
}

/// Writes the text, caret and selection of a box.
fn set_text(instance: &rbx_dom::Instance, text: String, cursor: usize) {
    let _ = instance.load_property("Text", Variant::String(text));
    let _ = instance.load_property("CursorPosition", Variant::Int32(cursor as i32 + 1));
    let _ = instance.load_property("SelectionStart", Variant::Int32(-1));
}

/// Deletes the selection or the cluster before the caret.
fn delete_before(instance: &rbx_dom::Instance) {
    let text = text_of(instance);
    let cursor = cursor_offset(instance, &text);
    if let Some((start, end)) = selection_range(instance, cursor, text.len()) {
        let mut next = text;
        next.replace_range(start..end, "");
        set_text(instance, next, start);
        return;
    }
    if cursor == 0 {
        return;
    }
    let start = previous_boundary(&text, cursor);
    let mut next = text;
    next.replace_range(start..cursor, "");
    set_text(instance, next, start);
}

/// Deletes the selection or the cluster after the caret.
fn delete_after(instance: &rbx_dom::Instance) {
    let text = text_of(instance);
    let cursor = cursor_offset(instance, &text);
    if let Some((start, end)) = selection_range(instance, cursor, text.len()) {
        let mut next = text;
        next.replace_range(start..end, "");
        set_text(instance, next, start);
        return;
    }
    if cursor >= text.len() {
        return;
    }
    let end = next_boundary(&text, cursor);
    let mut next = text;
    next.replace_range(cursor..end, "");
    set_text(instance, next, cursor);
}

/// Moves the caret.
fn move_cursor(instance: &rbx_dom::Instance, movement: CursorMove) {
    let text = text_of(instance);
    let cursor = cursor_offset(instance, &text);
    let next = if let Some((start, end)) = selection_range(instance, cursor, text.len()) {
        match movement {
            CursorMove::Left => start,
            _ => end,
        }
    } else {
        match movement {
            CursorMove::Left => previous_boundary(&text, cursor),
            CursorMove::Right => next_boundary(&text, cursor),
            CursorMove::LineStart => text[..cursor].rfind('\n').map_or(0, |index| index + 1),
            CursorMove::LineEnd => text[cursor..]
                .find('\n')
                .map_or(text.len(), |index| cursor + index),
        }
    };
    let _ = instance.load_property("CursorPosition", Variant::Int32(next as i32 + 1));
    let _ = instance.load_property("SelectionStart", Variant::Int32(-1));
}

/// Inserts text at the caret, replacing an active selection.
fn insert_text(input: &InputShared, instance: &rbx_dom::Instance, insert: &str) {
    if !text_editable(instance, input) {
        return;
    }
    let text = text_of(instance);
    let cursor = cursor_offset(instance, &text);
    let (start, end) = selection_range(instance, cursor, text.len()).unwrap_or((cursor, cursor));
    let mut next = text;
    next.replace_range(start..end, insert);
    set_text(instance, next, start + insert.len());
}

/// The previous UTF-8 boundary before `position`.
fn previous_boundary(text: &str, position: usize) -> usize {
    text[..position]
        .char_indices()
        .last()
        .map_or(0, |(index, _)| index)
}

/// The next UTF-8 boundary after `position`.
fn next_boundary(text: &str, position: usize) -> usize {
    text[position..]
        .chars()
        .next()
        .map_or(text.len(), |character| position + character.len_utf8())
}

/// Whether the scrolling frame consumes wheel notches on the Y axis.
fn is_wheel_scrollable(instance: &rbx_dom::Instance) -> bool {
    is_scrolling_frame(instance) && scrolling_enabled(instance) && scrolling_direction(instance).1
}

/// Whether user scrolling is enabled.
fn scrolling_enabled(instance: &rbx_dom::Instance) -> bool {
    bool_property(instance, "ScrollingEnabled").unwrap_or(true)
}

/// The X/Y scroll axes of a frame.
fn scrolling_direction(instance: &rbx_dom::Instance) -> (bool, bool) {
    match enum_property(instance, "ScrollingDirection").unwrap_or(4) {
        1 => (true, false),
        2 => (false, true),
        4 => (true, true),
        _ => (false, false),
    }
}
