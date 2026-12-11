//! The `CoreGui` script surface: `GuiService` and `StarterGui` members.
//!
//! The methods delegate to the [`crate::CoreGuiService`] registry installed by
//! the native core UI host. They never touch the core UI's instance tree, so a
//! place script observes only the documented public surface.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, MultiValue, Table, Value, Variadic};
use rbx_math::{Rect, Vector2};

use crate::coregui_api::{CoreGuiService, CoreGuiType, CoreNotification};
use crate::enum_api::EnumItemData;
use crate::error::ScriptError;
use crate::host::HostState;
use crate::instance_api::InstanceData;

/// The default notification lifetime when the table omits `Duration`.
const DEFAULT_NOTIFICATION_DURATION: f32 = 5.0;
/// The shortest accepted notification lifetime.
const MIN_NOTIFICATION_DURATION: f32 = 1.0;
/// The longest accepted notification lifetime.
const MAX_NOTIFICATION_DURATION: f32 = 10.0;

/// The `GuiService` and `StarterGui` methods answered by the core GUI host.
pub(crate) fn member_function(
    lua: &Lua,
    _host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    key: &str,
) -> Option<Function> {
    let class = instance.class_name();
    match (class.as_str(), key) {
        ("GuiService", "GetGuiInset") => {
            let lua = lua.clone();
            lua.create_function(
                move |lua, args: Variadic<Value>| -> mlua::Result<MultiValue> {
                    let (this, _) = self_args(args, "GetGuiInset")?;
                    let host = instance_host(&this, "GuiService")?;
                    let inset = gui_inset(&host);
                    let top_left = crate::datatypes::create_userdata(lua, inset)?;
                    let bottom_right = crate::datatypes::create_userdata(lua, Vector2::ZERO)?;
                    Ok(MultiValue::from_vec(vec![
                        Value::UserData(top_left),
                        Value::UserData(bottom_right),
                    ]))
                },
            )
            .ok()
        }
        ("GuiService", "SetTopbarInset") => lua
            .create_function(move |_, args: Variadic<Value>| -> mlua::Result<()> {
                let (this, args) = self_args(args, "SetTopbarInset")?;
                let host = instance_host(&this, "GuiService")?;
                if !host.borrow().is_core_script_current() {
                    return Err(mlua::Error::RuntimeError(
                        "GuiService:SetTopbarInset is restricted to core scripts".to_owned(),
                    ));
                }
                let provider = provider_of(&host)?;
                let value = args
                    .first()
                    .ok_or_else(|| invalid_argument("SetTopbarInset", 1, "Rect"))?;
                let inset = crate::datatypes::userdata::<Rect>(value, "Rect")?;
                provider.set_topbar_inset(inset);
                Ok(())
            })
            .ok(),
        ("GuiService", "SetMenuIsOpen") => lua
            .create_function(move |_, args: Variadic<Value>| -> mlua::Result<()> {
                let (this, args) = self_args(args, "SetMenuIsOpen")?;
                let host = instance_host(&this, "GuiService")?;
                let provider = provider_of(&host)?;
                let open = match args.first() {
                    Some(Value::Boolean(value)) => *value,
                    _ => return Err(invalid_argument("SetMenuIsOpen", 1, "boolean")),
                };
                let menu = match args.get(1) {
                    Some(Value::String(text)) => Some(
                        text.to_str()
                            .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?
                            .to_string(),
                    ),
                    Some(Value::Nil) | None => None,
                    _ => return Err(invalid_argument("SetMenuIsOpen", 2, "string")),
                };
                provider.set_menu_is_open(open, menu);
                Ok(())
            })
            .ok(),
        ("StarterGui", "SetCoreGuiEnabled") => lua
            .create_function(move |_, args: Variadic<Value>| -> mlua::Result<()> {
                let (this, args) = self_args(args, "SetCoreGuiEnabled")?;
                let host = instance_host(&this, "StarterGui")?;
                let kind = core_gui_type_arg(&args, 0, "SetCoreGuiEnabled")?;
                let enabled = match args.get(1) {
                    Some(Value::Boolean(value)) => *value,
                    _ => return Err(invalid_argument("SetCoreGuiEnabled", 2, "boolean")),
                };
                provider_of(&host)?.set_enabled(kind, enabled);
                Ok(())
            })
            .ok(),
        ("StarterGui", "GetCoreGuiEnabled") => lua
            .create_function(move |_, args: Variadic<Value>| -> mlua::Result<bool> {
                let (this, args) = self_args(args, "GetCoreGuiEnabled")?;
                let host = instance_host(&this, "StarterGui")?;
                let kind = core_gui_type_arg(&args, 0, "GetCoreGuiEnabled")?;
                Ok(provider_of(&host)?.enabled(kind))
            })
            .ok(),
        ("StarterGui", "SetCore") => lua
            .create_function(move |_, args: Variadic<Value>| -> mlua::Result<()> {
                let (this, args) = self_args(args, "SetCore")?;
                let host = instance_host(&this, "StarterGui")?;
                let name = string_arg(&args, 0, "SetCore")?;
                let provider = provider_of(&host)?;
                match name.as_str() {
                    "SendNotification" => {
                        let Value::Table(table) = args
                            .get(1)
                            .ok_or_else(|| invalid_argument("SetCore", 2, "table"))?
                        else {
                            return Err(invalid_argument("SendNotification", 2, "table"));
                        };
                        provider.send_notification(notification_from_table(table)?);
                        Ok(())
                    }
                    other => Err(mlua::Error::RuntimeError(format!(
                        "SetCore: {other} is not a supported core feature"
                    ))),
                }
            })
            .ok(),
        ("StarterGui", "GetCore") => lua
            .create_function(move |lua, args: Variadic<Value>| -> mlua::Result<Value> {
                let (this, args) = self_args(args, "GetCore")?;
                let host = instance_host(&this, "StarterGui")?;
                let name = string_arg(&args, 0, "GetCore")?;
                let provider = provider_of(&host)?;
                match name.as_str() {
                    "Version" => Ok(Value::String(lua.create_string(provider.core_version())?)),
                    "Notification" => match provider.take_notification() {
                        Some(note) => Ok(Value::Table(notification_table(lua, &note)?)),
                        None => Ok(Value::Nil),
                    },
                    other => Err(mlua::Error::RuntimeError(format!(
                        "GetCore: {other} is not a supported core feature"
                    ))),
                }
            })
            .ok(),
        _ => None,
    }
}

/// Reads the host-owned `GuiService` properties.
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
        "TopbarInset" => {
            let inset = host
                .borrow()
                .core_gui
                .as_ref()
                .map_or(Rect::default(), |provider| provider.topbar_inset());
            let value = crate::datatypes::create_userdata(lua, inset)?;
            Ok(Some(Value::UserData(value)))
        }
        "MenuIsOpen" => Ok(Some(Value::Boolean(
            host.borrow()
                .core_gui
                .as_ref()
                .is_some_and(|provider| provider.menu_is_open()),
        ))),
        _ => Ok(None),
    }
}

/// Rejects writes to the read-only core GUI properties.
pub(crate) fn write_member(instance: &rbx_dom::Instance, name: &str) -> Result<bool, ScriptError> {
    if instance.class_name() != "GuiService" {
        return Ok(false);
    }
    if matches!(name, "TopbarInset" | "MenuIsOpen") {
        return Err(ScriptError::ReadOnlyProperty(name.to_owned()));
    }
    Ok(false)
}

/// The top-left `GuiService:GetGuiInset()` vector.
///
/// A context without an installed core UI reports zero, matching the
/// `GuiService` method. The camera projection methods use the same value so a
/// screen-space camera call agrees with GUI coordinates.
pub(crate) fn gui_inset(host: &Rc<RefCell<HostState>>) -> Vector2 {
    let top = host
        .borrow()
        .core_gui
        .as_ref()
        .map_or(0.0, |provider| provider.topbar_inset().height().max(0.0));
    Vector2::new(0.0, top)
}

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

fn instance_host(this: &AnyUserData, class: &'static str) -> mlua::Result<Rc<RefCell<HostState>>> {
    let data = this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError(format!("expected {class}")))?;
    if data.instance.class_name() != class {
        return Err(mlua::Error::RuntimeError(format!("expected {class}")));
    }
    Ok(Rc::clone(&data.host))
}

fn provider_of(host: &Rc<RefCell<HostState>>) -> mlua::Result<Rc<dyn CoreGuiService>> {
    host.borrow().core_gui.clone().ok_or_else(|| {
        mlua::Error::RuntimeError("CoreGui is only available on the client".to_owned())
    })
}

fn core_gui_type_arg(
    args: &[Value],
    index: usize,
    member: &'static str,
) -> mlua::Result<CoreGuiType> {
    let Some(Value::UserData(userdata)) = args.get(index) else {
        return Err(invalid_argument(member, index + 2, "Enum.CoreGuiType"));
    };
    let item = userdata
        .borrow::<EnumItemData>()
        .map_err(|_| invalid_argument(member, index + 2, "Enum.CoreGuiType"))?;
    if item.enum_name != "CoreGuiType" {
        return Err(invalid_argument(member, index + 2, "Enum.CoreGuiType"));
    }
    CoreGuiType::from_value(item.value)
        .ok_or_else(|| invalid_argument(member, index + 2, "Enum.CoreGuiType"))
}

fn string_arg(args: &[Value], index: usize, member: &'static str) -> mlua::Result<String> {
    match args.get(index) {
        Some(Value::String(text)) => Ok(text
            .to_str()
            .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?
            .to_string()),
        _ => Err(invalid_argument(member, index + 2, "string")),
    }
}

fn invalid_argument(member: &'static str, position: usize, expected: &'static str) -> mlua::Error {
    mlua::Error::from(ScriptError::InvalidArgument {
        member,
        position,
        expected,
    })
}

fn notification_from_table(table: &Table) -> mlua::Result<CoreNotification> {
    let title = table_string(table, "Title")?.unwrap_or_default();
    let text = table_string(table, "Text")?.unwrap_or_default();
    let icon = table_string(table, "Icon")?;
    let duration = match table.get::<Value>("Duration")? {
        Value::Number(value) => value as f32,
        Value::Integer(value) => value as f32,
        Value::Nil => DEFAULT_NOTIFICATION_DURATION,
        _ => return Err(invalid_argument("SendNotification", 2, "a Duration number")),
    };
    Ok(CoreNotification {
        title,
        text,
        icon,
        duration: duration.clamp(MIN_NOTIFICATION_DURATION, MAX_NOTIFICATION_DURATION),
    })
}

fn table_string(table: &Table, key: &str) -> mlua::Result<Option<String>> {
    match table.get::<Value>(key)? {
        Value::String(text) => Ok(Some(
            text.to_str()
                .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?
                .to_string(),
        )),
        Value::Nil => Ok(None),
        _ => Err(invalid_argument("SendNotification", 2, "string fields")),
    }
}

fn notification_table(lua: &Lua, note: &CoreNotification) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    table.set("Title", note.title.clone())?;
    table.set("Text", note.text.clone())?;
    if let Some(icon) = &note.icon {
        table.set("Icon", icon.clone())?;
    }
    table.set("Duration", f64::from(note.duration))?;
    Ok(table)
}
