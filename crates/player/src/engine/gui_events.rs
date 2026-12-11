//! GUI-object signal delivery.
//!
//! `rbx_input` decides which `GuiObject`s receive a pointer or keyboard action
//! and records the ordered [`DeliveredGuiAction`] list in
//! [`PlayerGuiHitTest`](super::gui::PlayerGuiHitTest). This module owns the
//! player half of the contract: it mirrors the observable DOM state a GUI
//! action changes (`GuiState`, `AutoButtonColor`, `TextBox.Text`/`HasFocus`,
//! `ScrollingFrame.CanvasPosition`), turns hover, wheel and activation
//! deliveries into the class signals, and hands them to the script host.

use std::collections::HashMap;

use rbx_dom::Dom;
use rbx_gui::{GuiLayout, Insets, NodeId, Viewport};
use rbx_input::{GuiPointerKind, GuiTargetId, InputObject, KeyCode, UserInputType};
use rbx_math::{Color3, Vector2};
use rbx_script::{GuiInputEvent, GuiMouseEvent, GuiSignal, InputProvider, ScriptContextKind};
use rbx_variant::{EnumValue, Ref, Variant};

use super::Engine;
use super::gui::{DeliveredGuiAction, GuiActionKind, GuiScene, MonospaceFontMetrics};
use super::input::InputRuntime;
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
    /// Translates and delivers the GUI actions of the last input batch.
    pub(crate) fn dispatch_gui_events(&mut self) {
        let Some(input) = self.input.clone() else {
            return;
        };
        let deliveries = input.take_gui_deliveries();
        if deliveries.is_empty() {
            return;
        }
        if self.context.kind() != ScriptContextKind::Client {
            return;
        }
        let dom = self.context.dom();
        let signals = translate(&dom, &input, &mut self.gui_events, deliveries);
        let _ = self.context.dispatch_gui_signals(signals);
    }
}

/// Turns one batch of GUI actions into script signals.
fn translate(
    dom: &Dom,
    input: &InputRuntime,
    state: &mut GuiEventState,
    deliveries: Vec<DeliveredGuiAction>,
) -> Vec<GuiSignal> {
    let scene = GuiScene::from_dom(dom);
    let mut layout: Option<GuiLayout> = None;
    let mut signals = Vec::new();
    let mut index = 0;
    while index < deliveries.len() {
        match deliveries[index].kind {
            GuiActionKind::HitTest => {
                let action = &deliveries[index];
                if action.pointer == Some(GuiPointerKind::Mouse) {
                    update_hover(
                        &mut signals,
                        state,
                        &action.hits,
                        action.position.unwrap_or(Vector2::ZERO),
                    );
                }
                index += 1;
            }
            GuiActionKind::InputChanged => {
                let start = index;
                index += 1;
                while index < deliveries.len()
                    && deliveries[index].kind == GuiActionKind::InputChanged
                    && same_input(&deliveries[start], &deliveries[index])
                {
                    index += 1;
                }
                let group = &deliveries[start..index];
                let Some(first) = group.first() else {
                    continue;
                };
                let Some(object) = first.input.as_ref() else {
                    continue;
                };
                let kind = object.user_input_type();
                if kind == UserInputType::MouseMovement {
                    let position = object_position(object);
                    for action in group {
                        push_input_signal(&mut signals, input, action, GuiInputEvent::Changed);
                        push_mouse(&mut signals, action.target, GuiMouseEvent::Moved, position);
                    }
                    if let Some(target) = state.drag {
                        let delta = object.delta();
                        scroll_frame(
                            &scene,
                            &mut layout,
                            input,
                            target,
                            Vector2::new(-delta.x, -delta.y),
                        );
                    }
                } else if kind == UserInputType::MouseWheel {
                    let position = object_position(object);
                    for action in group {
                        push_input_signal(&mut signals, input, action, GuiInputEvent::Changed);
                    }
                    // The front-most scrollable target consumes each notch;
                    // its occurrence count is the notch count of the group.
                    let scroll_target = group.iter().find_map(|action| {
                        let instance = scene.instance(NodeId(action.target.get()))?;
                        is_wheel_scrollable(instance).then_some(action.target)
                    });
                    let direction = if object.position().z >= 0.0 {
                        GuiMouseEvent::WheelForward
                    } else {
                        GuiMouseEvent::WheelBackward
                    };
                    for action in group {
                        push_mouse(&mut signals, action.target, direction, position);
                    }
                    if let Some(target) = scroll_target {
                        let notches = group
                            .iter()
                            .filter(|action| action.target == target)
                            .count() as f32;
                        let step = if object.position().z >= 0.0 {
                            -WHEEL_STEP
                        } else {
                            WHEEL_STEP
                        };
                        scroll_frame(
                            &scene,
                            &mut layout,
                            input,
                            target,
                            Vector2::new(0.0, step * notches),
                        );
                    }
                } else {
                    for action in group {
                        push_input_signal(&mut signals, input, action, GuiInputEvent::Changed);
                    }
                }
            }
            GuiActionKind::InputBegan => {
                let action = &deliveries[index];
                if let Some(object) = action.input.as_ref()
                    && object.user_input_type() == UserInputType::Keyboard
                {
                    edit_text_box(&scene, input, action, object);
                }
                push_input_signal(&mut signals, input, action, GuiInputEvent::Began);
                if state.drag.is_none()
                    && let Some(object) = action.input.as_ref()
                    && matches!(
                        object.user_input_type(),
                        UserInputType::MouseButton1 | UserInputType::Touch
                    )
                    && let Some(instance) = scene.instance(NodeId(action.target.get()))
                    && is_scrolling_frame(instance)
                    && scrolling_enabled(instance)
                {
                    state.drag = Some(action.target);
                }
                index += 1;
            }
            GuiActionKind::InputEnded => {
                let action = &deliveries[index];
                push_input_signal(&mut signals, input, action, GuiInputEvent::Ended);
                if let Some(object) = action.input.as_ref()
                    && matches!(
                        object.user_input_type(),
                        UserInputType::MouseButton1 | UserInputType::Touch
                    )
                {
                    state.drag = None;
                }
                index += 1;
            }
            GuiActionKind::ButtonDown => {
                let action = &deliveries[index];
                let secondary = action.button == Some(UserInputType::MouseButton2);
                let position = action.position.unwrap_or(Vector2::ZERO);
                press_button(&scene, input, state, action.target, secondary);
                signals.push(GuiSignal::MouseButtonPosition {
                    object: referent(action.target),
                    secondary,
                    down: true,
                    x: position.x as i32,
                    y: position.y as i32,
                });
                index += 1;
            }
            GuiActionKind::ButtonUp => {
                let action = &deliveries[index];
                let secondary = action.button == Some(UserInputType::MouseButton2);
                let position = action.position.unwrap_or(Vector2::ZERO);
                release_button(&scene, input, state, action.target, secondary);
                signals.push(GuiSignal::MouseButtonPosition {
                    object: referent(action.target),
                    secondary,
                    down: false,
                    x: position.x as i32,
                    y: position.y as i32,
                });
                index += 1;
            }
            GuiActionKind::ButtonClicked => {
                let action = &deliveries[index];
                signals.push(GuiSignal::MouseButtonClick {
                    object: referent(action.target),
                    secondary: action.button == Some(UserInputType::MouseButton2),
                });
                index += 1;
            }
            GuiActionKind::ButtonActivated => {
                let action = &deliveries[index];
                let Some(object) = action.input.as_ref() else {
                    index += 1;
                    continue;
                };
                signals.push(GuiSignal::Activated {
                    object: referent(action.target),
                    input: input.input_view(object),
                    click_count: action.click_count.unwrap_or(0) as i32,
                });
                index += 1;
            }
            GuiActionKind::SecondaryActivated => {
                let action = &deliveries[index];
                let Some(object) = action.input.as_ref() else {
                    index += 1;
                    continue;
                };
                signals.push(GuiSignal::SecondaryActivated {
                    object: referent(action.target),
                    input: input.input_view(object),
                });
                index += 1;
            }
            GuiActionKind::TextInput => {
                let action = &deliveries[index];
                let Some(text) = action.text.as_deref() else {
                    index += 1;
                    continue;
                };
                if let Some(instance) = scene.instance(NodeId(action.target.get())) {
                    insert_text(input, instance, text);
                }
                index += 1;
            }
            GuiActionKind::TextBoxFocused => {
                let action = &deliveries[index];
                if let Some(instance) = scene.instance(NodeId(action.target.get())) {
                    focus_text_box(instance, input);
                    if !input.consume_focus_suppression(action.target) {
                        signals.push(GuiSignal::TextBoxFocused {
                            object: referent(action.target),
                        });
                    }
                }
                index += 1;
            }
            GuiActionKind::TextBoxFocusReleased => {
                let action = &deliveries[index];
                if let Some(instance) = scene.instance(NodeId(action.target.get())) {
                    blur_text_box(instance);
                    if !input.consume_release_suppression(action.target) {
                        signals.push(GuiSignal::TextBoxFocusLost {
                            object: referent(action.target),
                            enter_pressed: action.enter_pressed.unwrap_or(false),
                            input: action.input.as_ref().map(|object| input.input_view(object)),
                        });
                    }
                }
                index += 1;
            }
        }
    }
    signals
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
    runtime: &InputRuntime,
    action: &DeliveredGuiAction,
    event: GuiInputEvent,
) {
    if let Some(object) = action.input.as_ref() {
        signals.push(GuiSignal::Input {
            object: referent(action.target),
            event,
            input: runtime.input_view(object),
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

/// Whether two deliveries share the same input identity.
fn same_input(left: &DeliveredGuiAction, right: &DeliveredGuiAction) -> bool {
    match (&left.input, &right.input) {
        (Some(left), Some(right)) => left == right,
        (None, None) => true,
        _ => false,
    }
}

/// The stored `GuiState` value.
fn gui_state(instance: &rbx_dom::Instance, value: u32) {
    let _ = instance.load_property("GuiState", Variant::Enum(EnumValue(value)));
}

/// Whether the object is a `GuiButton`.
fn is_button(instance: &rbx_dom::Instance) -> bool {
    matches!(
        instance.class_name().as_str(),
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
fn clear_text_on_focus(instance: &rbx_dom::Instance, input: &InputRuntime) -> bool {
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
fn multiline(instance: &rbx_dom::Instance, input: &InputRuntime) -> bool {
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
fn text_editable(instance: &rbx_dom::Instance, input: &InputRuntime) -> bool {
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
fn auto_button_color(instance: &rbx_dom::Instance, input: &InputRuntime) -> bool {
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
    scene: &GuiScene,
    input: &InputRuntime,
    state: &mut GuiEventState,
    target: GuiTargetId,
    _secondary: bool,
) {
    let Some(instance) = scene.instance(NodeId(target.get())) else {
        return;
    };
    if !is_button(instance) {
        return;
    }
    if !interactable(instance) {
        gui_state(instance, GUI_STATE_NON_INTERACTABLE);
        return;
    }
    gui_state(instance, GUI_STATE_PRESS);
    if auto_button_color(instance, input) && !state.base_colors.contains_key(&target) {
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
    scene: &GuiScene,
    input: &InputRuntime,
    state: &mut GuiEventState,
    target: GuiTargetId,
    _secondary: bool,
) {
    let Some(instance) = scene.instance(NodeId(target.get())) else {
        return;
    };
    if !is_button(instance) {
        return;
    }
    if let Some(base) = state.base_colors.remove(&target)
        && auto_button_color(instance, input)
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
fn focus_text_box(instance: &rbx_dom::Instance, input: &InputRuntime) {
    if !is_text_box(instance) {
        return;
    }
    let cleared = clear_text_on_focus(instance, input);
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
fn edit_text_box(
    scene: &GuiScene,
    input: &InputRuntime,
    action: &DeliveredGuiAction,
    object: &InputObject,
) {
    let Some(instance) = scene.instance(NodeId(action.target.get())) else {
        return;
    };
    if !is_text_box(instance) || !text_editable(instance, input) {
        return;
    }
    let shift = input.is_key_down(KeyCode::LeftShift as u32)
        || input.is_key_down(KeyCode::RightShift as u32);
    let control = input.is_key_down(KeyCode::LeftControl as u32)
        || input.is_key_down(KeyCode::RightControl as u32);
    let key = object.key_code();
    match key {
        KeyCode::Backspace => delete_before(instance),
        KeyCode::Delete => delete_after(instance),
        KeyCode::Left => move_cursor(instance, CursorMove::Left),
        KeyCode::Right => move_cursor(instance, CursorMove::Right),
        KeyCode::Home => move_cursor(instance, CursorMove::LineStart),
        KeyCode::End => move_cursor(instance, CursorMove::LineEnd),
        KeyCode::Return | KeyCode::KeypadEnter => {
            if multiline(instance, input) {
                insert_text(input, instance, "\n");
            }
        }
        KeyCode::Tab | KeyCode::Escape => {}
        _ => {
            if !control && let Some(character) = key_character(key, shift) {
                let mut buffer = [0u8; 4];
                let text = character.encode_utf8(&mut buffer).to_owned();
                insert_text(input, instance, &text);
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
fn insert_text(input: &InputRuntime, instance: &rbx_dom::Instance, insert: &str) {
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

/// Scrolls one frame by `delta`, clamped to its resolved canvas.
fn scroll_frame(
    scene: &GuiScene,
    layout: &mut Option<GuiLayout>,
    input: &InputRuntime,
    target: GuiTargetId,
    delta: Vector2,
) {
    let Some(instance) = scene.instance(NodeId(target.get())) else {
        return;
    };
    if !is_scrolling_frame(instance) || !scrolling_enabled(instance) {
        return;
    }
    let axes = scrolling_direction(instance);
    let delta = Vector2::new(
        if axes.0 { delta.x } else { 0.0 },
        if axes.1 { delta.y } else { 0.0 },
    );
    if delta == Vector2::ZERO {
        return;
    }
    let layout = layout.get_or_insert_with(|| {
        let viewport = Viewport::new(input.client_size(), Insets::default());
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
    let current = super::scene::vector2_property(instance, "CanvasPosition")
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
