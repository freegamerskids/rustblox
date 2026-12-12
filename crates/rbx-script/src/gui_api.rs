//! GUI-object script signals.
//!
//! The input subsystem decides which GUI objects receive a pointer or
//! keyboard action and records the ordered deliveries. This module turns a
//! translated delivery list into the class signals (`InputBegan`,
//! `MouseButton1Down`, `Focused`, ...), owns the `TextBox` focus methods and
//! `GuiService.SelectedObject`, and fires the class events through the normal
//! engine signal path so `Workspace.SignalBehaviour` applies.
//!
//! It defines only plain signal descriptions; the player integration maps
//! `rbx_input` deliveries and DOM instances onto them, because `rbx-script`
//! cannot depend on the input or GUI crates.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, Value};
use rbx_variant::Ref;

use crate::enum_api;
use crate::error::ScriptError;
use crate::host::HostState;
use crate::input::InputObjectView;
use crate::instance_api::{self, InstanceData};
use crate::signal_api;

/// One `GuiObject` input event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GuiInputEvent {
    /// `GuiObject.InputBegan`.
    Began,
    /// `GuiObject.InputChanged`.
    Changed,
    /// `GuiObject.InputEnded`.
    Ended,
}

impl GuiInputEvent {
    /// The signal name script sees.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Began => "InputBegan",
            Self::Changed => "InputChanged",
            Self::Ended => "InputEnded",
        }
    }
}

/// One pointer event at a fixed position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GuiMouseEvent {
    /// `GuiObject.MouseEnter`.
    Enter,
    /// `GuiObject.MouseLeave`.
    Leave,
    /// `GuiObject.MouseMoved`.
    Moved,
    /// `GuiObject.MouseWheelForward`.
    WheelForward,
    /// `GuiObject.MouseWheelBackward`.
    WheelBackward,
}

impl GuiMouseEvent {
    /// The signal name script sees.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Enter => "MouseEnter",
            Self::Leave => "MouseLeave",
            Self::Moved => "MouseMoved",
            Self::WheelForward => "MouseWheelForward",
            Self::WheelBackward => "MouseWheelBackward",
        }
    }
}

/// One script-visible GUI signal occurrence.
///
/// The integration builds these in dispatch order and hands them to
/// [`crate::ScriptContext::dispatch_gui_signals`].
#[derive(Debug, Clone)]
pub enum GuiSignal {
    /// `InputBegan`/`InputChanged`/`InputEnded` with the live input object.
    Input {
        /// The receiving object.
        object: Ref,
        /// The input phase.
        event: GuiInputEvent,
        /// The live input.
        input: Rc<dyn InputObjectView>,
    },
    /// `MouseButton1Down`/`MouseButton2Down` or the matching up event.
    MouseButtonPosition {
        /// The receiving button.
        object: Ref,
        /// Whether this is the secondary button.
        secondary: bool,
        /// Whether this is the down or the up event.
        down: bool,
        /// Pointer X in GUI space, truncated to whole pixels.
        x: i32,
        /// Pointer Y in GUI space, truncated to whole pixels.
        y: i32,
    },
    /// `MouseButton1Click` or `MouseButton2Click`.
    MouseButtonClick {
        /// The receiving button.
        object: Ref,
        /// Whether this is the secondary button.
        secondary: bool,
    },
    /// `GuiButton.Activated`.
    Activated {
        /// The activating button.
        object: Ref,
        /// The live activation input.
        input: Rc<dyn InputObjectView>,
        /// The rapid-click count.
        click_count: i32,
    },
    /// `GuiButton.SecondaryActivated`.
    SecondaryActivated {
        /// The activating button.
        object: Ref,
        /// The live activation input.
        input: Rc<dyn InputObjectView>,
    },
    /// `MouseEnter`, `MouseLeave`, `MouseMoved` or a wheel event.
    Mouse {
        /// The receiving object.
        object: Ref,
        /// The mouse event.
        event: GuiMouseEvent,
        /// Pointer X in GUI space, truncated to whole pixels.
        x: i32,
        /// Pointer Y in GUI space, truncated to whole pixels.
        y: i32,
    },
    /// `GuiObject.SelectionGained` or `SelectionLost` caused by a script
    /// write to `GuiService.SelectedObject`.
    Selection {
        /// The gaining or losing object.
        object: Ref,
        /// Whether the object gained selection.
        gained: bool,
    },
    /// A navigation selection change.
    ///
    /// The dispatcher updates the host-owned `GuiService.SelectedObject` and
    /// fires `SelectionLost` on `previous` before `SelectionGained` on `next`,
    /// both with `direction` (a numeric `GuiNavigationDirection`).
    SelectionChanged {
        /// The object that lost the selection.
        previous: Option<Ref>,
        /// The object that gained the selection.
        next: Option<Ref>,
        /// The numeric `GuiNavigationDirection`.
        direction: u32,
    },
    /// `TextBox.Focused`.
    TextBoxFocused {
        /// The text box.
        object: Ref,
    },
    /// `TextBox.FocusLost`.
    TextBoxFocusLost {
        /// The text box.
        object: Ref,
        /// Whether Enter submitted a single-line box.
        enter_pressed: bool,
        /// The input that caused the loss, when one did.
        input: Option<Rc<dyn InputObjectView>>,
    },
}

/// The GUI interaction operations the script layer needs from the client.
///
/// The player integration implements this over the input service and its GUI
/// target map. Every method takes `&self`; the provider uses interior
/// mutability so a script method called from inside an input handler is safe.
pub trait GuiInteraction {
    /// Focuses one `TextBox` by its instance referent.
    fn capture_text_box_focus(&self, object: Ref);
    /// Releases the focused `TextBox`, reporting whether Enter submitted it.
    fn release_text_box_focus(&self, submitted: bool);
    /// The currently focused text box, if any.
    fn focused_text_box(&self) -> Option<Ref>;
    /// Whether one specific text box currently has focus.
    fn is_text_box_focused(&self, object: Ref) -> bool;
    /// Notifies the client that a script assigned
    /// `GuiService.SelectedObject`, so gamepad navigation starts from the new
    /// object. The script layer fires the selection pair itself.
    fn set_selected_object(&self, _object: Option<Ref>) {}
}

/// The receiver of GUI-layer signals delivered from inside an input dispatch.
///
/// The script frame installs an implementation on the input provider, which
/// calls it synchronously for each GUI-layer delivery. This is what places
/// `GuiObject` signals before the `ContextActionService` and
/// `UserInputService` events of the same input (input.md section 3.6.4).
pub trait GuiSignalSink {
    /// Fires one ordered chunk of GUI signals.
    fn deliver(&self, signals: Vec<GuiSignal>) -> Result<(), ScriptError>;
}

/// The script host's GUI-signal sink.
struct HostSignalSink {
    lua: Lua,
    host: Rc<RefCell<HostState>>,
}

impl GuiSignalSink for HostSignalSink {
    fn deliver(&self, signals: Vec<GuiSignal>) -> Result<(), ScriptError> {
        dispatch(&self.lua, &self.host, signals)?;
        crate::host::flush(&self.lua, &self.host)
    }
}

/// Builds the sink the input frame installs for one dispatch.
pub(crate) fn host_signal_sink(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Rc<dyn GuiSignalSink> {
    Rc::new(HostSignalSink {
        lua: lua.clone(),
        host: Rc::clone(host),
    })
}

/// The signal name and arguments for one occurrence.
fn signal_parts(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    signal: &GuiSignal,
) -> Result<(&'static str, Ref, Vec<Value>), ScriptError> {
    let (name, object, args) = match signal {
        GuiSignal::Input {
            object,
            event,
            input,
        } => {
            let value =
                crate::datatypes::input_object::userdata_value(lua, host, Rc::clone(input))?;
            (event.name(), *object, vec![Value::UserData(value)])
        }
        GuiSignal::MouseButtonPosition {
            object,
            secondary,
            down,
            x,
            y,
        } => {
            let name = match (secondary, down) {
                (false, true) => "MouseButton1Down",
                (false, false) => "MouseButton1Up",
                (true, true) => "MouseButton2Down",
                (true, false) => "MouseButton2Up",
            };
            (
                name,
                *object,
                vec![Value::Integer(i64::from(*x)), Value::Integer(i64::from(*y))],
            )
        }
        GuiSignal::MouseButtonClick { object, secondary } => (
            if *secondary {
                "MouseButton2Click"
            } else {
                "MouseButton1Click"
            },
            *object,
            Vec::new(),
        ),
        GuiSignal::Activated {
            object,
            input,
            click_count,
        } => {
            let value =
                crate::datatypes::input_object::userdata_value(lua, host, Rc::clone(input))?;
            (
                "Activated",
                *object,
                vec![
                    Value::UserData(value),
                    Value::Integer(i64::from(*click_count)),
                ],
            )
        }
        GuiSignal::SecondaryActivated { object, input } => {
            let value =
                crate::datatypes::input_object::userdata_value(lua, host, Rc::clone(input))?;
            ("SecondaryActivated", *object, vec![Value::UserData(value)])
        }
        GuiSignal::Mouse {
            object,
            event,
            x,
            y,
        } => (
            event.name(),
            *object,
            vec![Value::Integer(i64::from(*x)), Value::Integer(i64::from(*y))],
        ),
        GuiSignal::Selection { object, gained } => {
            let direction = enum_api::item_value(lua, host, "GuiNavigationDirection", "None")?;
            (
                if *gained {
                    "SelectionGained"
                } else {
                    "SelectionLost"
                },
                *object,
                vec![Value::UserData(direction)],
            )
        }
        GuiSignal::SelectionChanged { .. } => {
            return Err(ScriptError::WrongContext(
                "selection changes are applied by the dispatcher",
            ));
        }
        GuiSignal::TextBoxFocused { object } => ("Focused", *object, Vec::new()),
        GuiSignal::TextBoxFocusLost {
            object,
            enter_pressed,
            input,
        } => {
            let input = match input {
                Some(input) => {
                    let value = crate::datatypes::input_object::userdata_value(
                        lua,
                        host,
                        Rc::clone(input),
                    )?;
                    Value::UserData(value)
                }
                None => Value::Nil,
            };
            (
                "FocusLost",
                *object,
                vec![Value::Boolean(*enter_pressed), input],
            )
        }
    };
    Ok((name, object, args))
}

/// Fires a list of GUI signal occurrences in order.
pub(crate) fn dispatch(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    signals: Vec<GuiSignal>,
) -> Result<(), ScriptError> {
    for signal in signals {
        if let GuiSignal::SelectionChanged {
            previous,
            next,
            direction,
        } = &signal
        {
            fire_selection(lua, host, *previous, *next, *direction)?;
            continue;
        }
        let (name, object, args) = signal_parts(lua, host, &signal)?;
        signal_api::fire_named(lua, host, object, name, args)?;
    }
    Ok(())
}

/// Applies a navigation selection change and fires the pair.
///
/// `previous` and `next` are referents; both events carry `direction`.
fn fire_selection(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    previous: Option<Ref>,
    next: Option<Ref>,
    direction: u32,
) -> Result<(), ScriptError> {
    host.borrow_mut().selected_object = next;
    if previous == next {
        return Ok(());
    }
    let direction = direction_name(direction);
    if let Some(previous) = previous {
        signal_api::fire_named(
            lua,
            host,
            previous,
            "SelectionLost",
            selection_args(lua, host, direction)?,
        )?;
    }
    if let Some(next) = next {
        signal_api::fire_named(
            lua,
            host,
            next,
            "SelectionGained",
            selection_args(lua, host, direction)?,
        )?;
    }
    Ok(())
}

/// The `GuiNavigationDirection` name for a numeric item value.
fn direction_name(value: u32) -> &'static str {
    match value {
        1 => "Up",
        2 => "Down",
        3 => "Left",
        4 => "Right",
        _ => "None",
    }
}

/// Reads the host-owned `GuiService.SelectedObject` property.
pub(crate) fn special_property(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    key: &str,
) -> Result<Option<Value>, ScriptError> {
    if instance.class_name() != "GuiService" {
        return Ok(None);
    }
    match key {
        "PreferredTransparency" => return Ok(Some(Value::Number(1.0))),
        "PreferredTextSize" => {
            let value = crate::enum_api::item_value(lua, host, "PreferredTextSize", "Medium")?;
            return Ok(Some(Value::UserData(value)));
        }
        "ReducedMotionEnabled" => return Ok(Some(Value::Boolean(false))),
        _ => {}
    }
    if key != "SelectedObject" {
        return Ok(None);
    }
    let selected = host.borrow().selected_object;
    let Some(referent) = selected else {
        return Ok(Some(Value::Nil));
    };
    let Some(target) = host.borrow().instance(referent) else {
        return Ok(Some(Value::Nil));
    };
    let value = instance_api::instance_value(lua, host, &target)?;
    Ok(Some(Value::UserData(value)))
}

/// Applies a `GuiService.SelectedObject` write and fires the selection pair.
pub(crate) fn write_member(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    name: &str,
    value: &Value,
) -> Result<bool, ScriptError> {
    if name != "SelectedObject" || instance.class_name() != "GuiService" {
        return Ok(false);
    }
    let next = match value {
        Value::Nil => None,
        Value::UserData(userdata) => {
            let data = userdata.borrow::<InstanceData>().map_err(|_| {
                ScriptError::InvalidPropertyType {
                    property: name.to_owned(),
                    expected: "Instance or nil",
                }
            })?;
            let target = data.instance.clone();
            drop(data);
            let gui_object = {
                let metadata = host.borrow().metadata.clone();
                crate::host::is_a(metadata.as_ref(), target.class_name(), "GuiObject")
                    || target.class_name() == "GuiObject"
            };
            if !gui_object {
                return Err(ScriptError::InvalidPropertyType {
                    property: name.to_owned(),
                    expected: "GuiObject or nil",
                });
            }
            Some(target.referent())
        }
        _ => {
            return Err(ScriptError::InvalidPropertyType {
                property: name.to_owned(),
                expected: "Instance or nil",
            });
        }
    };
    let previous = host.borrow().selected_object;
    if previous == next {
        return Ok(true);
    }
    host.borrow_mut().selected_object = next;
    let gui = host.borrow().gui.clone();
    if let Some(gui) = gui {
        gui.set_selected_object(next);
    }
    if let Some(previous) = previous {
        signal_api::fire_named(
            lua,
            host,
            previous,
            "SelectionLost",
            selection_args(lua, host, "None")?,
        )?;
    }
    if let Some(next) = next {
        signal_api::fire_named(
            lua,
            host,
            next,
            "SelectionGained",
            selection_args(lua, host, "None")?,
        )?;
    }
    Ok(true)
}

/// The `GuiNavigationDirection` argument of a selection event.
fn selection_args(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    direction: &str,
) -> Result<Vec<Value>, ScriptError> {
    let direction = enum_api::item_value(lua, host, "GuiNavigationDirection", direction)?;
    Ok(vec![Value::UserData(direction)])
}

/// The `TextBox` methods owned by the host.
pub(crate) fn member_function(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    key: &str,
) -> Option<Function> {
    if instance.class_name() != "TextBox" {
        return None;
    }
    let host = Rc::clone(host);
    match key {
        "CaptureFocus" => lua
            .create_function(move |lua, this: AnyUserData| -> mlua::Result<()> {
                let data = this.borrow::<InstanceData>()?;
                capture_focus(lua, &host, &data.instance).map_err(mlua::Error::from)
            })
            .ok(),
        "ReleaseFocus" => lua
            .create_function(
                move |lua, (this, submitted): (AnyUserData, Option<bool>)| -> mlua::Result<()> {
                    let data = this.borrow::<InstanceData>()?;
                    release_focus(lua, &host, &data.instance, submitted.unwrap_or(false))
                        .map_err(mlua::Error::from)
                },
            )
            .ok(),
        "IsFocused" => lua
            .create_function(move |_, this: AnyUserData| -> mlua::Result<bool> {
                let data = this.borrow::<InstanceData>()?;
                let gui = {
                    let state = host.borrow();
                    state.gui.clone()
                };
                Ok(gui.is_some_and(|gui| gui.is_text_box_focused(data.instance.referent())))
            })
            .ok(),
        _ => None,
    }
}

/// Writes one engine-owned property without the read-only refusal.
fn write_property(instance: &rbx_dom::Instance, name: &str, value: rbx_variant::Variant) {
    let _ = instance.load_property(name, value);
}

/// Captures focus for one text box and fires the focus pair.
pub(crate) fn capture_focus(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
) -> Result<(), ScriptError> {
    let referent = instance.referent();
    let gui = {
        let state = host.borrow();
        state.gui.clone()
    };
    let Some(gui) = gui else {
        return Err(ScriptError::WrongContext(
            "GUI services are only available on the client",
        ));
    };
    let previous = gui.focused_text_box();
    if previous == Some(referent) {
        return Ok(());
    }
    // Move the engine focus before notifying the old box. A `FocusLost`
    // handler that captures another box would otherwise re-enter this
    // transition while the old box still reads as focused, firing
    // `FocusLost` for it again.
    gui.capture_text_box_focus(referent);
    write_property(instance, "HasFocus", rbx_variant::Variant::Bool(true));
    let cleared = clear_text_on_focus(host, instance);
    if cleared {
        write_property(
            instance,
            "Text",
            rbx_variant::Variant::String(String::new()),
        );
    }
    let cursor = if cleared {
        1
    } else {
        text_length(instance) as i32 + 1
    };
    write_property(
        instance,
        "CursorPosition",
        rbx_variant::Variant::Int32(cursor),
    );
    write_property(instance, "SelectionStart", rbx_variant::Variant::Int32(-1));
    if let Some(previous) = previous {
        if let Some(previous_instance) = host.borrow().instance(previous) {
            write_property(
                &previous_instance,
                "HasFocus",
                rbx_variant::Variant::Bool(false),
            );
            write_property(
                &previous_instance,
                "CursorPosition",
                rbx_variant::Variant::Int32(-1),
            );
            write_property(
                &previous_instance,
                "SelectionStart",
                rbx_variant::Variant::Int32(-1),
            );
        }
        signal_api::fire_named(
            lua,
            host,
            previous,
            "FocusLost",
            vec![Value::Boolean(false), Value::Nil],
        )?;
    }
    signal_api::fire_named(lua, host, referent, "Focused", Vec::new())?;
    Ok(())
}

/// Releases focus for one text box and fires `FocusLost`.
pub(crate) fn release_focus(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    submitted: bool,
) -> Result<(), ScriptError> {
    let referent = instance.referent();
    let gui = {
        let state = host.borrow();
        state.gui.clone()
    };
    let Some(gui) = gui else {
        return Err(ScriptError::WrongContext(
            "GUI services are only available on the client",
        ));
    };
    if !gui.is_text_box_focused(referent) {
        return Ok(());
    }
    gui.release_text_box_focus(submitted);
    write_property(instance, "HasFocus", rbx_variant::Variant::Bool(false));
    write_property(instance, "CursorPosition", rbx_variant::Variant::Int32(-1));
    write_property(instance, "SelectionStart", rbx_variant::Variant::Int32(-1));
    signal_api::fire_named(
        lua,
        host,
        referent,
        "FocusLost",
        vec![Value::Boolean(submitted), Value::Nil],
    )?;
    Ok(())
}

/// The UTF-8 byte length of the box's stored text.
fn text_length(instance: &rbx_dom::Instance) -> usize {
    match instance.get_property("Text") {
        Some(rbx_variant::Variant::String(text)) => text.len(),
        _ => 0,
    }
}

/// Whether the box clears its text when focus is captured.
fn clear_text_on_focus(host: &Rc<RefCell<HostState>>, instance: &rbx_dom::Instance) -> bool {
    if let Some(rbx_variant::Variant::Bool(value)) = instance.get_property("ClearTextOnFocus") {
        return value;
    }
    host.borrow()
        .metadata
        .default_property("TextBox", "ClearTextOnFocus")
        .is_none_or(|value| matches!(value, rbx_variant::Variant::Bool(true)))
}
