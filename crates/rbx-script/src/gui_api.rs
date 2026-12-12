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

use mlua::{AnyUserData, Function, Lua, Table, Value, Variadic};
use rbx_math::Vector2;
use rbx_variant::{Ref, VariantType};

use crate::anim::{PlaybackState, TweenHandle, TweenInfoSpec};
use crate::enum_api;
use crate::error::ScriptError;
use crate::host::HostState;
use crate::input::InputObjectView;
use crate::instance_api::{self, InstanceData};
use crate::signal_api;

/// One node of the tree `LayerCollector:GetLayoutNodeTree` returns.
///
/// The dictionary shape is documented in `docs/spec/gui-layout.md` section
/// 6.10; Roblox does not document the keys of this deprecated member.
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutNodeTree {
    /// The `GuiObject` (or layer collector) this node describes.
    pub instance: Ref,
    /// `AbsolutePosition`, relative to the layer canvas origin.
    pub position: Vector2,
    /// `AbsoluteSize`.
    pub size: Vector2,
    /// `AbsoluteRotation` in degrees.
    pub rotation: f32,
    /// Whether the node paints and participates in hit testing.
    pub visible: bool,
    /// The `AbsoluteContentSize` reported by an attached layout, or zero.
    pub content_size: Vector2,
    /// Child nodes in instance insertion order.
    pub children: Vec<LayoutNodeTree>,
}

/// The pages of one `UIPageLayout`, in the layout engine's page order.
#[derive(Debug, Clone, PartialEq)]
pub struct PageLayoutState {
    /// Page referents ordered by their resolved page index.
    pub pages: Vec<Ref>,
    /// The page that currently occupies the content rectangle, if one was
    /// selected. A layout that was never navigated reports `None` and starts
    /// navigation from the first page.
    pub current: Option<Ref>,
}

/// One `UIPageLayout` navigation request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageRequest {
    /// `UIPageLayout:Next`.
    Next,
    /// `UIPageLayout:Previous`.
    Previous,
    /// `UIPageLayout:JumpTo(page)`.
    JumpTo(Ref),
    /// `UIPageLayout:JumpToIndex(index)`.
    JumpToIndex(i64),
}

/// The pages one navigation changed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PageChange {
    /// The new current page.
    pub current: Option<Ref>,
    /// Pages that started intersecting the viewport.
    pub entered: Vec<Ref>,
    /// Pages that stopped intersecting the viewport.
    pub left: Vec<Ref>,
}

/// One deprecated `GuiObject:Tween*` transition.
#[derive(Clone)]
pub(crate) struct LegacyTween {
    /// The animated instance.
    pub(crate) target: Ref,
    /// The properties the transition owns.
    pub(crate) properties: Vec<String>,
    /// The completion callback, if one was supplied.
    pub(crate) callback: Option<Function>,
}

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
    /// The ordered `GuiObject` referents under a screen point, front-most
    /// first. The point is in GUI space (relative to the top-left of the inset
    /// area, as `BasePlayerGui:GetGuiObjectsAtPosition` documents it) and
    /// `root` is the receiving `BasePlayerGui`, which scopes the result to its
    /// own descendants.
    fn gui_objects_at_position(&self, root: Ref, point: Vector2) -> Vec<Ref>;
    /// The ordered `GuiObject` referents under a point in one layer
    /// collector's canvas space, front-most first.
    fn layer_gui_objects_at_position(&self, layer: Ref, point: Vector2) -> Vec<Ref>;
    /// The layout node tree the engine resolved for one layer collector.
    fn layout_node_tree(&self, layer: Ref) -> Option<LayoutNodeTree>;
    /// The pages of one `UIPageLayout` in layout order.
    fn page_layout_state(&self, layout: Ref) -> Option<PageLayoutState>;
    /// Applies one page navigation to `layout`.
    ///
    /// `order` overrides the layout engine's page order with the caller's
    /// custom-sort order; an empty slice uses the engine order. The provider
    /// writes `CurrentPage` and reports the pages the transition changed so
    /// the script layer can fire the events.
    fn navigate_page_layout(
        &self,
        layout: Ref,
        order: &[Ref],
        request: PageRequest,
    ) -> Result<PageChange, String>;
    /// Runs a layout pass now and writes the computed `Absolute*` properties
    /// back to the tree, as `UIPageLayout:ApplyLayout` requests.
    fn apply_layout_now(&self, layout: Ref) -> Result<(), String>;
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

/// The GUI-layer methods owned by the host: the deprecated `GuiObject`
/// transition family, the layer collector queries, and `UIPageLayout`
/// navigation.
pub(crate) fn member_function(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    key: &str,
) -> Option<Function> {
    let class = instance.class_name();
    if matches!(key, "TweenPosition" | "TweenSize" | "TweenSizeAndPosition") {
        let metadata = host.borrow().metadata.clone();
        if crate::host::is_a(metadata.as_ref(), class, "GuiObject") {
            return legacy_tween_function(lua, host, instance, key);
        }
        return None;
    }
    if key == "GetGuiObjectsAtPosition" {
        let metadata = host.borrow().metadata.clone();
        let is_layer = crate::host::is_a(metadata.as_ref(), class, "LayerCollector");
        let is_player_gui = crate::host::is_a(metadata.as_ref(), class, "BasePlayerGui");
        if is_layer || is_player_gui {
            return gui_objects_at_position_function(lua, host, instance, is_layer);
        }
        return None;
    }
    if key == "GetLayoutNodeTree" {
        let metadata = host.borrow().metadata.clone();
        if crate::host::is_a(metadata.as_ref(), class, "LayerCollector") {
            return layout_node_tree_function(lua, host, instance);
        }
        return None;
    }
    if class == "UIPageLayout"
        && matches!(
            key,
            "Next"
                | "Previous"
                | "JumpTo"
                | "JumpToIndex"
                | "ApplyLayout"
                | "SetCustomSortFunction"
        )
    {
        return page_layout_function(lua, host, instance, key);
    }
    if class != "TextBox" {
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

/// Strips the receiver argument every instance method receives.
fn split_self(args: Variadic<Value>) -> mlua::Result<Vec<Value>> {
    let mut values: Vec<Value> = args.into_iter().collect();
    if values.is_empty() {
        return Err(mlua::Error::RuntimeError(
            "missing self argument".to_owned(),
        ));
    }
    values.remove(0);
    Ok(values)
}

/// One numeric argument with the standard Luau method-argument error.
fn number_argument(values: &[Value], index: usize, member: &str) -> mlua::Result<f64> {
    match values.get(index) {
        Some(Value::Number(number)) => Ok(*number),
        Some(Value::Integer(integer)) => Ok(*integer as f64),
        Some(other) => Err(mlua::Error::RuntimeError(format!(
            "invalid argument #{} to '{member}' (number expected, got {})",
            index + 1,
            other.type_name()
        ))),
        None => Err(mlua::Error::RuntimeError(format!(
            "invalid argument #{} to '{member}' (number expected, got no value)",
            index + 1
        ))),
    }
}

/// The GUI interaction provider, or the standard client-only error.
fn gui_provider(host: &Rc<RefCell<HostState>>) -> mlua::Result<Rc<dyn GuiInteraction>> {
    host.borrow().gui.clone().ok_or_else(|| {
        mlua::Error::RuntimeError("GUI services are only available on the client".to_owned())
    })
}

/// Builds one deprecated `GuiObject:Tween*` method.
fn legacy_tween_function(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    key: &str,
) -> Option<Function> {
    let host = Rc::clone(host);
    let instance = instance.clone();
    let member = key.to_owned();
    lua.create_function(move |lua, args: Variadic<Value>| -> mlua::Result<bool> {
        let values = split_self(args)?;
        run_legacy_tween(lua, &host, &instance, &member, &values)
    })
    .ok()
}

/// Runs one deprecated transition:
/// `(end, easingDirection, easingStyle, time, override, callback) -> bool`.
fn run_legacy_tween(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    member: &str,
    values: &[Value],
) -> mlua::Result<bool> {
    let properties: &[&'static str] = match member {
        "TweenPosition" => &["Position"],
        "TweenSize" => &["Size"],
        "TweenSizeAndPosition" => &["Size", "Position"],
        other => {
            return Err(mlua::Error::RuntimeError(format!(
                "{other} is not a GuiObject transition"
            )));
        }
    };
    let mut goals = Vec::with_capacity(properties.len());
    for (offset, property) in properties.iter().enumerate() {
        let Some(value) = values.get(offset) else {
            return Err(mlua::Error::RuntimeError(format!(
                "invalid argument #{} to '{member}' (UDim2 expected, got no value)",
                offset + 1
            )));
        };
        let converted = crate::convert::lua_to_variant(lua, host, value, Some(VariantType::UDim2))
            .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
        goals.push(((*property).to_owned(), converted));
    }
    let mut index = properties.len();
    let easing_direction = match values.get(index) {
        None | Some(Value::Nil) => 1,
        Some(value) => crate::anim_api::enum_value(value, "EasingDirection", member)?,
    };
    index += 1;
    let easing_style = match values.get(index) {
        None | Some(Value::Nil) => 3,
        Some(value) => crate::anim_api::enum_value(value, "EasingStyle", member)?,
    };
    index += 1;
    let time = match values.get(index) {
        None | Some(Value::Nil) => 1.0,
        Some(value) => crate::anim_api::number(value, member)?,
    };
    index += 1;
    let override_ = match values.get(index) {
        None | Some(Value::Nil) => false,
        Some(Value::Boolean(value)) => *value,
        Some(other) => {
            return Err(mlua::Error::RuntimeError(format!(
                "invalid argument #{} to '{member}' (boolean expected, got {})",
                index + 1,
                other.type_name()
            )));
        }
    };
    index += 1;
    let callback = match values.get(index) {
        None | Some(Value::Nil) => None,
        Some(Value::Function(function)) => Some(function.clone()),
        Some(other) => {
            return Err(mlua::Error::RuntimeError(format!(
                "invalid argument #{} to '{member}' (function expected, got {})",
                index + 1,
                other.type_name()
            )));
        }
    };

    let target = instance.referent();
    let conflicting = conflicting_legacy_tweens(host, target, properties);
    if !conflicting.is_empty() && !override_ {
        return Ok(false);
    }

    let info = TweenInfoSpec {
        time,
        easing_style,
        easing_direction,
        repeat_count: 0,
        reverses: false,
        delay_time: 0.0,
    };
    // Validation happens before a running transition is touched, so an
    // invalid style or goal leaves it running.
    let handle = {
        let provider = crate::anim_api::provider(host)?;
        provider
            .borrow_mut()
            .create_tween(target, &info, &goals)
            .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?
    };
    // A superseded transition stops where it is and reports `Canceled`
    // before the replacement captures its start values.
    for handle in conflicting {
        let events = {
            let provider = crate::anim_api::provider(host)?;
            provider
                .borrow_mut()
                .cancel_tween(TweenHandle(handle))
                .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?
        };
        for event in events {
            crate::anim_api::fire_tween_event(lua, host, event)
                .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
        }
    }
    let record = LegacyTween {
        target,
        properties: properties
            .iter()
            .map(|property| (*property).to_owned())
            .collect(),
        callback,
    };
    {
        let mut state = host.borrow_mut();
        state.legacy_tweens.insert(handle.0, record);
        for property in properties {
            state
                .legacy_tween_owners
                .insert((target, (*property).to_owned()), handle.0);
        }
    }
    let displaced = {
        let provider = crate::anim_api::provider(host)?;
        provider.borrow_mut().play_tween(handle)
    };
    let displaced = match displaced {
        Ok(events) => events,
        Err(error) => {
            take_legacy_tween(host, handle.0);
            return Err(mlua::Error::RuntimeError(error.to_string()));
        }
    };
    for event in displaced {
        crate::anim_api::fire_tween_event(lua, host, event)
            .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    }
    Ok(true)
}

/// The legacy transitions that currently own one of `properties` on `target`.
fn conflicting_legacy_tweens(
    host: &Rc<RefCell<HostState>>,
    target: Ref,
    properties: &[&'static str],
) -> Vec<u64> {
    let mut owners = Vec::new();
    {
        let state = host.borrow();
        for property in properties {
            if let Some(handle) = state
                .legacy_tween_owners
                .get(&(target, (*property).to_owned()))
                .copied()
                && !owners.contains(&handle)
            {
                owners.push(handle);
            }
        }
    }
    let Ok(provider) = crate::anim_api::provider(host) else {
        return Vec::new();
    };
    owners.retain(|handle| {
        matches!(
            provider.borrow_mut().tween_state(TweenHandle(*handle)),
            Some(PlaybackState::Delayed | PlaybackState::Playing | PlaybackState::Paused)
        )
    });
    owners
}

/// Removes one legacy transition and releases its property channels.
pub(crate) fn take_legacy_tween(host: &Rc<RefCell<HostState>>, handle: u64) -> Option<LegacyTween> {
    let record = host.borrow_mut().legacy_tweens.remove(&handle)?;
    {
        let mut state = host.borrow_mut();
        for property in &record.properties {
            let key = (record.target, property.clone());
            if state.legacy_tween_owners.get(&key) == Some(&handle) {
                state.legacy_tween_owners.remove(&key);
            }
        }
    }
    Some(record)
}

/// Calls one legacy transition's completion callback with `TweenStatus`.
pub(crate) fn fire_legacy_tween_callback(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    record: &LegacyTween,
    state: PlaybackState,
) -> Result<(), ScriptError> {
    let Some(callback) = record.callback.clone() else {
        return Ok(());
    };
    let name = if state == PlaybackState::Completed {
        "Completed"
    } else {
        "Canceled"
    };
    let status = enum_api::item_value(lua, host, "TweenStatus", name)?;
    callback
        .call::<()>(Value::UserData(status))
        .map_err(|error| ScriptError::Lua(error.to_string()))
}

/// Builds `BasePlayerGui:GetGuiObjectsAtPosition` or the layer-collector
/// version of the same member.
fn gui_objects_at_position_function(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    is_layer: bool,
) -> Option<Function> {
    let host = Rc::clone(host);
    let receiver = instance.referent();
    lua.create_function(move |lua, args: Variadic<Value>| -> mlua::Result<Table> {
        let values = split_self(args)?;
        let x = number_argument(&values, 0, "GetGuiObjectsAtPosition")? as f32;
        let y = number_argument(&values, 1, "GetGuiObjectsAtPosition")? as f32;
        let provider = gui_provider(&host)?;
        let point = Vector2::new(x, y);
        let hits = if is_layer {
            provider.layer_gui_objects_at_position(receiver, point)
        } else {
            provider.gui_objects_at_position(receiver, point)
        };
        let table = lua.create_table()?;
        let mut index = 1;
        for hit in hits {
            let target = host.borrow().instance(hit);
            let Some(target) = target else {
                continue;
            };
            table.set(index, instance_api::instance_value(lua, &host, &target)?)?;
            index += 1;
        }
        Ok(table)
    })
    .ok()
}

/// Builds `LayerCollector:GetLayoutNodeTree`.
fn layout_node_tree_function(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
) -> Option<Function> {
    let host = Rc::clone(host);
    let layer = instance.referent();
    lua.create_function(move |lua, args: Variadic<Value>| -> mlua::Result<Table> {
        let _ = split_self(args)?;
        let provider = gui_provider(&host)?;
        let Some(tree) = provider.layout_node_tree(layer) else {
            return lua.create_table();
        };
        layout_node_table(lua, &host, &tree)
    })
    .ok()
}

/// Converts one layout node into its script dictionary.
fn layout_node_table(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    node: &LayoutNodeTree,
) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let instance = host.borrow().instance(node.instance);
    if let Some(instance) = instance {
        table.set(
            "Instance",
            instance_api::instance_value(lua, host, &instance)?,
        )?;
    }
    table.set(
        "AbsolutePosition",
        Value::UserData(crate::datatypes::create_userdata(lua, node.position)?),
    )?;
    table.set(
        "AbsoluteSize",
        Value::UserData(crate::datatypes::create_userdata(lua, node.size)?),
    )?;
    table.set("AbsoluteRotation", node.rotation)?;
    table.set("Visible", node.visible)?;
    table.set(
        "AbsoluteContentSize",
        Value::UserData(crate::datatypes::create_userdata(lua, node.content_size)?),
    )?;
    let children = lua.create_table()?;
    for (index, child) in node.children.iter().enumerate() {
        children.set(index + 1, layout_node_table(lua, host, child)?)?;
    }
    table.set("Children", children)?;
    Ok(table)
}

/// Builds one `UIPageLayout` method.
fn page_layout_function(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    key: &str,
) -> Option<Function> {
    let host = Rc::clone(host);
    let layout = instance.clone();
    let member = key.to_owned();
    lua.create_function(move |lua, args: Variadic<Value>| -> mlua::Result<()> {
        let values = split_self(args)?;
        run_page_layout(lua, &host, &layout, &member, &values)
    })
    .ok()
}

/// Runs one `UIPageLayout` method.
fn run_page_layout(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    layout: &rbx_dom::Instance,
    member: &str,
    values: &[Value],
) -> mlua::Result<()> {
    let referent = layout.referent();
    match member {
        "ApplyLayout" => {
            let provider = gui_provider(host)?;
            provider
                .apply_layout_now(referent)
                .map_err(mlua::Error::RuntimeError)?;
            Ok(())
        }
        "SetCustomSortFunction" => {
            match values.first() {
                Some(Value::Nil) | None => {
                    host.borrow_mut().page_sort_functions.remove(&referent);
                }
                Some(Value::Function(function)) => {
                    host.borrow_mut()
                        .page_sort_functions
                        .insert(referent, function.clone());
                }
                Some(other) => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "invalid argument #1 to 'SetCustomSortFunction' \
                         (function expected, got {})",
                        other.type_name()
                    )));
                }
            }
            Ok(())
        }
        "Next" | "Previous" | "JumpTo" | "JumpToIndex" => {
            let provider = gui_provider(host)?;
            let Some(state) = provider.page_layout_state(referent) else {
                return Ok(());
            };
            let order = custom_page_order(lua, host, layout, &state)?;
            let request = match member {
                "Next" => PageRequest::Next,
                "Previous" => PageRequest::Previous,
                "JumpTo" => {
                    let Some(value) = values.first() else {
                        return Err(mlua::Error::RuntimeError(
                            "invalid argument #1 to 'JumpTo' (Instance expected, got no value)"
                                .to_owned(),
                        ));
                    };
                    let Value::UserData(userdata) = value else {
                        return Err(mlua::Error::RuntimeError(format!(
                            "invalid argument #1 to 'JumpTo' (Instance expected, got {})",
                            value.type_name()
                        )));
                    };
                    let data = userdata.borrow::<InstanceData>()?;
                    PageRequest::JumpTo(data.instance.referent())
                }
                _ => {
                    let index = number_argument(values, 0, member)? as i64;
                    PageRequest::JumpToIndex(index)
                }
            };
            let change = provider
                .navigate_page_layout(referent, &order, request)
                .map_err(mlua::Error::RuntimeError)?;
            let changed = !change.entered.is_empty() || !change.left.is_empty();
            for page in change.left {
                fire_page_event(lua, host, referent, "PageLeave", page)?;
            }
            for page in change.entered {
                fire_page_event(lua, host, referent, "PageEnter", page)?;
            }
            // A request that leaves the layout on the page it already shows
            // starts no transition, so `Stopped` does not fire for it.
            if changed && let Some(page) = change.current {
                fire_page_event(lua, host, referent, "Stopped", page)?;
            }
            Ok(())
        }
        other => Err(mlua::Error::RuntimeError(format!(
            "{other} is not a UIPageLayout method"
        ))),
    }
}

/// The page order a navigation uses: the engine order, or the custom
/// comparator's order when `SortOrder` is `Custom` and one is installed.
fn custom_page_order(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    layout: &rbx_dom::Instance,
    state: &PageLayoutState,
) -> mlua::Result<Vec<Ref>> {
    let custom = matches!(
        layout.get_property("SortOrder"),
        Some(rbx_variant::Variant::Enum(rbx_variant::EnumValue(1)))
    );
    if !custom {
        return Ok(Vec::new());
    }
    let comparator = host
        .borrow()
        .page_sort_functions
        .get(&layout.referent())
        .cloned();
    let Some(comparator) = comparator else {
        return Ok(Vec::new());
    };
    match sort_pages_with(lua, host, &comparator, &state.pages)? {
        Some(order) => Ok(order),
        None => Ok(Vec::new()),
    }
}

/// Sorts pages with a script comparator, returning `None` when a page
/// instance disappeared mid-call.
fn sort_pages_with(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    comparator: &Function,
    pages: &[Ref],
) -> mlua::Result<Option<Vec<Ref>>> {
    let mut values = Vec::with_capacity(pages.len());
    for referent in pages {
        let instance = host.borrow().instance(*referent);
        let Some(instance) = instance else {
            return Ok(None);
        };
        values.push((
            *referent,
            instance_api::instance_value(lua, host, &instance)?,
        ));
    }
    let mut index = 1;
    while index < values.len() {
        let mut position = index;
        while position > 0 {
            let before = comparator
                .call::<bool>((values[position].1.clone(), values[position - 1].1.clone()))?;
            if !before {
                break;
            }
            values.swap(position, position - 1);
            position -= 1;
        }
        index += 1;
    }
    Ok(Some(
        values.into_iter().map(|(referent, _)| referent).collect(),
    ))
}

/// Fires one `UIPageLayout` event with the page as its argument.
fn fire_page_event(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    layout: Ref,
    name: &str,
    page: Ref,
) -> mlua::Result<()> {
    let instance = host.borrow().instance(page);
    let Some(instance) = instance else {
        return Ok(());
    };
    let value = instance_api::instance_value(lua, host, &instance)?;
    signal_api::fire_named(lua, host, layout, name, vec![Value::UserData(value)])
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))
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
