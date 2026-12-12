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
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    key: &str,
) -> Option<Function> {
    let class = instance.class_name();
    if matches!(key, "TweenPositionInternal" | "TweenSizeInternal") {
        let is_gui_object = crate::host::is_a(host.borrow().metadata.as_ref(), class, "GuiObject");
        if !is_gui_object {
            return None;
        }
        let property = if key == "TweenPositionInternal" {
            "Position"
        } else {
            "Size"
        };
        let instance = instance.clone();
        return lua
            .create_function(move |lua, args: Variadic<Value>| {
                let (this, values) = self_args(args, property)?;
                let data = this
                    .borrow::<InstanceData>()
                    .map_err(|_| mlua::Error::RuntimeError("expected a GuiObject".to_owned()))?;
                let state = Rc::clone(&data.host);
                let Some(value) = values.first() else {
                    return Err(invalid_argument(property, 2, "UDim2"));
                };
                let variant = crate::convert::lua_to_variant(
                    lua,
                    &state,
                    value,
                    Some(rbx_variant::VariantType::UDim2),
                )
                .map_err(mlua::Error::from)?;
                let _ = &instance;
                instance
                    .load_property(property, variant)
                    .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
                if let Some(Value::Function(callback)) = values.get(5) {
                    callback.call::<()>(())?;
                }
                Ok(())
            })
            .ok();
    }
    match (class, key) {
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
            .create_function(move |lua, args: Variadic<Value>| -> mlua::Result<()> {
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
                let was_open = provider.menu_is_open();
                provider.set_menu_is_open(open, menu);
                if was_open != open {
                    let event = if open { "MenuOpened" } else { "MenuClosed" };
                    fire_gui_event(lua, &host, &this, event, Vec::new())?;
                }
                Ok(())
            })
            .ok(),
        ("GuiService", "IsTenFootInterface") => lua
            .create_function(move |_, _args: MultiValue| -> mlua::Result<bool> { Ok(false) })
            .ok(),
        ("GuiService", "GetScreenResolution") => lua
            .create_function(move |lua, args: Variadic<Value>| -> mlua::Result<Value> {
                let (this, _) = self_args(args, "GetScreenResolution")?;
                let host = instance_host(&this, "GuiService")?;
                let size = screen_size(&host);
                Ok(Value::UserData(crate::datatypes::create_userdata(
                    lua, size,
                )?))
            })
            .ok(),
        ("GuiService", "GetRawScreenScale") => lua
            .create_function(move |_, args: Variadic<Value>| -> mlua::Result<f64> {
                let (this, _) = self_args(args, "GetRawScreenScale")?;
                let _ = instance_host(&this, "GuiService")?;
                Ok(1.0)
            })
            .ok(),
        ("GuiService", "GetResolutionScale") => lua
            .create_function(move |_, args: Variadic<Value>| -> mlua::Result<f64> {
                let (this, _) = self_args(args, "GetResolutionScale")?;
                let _ = instance_host(&this, "GuiService")?;
                Ok(1.0)
            })
            .ok(),
        ("GuiService", "ToggleFullscreen") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, _args: Variadic<Value>| {
                crate::settings::toggle_fullscreen(lua, &host).map_err(mlua::Error::from)
            })
            .ok()
        }
        ("GuiService", "AddSpecialKey")
        | ("GuiService", "RemoveSpecialKey")
        | ("GuiService", "AddKey")
        | ("GuiService", "RemoveKey")
        | ("GuiService", "AddSelectionParent")
        | ("GuiService", "AddSelectionTuple")
        | ("GuiService", "RemoveSelectionGroup")
        | ("GuiService", "Select")
        | ("GuiService", "BroadcastNotification")
        | ("GuiService", "DismissNotification")
        | ("GuiService", "SetGameplayPausedNotificationEnabled")
        | ("GuiService", "ClearError")
        | ("GuiService", "SetPurchasePromptIsShown")
        | ("GuiService", "SetSafeZoneOffsets")
        | ("GuiService", "SetHardwareSafeAreaInsets")
        | ("GuiService", "SetGlobalGuiInset") => lua
            .create_function(move |_, _args: Variadic<Value>| Ok(()))
            .ok(),
        ("GuiService", "GetNotificationTypeList") => lua
            .create_function(move |lua, _args: Variadic<Value>| {
                Ok(Value::Table(lua.create_table()?))
            })
            .ok(),
        ("GuiService", "GetBrickCount") => lua
            .create_function(move |_, _args: Variadic<Value>| Ok(0i64))
            .ok(),
        ("GuiService", "GetErrorMessage") => lua
            .create_function(move |lua, _args: Variadic<Value>| {
                Ok(Value::String(lua.create_string("")?))
            })
            .ok(),
        ("GuiService", "GetErrorCode") => lua
            .create_function(move |_, _args: Variadic<Value>| Ok(0i64))
            .ok(),
        ("GuiService", "GetHardwareSafeViewport") => lua
            .create_function(move |lua, args: Variadic<Value>| -> mlua::Result<Value> {
                let (this, _) = self_args(args, "GetHardwareSafeViewport")?;
                let host = instance_host(&this, "GuiService")?;
                let size = screen_size(&host);
                Ok(Value::UserData(crate::datatypes::create_userdata(
                    lua, size,
                )?))
            })
            .ok(),
        ("GuiService", "GetSafeZoneOffsets") => lua
            .create_function(move |lua, args: Variadic<Value>| -> mlua::Result<Value> {
                let (this, _) = self_args(args, "GetSafeZoneOffsets")?;
                let _ = instance_host(&this, "GuiService")?;
                // The documented shape is a dictionary of pixel insets, not a
                // `Rect`; Foundation reads `safeZone.bottom` directly.
                let offsets = lua.create_table()?;
                for key in ["left", "top", "right", "bottom"] {
                    offsets.set(key, 0.0)?;
                }
                Ok(Value::Table(offsets))
            })
            .ok(),
        ("GuiService", "GetInsetArea") => lua
            .create_function(move |lua, args: Variadic<Value>| -> mlua::Result<Value> {
                let (this, _) = self_args(args, "GetInsetArea")?;
                let _ = instance_host(&this, "GuiService")?;
                Ok(Value::UserData(crate::datatypes::create_userdata(
                    lua,
                    Rect::default(),
                )?))
            })
            .ok(),
        ("GuiService", "GetGameplayPausedNotificationEnabled") => lua
            .create_function(move |_, args: Variadic<Value>| -> mlua::Result<bool> {
                let (this, _) = self_args(args, "GetGameplayPausedNotificationEnabled")?;
                let _ = instance_host(&this, "GuiService")?;
                Ok(false)
            })
            .ok(),
        ("GuiService", "IsMemoryTrackerEnabled") => lua
            .create_function(move |_, args: Variadic<Value>| -> mlua::Result<bool> {
                let (this, _) = self_args(args, "IsMemoryTrackerEnabled")?;
                let _ = instance_host(&this, "GuiService")?;
                Ok(false)
            })
            .ok(),
        ("GuiService", "GetInspectMenuEnabled") => lua
            .create_function(move |_, args: Variadic<Value>| -> mlua::Result<bool> {
                let (this, _) = self_args(args, "GetInspectMenuEnabled")?;
                let host = instance_host(&this, "GuiService")?;
                Ok(provider_of(&host)?.inspect_menu_enabled())
            })
            .ok(),
        ("GuiService", "SetInspectMenuEnabled") => lua
            .create_function(move |lua, args: Variadic<Value>| -> mlua::Result<()> {
                let (this, args) = self_args(args, "SetInspectMenuEnabled")?;
                let host = instance_host(&this, "GuiService")?;
                let enabled = match args.first() {
                    Some(Value::Boolean(value)) => *value,
                    _ => return Err(invalid_argument("SetInspectMenuEnabled", 1, "boolean")),
                };
                let provider = provider_of(&host)?;
                let previous = provider.inspect_menu_enabled();
                provider.set_inspect_menu_enabled(enabled);
                if previous != enabled {
                    fire_gui_event(
                        lua,
                        &host,
                        &this,
                        "InspectMenuEnabledChangedSignal",
                        vec![Value::Boolean(enabled)],
                    )?;
                }
                Ok(())
            })
            .ok(),
        ("GuiService", "SetEmotesMenuOpen") => lua
            .create_function(move |lua, args: Variadic<Value>| -> mlua::Result<()> {
                let (this, args) = self_args(args, "SetEmotesMenuOpen")?;
                let host = instance_host(&this, "GuiService")?;
                let open = match args.first() {
                    Some(Value::Boolean(value)) => *value,
                    _ => return Err(invalid_argument("SetEmotesMenuOpen", 1, "boolean")),
                };
                let provider = provider_of(&host)?;
                let previous = provider.emotes_menu_open();
                provider.set_emotes_menu_open(open);
                if previous != open {
                    fire_gui_event(
                        lua,
                        &host,
                        &this,
                        "EmotesMenuOpenChanged",
                        vec![Value::Boolean(open)],
                    )?;
                }
                Ok(())
            })
            .ok(),
        ("GuiService", "CloseInspectMenu") => lua
            .create_function(move |lua, args: Variadic<Value>| -> mlua::Result<()> {
                let (this, _) = self_args(args, "CloseInspectMenu")?;
                let host = instance_host(&this, "GuiService")?;
                fire_gui_event(lua, &host, &this, "CloseInspectMenuRequest", Vec::new())
            })
            .ok(),
        ("GuiService", "InspectPlayerFromUserId") => lua
            .create_function(move |lua, args: Variadic<Value>| -> mlua::Result<()> {
                let (this, args) = self_args(args, "InspectPlayerFromUserId")?;
                let host = instance_host(&this, "GuiService")?;
                let user_id = match args.first() {
                    Some(Value::Number(value)) => *value as i64,
                    Some(Value::Integer(value)) => *value,
                    _ => return Err(invalid_argument("InspectPlayerFromUserId", 1, "number")),
                };
                inspect_from_user_id(lua, &host, &this, user_id, None)
            })
            .ok(),
        ("GuiService", "InspectPlayerFromUserIdWithCtx") => lua
            .create_function(move |lua, args: Variadic<Value>| -> mlua::Result<()> {
                let (this, args) = self_args(args, "InspectPlayerFromUserIdWithCtx")?;
                let host = instance_host(&this, "GuiService")?;
                let user_id = match args.first() {
                    Some(Value::Number(value)) => *value as i64,
                    Some(Value::Integer(value)) => *value,
                    _ => {
                        return Err(invalid_argument(
                            "InspectPlayerFromUserIdWithCtx",
                            1,
                            "number",
                        ));
                    }
                };
                let ctx = match args.get(1) {
                    Some(Value::String(text)) => Some(text.to_str()?.to_string()),
                    Some(Value::Nil) | None => None,
                    _ => {
                        return Err(invalid_argument(
                            "InspectPlayerFromUserIdWithCtx",
                            2,
                            "string",
                        ));
                    }
                };
                inspect_from_user_id(lua, &host, &this, user_id, ctx)
            })
            .ok(),
        ("GuiService", "InspectPlayerFromHumanoidDescription") => lua
            .create_function(move |lua, args: Variadic<Value>| -> mlua::Result<()> {
                let (this, args) = self_args(args, "InspectPlayerFromHumanoidDescription")?;
                let host = instance_host(&this, "GuiService")?;
                let description = args.first().cloned().ok_or_else(|| {
                    invalid_argument(
                        "InspectPlayerFromHumanoidDescription",
                        1,
                        "HumanoidDescription",
                    )
                })?;
                let name = match args.get(1) {
                    Some(Value::String(text)) => Value::String(lua.create_string(text.as_bytes())?),
                    Some(Value::Nil) | None => Value::Nil,
                    _ => {
                        return Err(invalid_argument(
                            "InspectPlayerFromHumanoidDescription",
                            2,
                            "string",
                        ));
                    }
                };
                if !provider_of(&host)?.inspect_menu_enabled() {
                    return Ok(());
                }
                fire_gui_event(
                    lua,
                    &host,
                    &this,
                    "InspectPlayerFromHumanoidDescriptionRequest",
                    vec![description, name],
                )
            })
            .ok(),
        ("GuiService", "GetEmotesMenuOpen") => lua
            .create_function(move |_, args: Variadic<Value>| -> mlua::Result<bool> {
                let (this, _) = self_args(args, "GetEmotesMenuOpen")?;
                let host = instance_host(&this, "GuiService")?;
                Ok(provider_of(&host)?.emotes_menu_open())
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
                // A running core UI registers its own SetCore handlers (the
                // Roblox NotificationScript2 registers "SendNotification",
                // ExpChat registers "ChatMakeSystemMessage" and so on). Those
                // handlers own the visible surface; the native queue below is
                // only the fallback chrome when no handler is installed.
                let callback = host.borrow().set_core_callbacks.get(&name).cloned();
                if let Some(callback) = callback {
                    let values: Vec<Value> = args.iter().skip(1).cloned().collect();
                    callback.call::<()>(MultiValue::from_vec(values))?;
                    return Ok(());
                }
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
                    other => {
                        let callback = host.borrow().set_core_callbacks.get(other).cloned();
                        if let Some(callback) = callback {
                            let values: Vec<Value> = args.iter().skip(1).cloned().collect();
                            callback.call::<()>(MultiValue::from_vec(values))?;
                            return Ok(());
                        }
                        Err(mlua::Error::RuntimeError(format!(
                            "SetCore: {other} is not a supported core feature"
                        )))
                    }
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
                    other => {
                        let callback = host.borrow().get_core_callbacks.get(other).cloned();
                        match callback {
                            Some(callback) => Ok(callback.call::<Value>(())?),
                            None => Err(mlua::Error::RuntimeError(format!(
                                "GetCore: {other} is not a supported core feature"
                            ))),
                        }
                    }
                }
            })
            .ok(),
        _ => None,
    }
}

/// Fires one reflected `GuiService` event on `this`.
fn fire_gui_event(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    name: &str,
    args: Vec<Value>,
) -> mlua::Result<()> {
    let referent = this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError("expected GuiService".to_owned()))?
        .instance
        .referent();
    crate::signal_api::fire_signal(
        lua,
        host,
        crate::signal_api::HostSignal::Named {
            instance: referent,
            name: name.to_owned(),
        },
        args,
    )
    .map_err(mlua::Error::from)
}

/// Fires `InspectPlayerFromUserIdWithCtxRequest` when the menu is enabled.
fn inspect_from_user_id(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    user_id: i64,
    ctx: Option<String>,
) -> mlua::Result<()> {
    if !provider_of(host)?.inspect_menu_enabled() {
        return Ok(());
    }
    // The in-experience analytics reporter requires a string event context;
    // the deprecated no-context form therefore supplies an empty one.
    let context = Value::String(lua.create_string(ctx.as_deref().unwrap_or(""))?);
    fire_gui_event(
        lua,
        host,
        this,
        "InspectPlayerFromUserIdWithCtxRequest",
        vec![Value::Integer(user_id), context],
    )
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

/// The client viewport reported to core scripts.
fn screen_size(host: &Rc<RefCell<HostState>>) -> Vector2 {
    let state = host.borrow();
    let Some(workspace) = &state.workspace else {
        return Vector2::new(1280.0, 720.0);
    };
    let Some(camera) = workspace
        .find_first_child_of_class("Camera")
        .or_else(|| workspace.find_first_child("Camera", true))
    else {
        return Vector2::new(1280.0, 720.0);
    };
    match camera.get_property("ViewportSize") {
        Some(rbx_variant::Variant::Vector2(size)) => size,
        _ => Vector2::new(1280.0, 720.0),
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
