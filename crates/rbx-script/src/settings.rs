//! The `UserSettings()`, `settings()` and `UserGameSettings` script surface.
//!
//! CoreScripts reach the persisted client settings in two ways:
//!
//! - `UserSettings():GetService("UserGameSettings")` (and the legacy
//!   `UserSettings().GameSettings`) return the `UserGameSettings` object whose
//!   properties are the persisted values;
//! - `settings()` exposes the engine-side tables, notably `Rendering`, whose
//!   `QualityLevel` drives the renderer.
//!
//! Both resolve to the same [`SettingsStore`] owned by the script context. A
//! write updates the store, persists it through the store's file, and fires
//! the matching property signal, `Changed` and the dedicated change events.
//! Host code (the engine, `GuiService:ToggleFullscreen`) shares the same store
//! and calls [`flush_changes`] after writing so scripts observe the change.
//!
//! The semantics and the file layout are documented in
//! `docs/spec/settings.md`.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{Lua, Table, Value};
use rbx_math::Vector2;
use rbx_services::settings::{
    PROPERTIES, SettingsChange, SettingsProperty, SettingsStore, SettingsValue, SettingsValueKind,
    property,
};

use crate::enum_api::{self, EnumItemData};
use crate::error::{OutputKind, OutputRecord, ScriptError};
use crate::flags::FlagValue;
use crate::host::HostState;
use crate::signal_api::HostSignal;

/// The signal domain used for the settings objects' `RBXScriptSignal`s.
pub(crate) const SETTINGS_SIGNAL_DOMAIN: u16 = 0x7500;

/// The maximum quality level `settings().Rendering:GetMaxQualityLevel`
/// reports. The highest selectable level is one less.
const MAX_QUALITY_LEVEL: i64 = 22;

/// The objects owned by one script context for the settings surface.
pub(crate) struct SettingsBinding {
    /// The mutable values shared with the engine.
    pub(crate) store: Rc<RefCell<SettingsStore>>,
}

/// Installs the `settings` and `UserSettings` globals for this context.
pub(crate) fn install_globals(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let store = Rc::clone(&host.borrow().settings_store);
    let game_settings = build_game_settings(lua, host, &store)?;
    let rendering = build_rendering(lua, host, &store)?;
    let settings = build_settings_object(lua, host, &game_settings, &rendering)?;
    let user_settings = build_user_settings_object(lua, host, &game_settings)?;
    let globals = lua.globals();
    globals.set(
        "settings",
        lua.create_function(move |_, ()| Ok(settings.clone()))?,
    )?;
    globals.set(
        "UserSettings",
        lua.create_function(move |_, ()| Ok(user_settings.clone()))?,
    )?;
    install_service_members(lua, host, &store)?;
    host.borrow_mut().settings_binding = Some(SettingsBinding { store });
    Ok(())
}

/// Registers the `UserGameSettings` service's member functions.
///
/// `game:GetService("UserGameSettings")` is an ordinary reflected instance,
/// separate from the table `settings()` returns, so it needs its own method
/// entries. Each answers from the same [`SettingsStore`] and fires the same
/// signals, following `docs/spec/settings.md` §3.1.
fn install_service_members(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    store: &Rc<RefCell<SettingsStore>>,
) -> Result<(), ScriptError> {
    let mut methods: Vec<(&'static str, mlua::Function)> = Vec::new();

    let invert_value = {
        let store = Rc::clone(store);
        lua.create_function(move |_, _this: mlua::AnyUserData| {
            let inverted = store.borrow().get_bool("CameraYInverted").unwrap_or(false);
            Ok(if inverted { -1i64 } else { 1i64 })
        })?
    };
    methods.push(("GetCameraYInvertValue", invert_value));

    for (member, property) in [
        ("SetCameraYInvertVisible", "IsUsingCameraYInverted"),
        (
            "SetGamepadCameraSensitivityVisible",
            "IsUsingGamepadCameraSensitivity",
        ),
    ] {
        let host = Rc::clone(host);
        let store = Rc::clone(store);
        let function = lua.create_function(move |lua, _this: mlua::AnyUserData| {
            set_store_value(
                lua,
                &host,
                &store,
                property,
                SettingsValue::Bool(true),
            )
        })?;
        methods.push((member, function));
    }

    let fullscreen = {
        let store = Rc::clone(store);
        lua.create_function(move |_, _this: mlua::AnyUserData| {
            Ok(store.borrow().get_bool("Fullscreen").unwrap_or(false))
        })?
    };
    methods.push(("InFullScreen", fullscreen));
    let studio_mode = lua.create_function(|_, _this: mlua::AnyUserData| Ok(false))?;
    methods.push(("InStudioMode", studio_mode));
    let framerate_cap = lua.create_function(|_, _this: mlua::AnyUserData| Ok(60i64))?;
    methods.push(("GetDefaultFramerateCap", framerate_cap));
    let onboarding = lua.create_function(|_, _this: mlua::AnyUserData| Ok(false))?;
    methods.push(("GetOnboardingCompleted", onboarding));
    let set_onboarding =
        lua.create_function(|_, (_this, _id, _value): (mlua::AnyUserData, String, bool)| Ok(()))?;
    methods.push(("SetOnboardingCompleted", set_onboarding));

    let mut state = host.borrow_mut();
    for (name, function) in methods {
        state
            .functions
            .service_methods
            .insert(("UserGameSettings".to_owned(), name.to_owned()), function);
    }
    Ok(())
}

/// Fires every change the store recorded since the previous flush.
pub(crate) fn flush_changes(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let changes = {
        let state = host.borrow();
        let Some(binding) = &state.settings_binding else {
            return Ok(());
        };
        binding.store.borrow_mut().take_changes()
    };
    for change in changes {
        fire_change(lua, host, &change)?;
    }
    Ok(())
}

/// Writes one value from host code and fires the resulting signals.
pub(crate) fn set_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    name: &str,
    value: SettingsValue,
) -> Result<(), ScriptError> {
    let store = Rc::clone(&host.borrow().settings_store);
    store
        .borrow_mut()
        .set(name, value)
        .map_err(|error| ScriptError::UnsupportedValue(error.to_string()))?;
    flush_changes(lua, host)
}

/// Flips `Fullscreen`, which is what `GuiService:ToggleFullscreen` is
/// observable as.
pub(crate) fn toggle_fullscreen(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
) -> Result<(), ScriptError> {
    let current = host
        .borrow()
        .settings_store
        .borrow()
        .get_bool("Fullscreen")
        .unwrap_or(false);
    set_value(lua, host, "Fullscreen", SettingsValue::Bool(!current))
}

/// Returns the cached `RBXScriptSignal` for one host-owned settings event.
fn signal(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    id: u64,
    name: &str,
) -> Result<Value, ScriptError> {
    let signal = HostSignal::Object {
        domain: SETTINGS_SIGNAL_DOMAIN,
        id,
        name: name.to_owned(),
    };
    let value = crate::signal_api::signal_value(lua, host, signal)?;
    Ok(Value::UserData(value))
}

fn property_signal_name(name: &str) -> String {
    format!("property:{name}")
}

/// Fires the property, `Changed` and dedicated events for one change.
fn fire_change(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    change: &SettingsChange,
) -> Result<(), ScriptError> {
    crate::signal_api::fire_signal(
        lua,
        host,
        HostSignal::Object {
            domain: SETTINGS_SIGNAL_DOMAIN,
            id: 1,
            name: property_signal_name(&change.name),
        },
        Vec::new(),
    )?;
    if change.name == "Rendering.QualityLevel" {
        crate::signal_api::fire_signal(
            lua,
            host,
            HostSignal::Object {
                domain: SETTINGS_SIGNAL_DOMAIN,
                id: 2,
                name: "Rendering.Changed".to_owned(),
            },
            vec![Value::String(lua.create_string("QualityLevel")?)],
        )?;
        return Ok(());
    }
    crate::signal_api::fire_signal(
        lua,
        host,
        HostSignal::Object {
            domain: SETTINGS_SIGNAL_DOMAIN,
            id: 2,
            name: "Changed".to_owned(),
        },
        vec![Value::String(lua.create_string(&change.name)?)],
    )?;
    let (id, signal_name, value) = match change.name.as_str() {
        "Fullscreen" => (
            3,
            "FullscreenChanged",
            Value::Boolean(change.value.as_bool().unwrap_or(false)),
        ),
        "PerformanceStatsVisible" => (
            4,
            "PerformanceStatsVisibleChanged",
            Value::Boolean(change.value.as_bool().unwrap_or(false)),
        ),
        _ => return Ok(()),
    };
    crate::signal_api::fire_signal(
        lua,
        host,
        HostSignal::Object {
            domain: SETTINGS_SIGNAL_DOMAIN,
            id,
            name: signal_name.to_owned(),
        },
        vec![value],
    )
}

/// Builds the `UserGameSettings` table shared by both settings objects.
fn build_game_settings(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    store: &Rc<RefCell<SettingsStore>>,
) -> Result<Table, ScriptError> {
    let table = lua.create_table()?;
    let index_host = Rc::clone(host);
    let index_store = Rc::clone(store);
    let index = lua.create_function(
        move |lua, (_this, key): (Table, Value)| -> mlua::Result<Value> {
            let key = match key {
                Value::String(text) => text
                    .to_str()
                    .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?
                    .to_string(),
                _ => return Ok(Value::Nil),
            };
            match key.as_str() {
                "Name" => return Ok(Value::String(lua.create_string("GameSettings")?)),
                "ClassName" => {
                    return Ok(Value::String(lua.create_string("UserGameSettings")?));
                }
                "Parent" => return Ok(Value::Nil),
                "Changed" => {
                    return signal(lua, &index_host, 2, "Changed").map_err(mlua::Error::from);
                }
                "FullscreenChanged" => {
                    return signal(lua, &index_host, 3, "FullscreenChanged")
                        .map_err(mlua::Error::from);
                }
                "PerformanceStatsVisibleChanged" => {
                    return signal(lua, &index_host, 4, "PerformanceStatsVisibleChanged")
                        .map_err(mlua::Error::from);
                }
                "StudioModeChanged" => {
                    return signal(lua, &index_host, 5, "StudioModeChanged")
                        .map_err(mlua::Error::from);
                }
                "VideoRecordingChangeRequest" => {
                    return signal(lua, &index_host, 6, "VideoRecordingChangeRequest")
                        .map_err(mlua::Error::from);
                }
                "GetPropertyChangedSignal" => {
                    let signal_host = Rc::clone(&index_host);
                    return Ok(Value::Function(lua.create_function(
                        move |lua, (_this, name): (Value, String)| {
                            signal(lua, &signal_host, 1, &property_signal_name(&name))
                                .map_err(mlua::Error::from)
                        },
                    )?));
                }
                "GetService" => {
                    return Ok(Value::Function(lua.create_function(
                        |_lua, (this, name): (Value, String)| {
                            if name == "UserGameSettings"
                                || name == "GameSettings"
                                || name == "Rendering"
                            {
                                return Ok(this_value(&this));
                            }
                            Ok(Value::Nil)
                        },
                    )?));
                }
                "GetCameraYInvertValue" => {
                    let value_host = Rc::clone(&index_host);
                    let value_store = Rc::clone(&index_store);
                    return Ok(Value::Function(lua.create_function(
                        move |_, _: Value| {
                            let inverted = value_store
                                .borrow()
                                .get_bool("CameraYInverted")
                                .unwrap_or(false);
                            let _ = &value_host;
                            Ok(if inverted { -1i64 } else { 1i64 })
                        },
                    )?));
                }
                "SetCameraYInvertVisible" => {
                    let call_host = Rc::clone(&index_host);
                    let call_store = Rc::clone(&index_store);
                    return Ok(Value::Function(lua.create_function(
                        move |lua, _: Value| {
                            set_store_value(
                                lua,
                                &call_host,
                                &call_store,
                                "IsUsingCameraYInverted",
                                SettingsValue::Bool(true),
                            )
                        },
                    )?));
                }
                "SetGamepadCameraSensitivityVisible" => {
                    let call_host = Rc::clone(&index_host);
                    let call_store = Rc::clone(&index_store);
                    return Ok(Value::Function(lua.create_function(
                        move |lua, _: Value| {
                            set_store_value(
                                lua,
                                &call_host,
                                &call_store,
                                "IsUsingGamepadCameraSensitivity",
                                SettingsValue::Bool(true),
                            )
                        },
                    )?));
                }
                "InFullScreen" => {
                    let call_store = Rc::clone(&index_store);
                    return Ok(Value::Function(lua.create_function(
                        move |_, _: Value| {
                            Ok(call_store.borrow().get_bool("Fullscreen").unwrap_or(false))
                        },
                    )?));
                }
                "InStudioMode" => {
                    return Ok(Value::Function(
                        lua.create_function(|_, _: Value| Ok(false))?,
                    ));
                }
                "GetDefaultFramerateCap" => {
                    return Ok(Value::Function(
                        lua.create_function(|_, _: Value| Ok(60i64))?,
                    ));
                }
                "GetTutorialState" | "GetOnboardingCompleted" => {
                    return Ok(Value::Function(
                        lua.create_function(|_, _: Value| Ok(false))?,
                    ));
                }
                "SetTutorialState" | "SetOnboardingCompleted" | "ResetOnboardingCompleted" => {
                    return Ok(Value::Function(lua.create_function(|_, _: Value| Ok(()))?));
                }
                _ => {}
            }
            let Some(property) = property(&key) else {
                return Ok(Value::Nil);
            };
            read_property(lua, &index_host, &index_store, property).map_err(mlua::Error::from)
        },
    )?;
    let write_host = Rc::clone(host);
    let write_store = Rc::clone(store);
    let newindex = lua.create_function(
        move |lua, (table, key, value): (Table, Value, Value)| -> mlua::Result<()> {
            let name = match &key {
                Value::String(text) => text
                    .to_str()
                    .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?
                    .to_string(),
                _ => {
                    table.raw_set(key, value)?;
                    return Ok(());
                }
            };
            let Some(property) = property(&name) else {
                table.raw_set(key, value)?;
                return Ok(());
            };
            let value = convert_value(value, property)?;
            write_store
                .borrow_mut()
                .set(property.name, value)
                .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
            flush_changes(lua, &write_host).map_err(mlua::Error::from)
        },
    )?;
    let metatable = lua.create_table()?;
    metatable.set("__index", index)?;
    metatable.set("__newindex", newindex)?;
    metatable.set(
        "__tostring",
        lua.create_function(|_, _: Value| Ok("GameSettings".to_owned()))?,
    )?;
    table.set_metatable(Some(metatable))?;
    Ok(table)
}

fn this_value(value: &Value) -> Value {
    match value {
        Value::Table(table) => Value::Table(table.clone()),
        _ => Value::Nil,
    }
}

/// Writes a value through the framing used by the property methods.
fn set_store_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    store: &Rc<RefCell<SettingsStore>>,
    name: &str,
    value: SettingsValue,
) -> mlua::Result<()> {
    store
        .borrow_mut()
        .set(name, value)
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    flush_changes(lua, host).map_err(mlua::Error::from)
}

fn read_property(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    store: &Rc<RefCell<SettingsStore>>,
    property: &'static SettingsProperty,
) -> Result<Value, ScriptError> {
    let value = store
        .borrow()
        .get(property.name)
        .cloned()
        .unwrap_or_else(|| property.default.clone());
    value_to_lua(lua, host, property, &value)
}

fn value_to_lua(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    property: &SettingsProperty,
    value: &SettingsValue,
) -> Result<Value, ScriptError> {
    Ok(match value {
        SettingsValue::Bool(value) => Value::Boolean(*value),
        SettingsValue::Int(value) => Value::Integer(*value),
        SettingsValue::Float(value) => Value::Number(f64::from(*value)),
        SettingsValue::Token(value) => {
            let enum_name = property.enum_name.ok_or_else(|| {
                ScriptError::UnsupportedValue(format!("{} has no enum type", property.name))
            })?;
            enum_item_value(lua, host, enum_name, *value)?
        }
        SettingsValue::Vector2([x, y]) => Value::UserData(crate::datatypes::create_userdata(
            lua,
            Vector2::new(*x, *y),
        )?),
        SettingsValue::String(value) => Value::String(lua.create_string(value.as_bytes())?),
    })
}

fn enum_item_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    enum_name: &str,
    value: u32,
) -> Result<Value, ScriptError> {
    let item_name = host
        .borrow()
        .metadata
        .enum_items(enum_name)
        .and_then(|items| {
            items
                .iter()
                .find(|(_, item)| *item == value)
                .map(|(name, _)| name.clone())
        });
    match item_name {
        Some(name) => Ok(Value::UserData(enum_api::item_value(
            lua, host, enum_name, &name,
        )?)),
        None => Ok(Value::Integer(i64::from(value))),
    }
}

fn convert_value(value: Value, property: &SettingsProperty) -> mlua::Result<SettingsValue> {
    match property.kind {
        SettingsValueKind::Bool => match value {
            Value::Boolean(value) => Ok(SettingsValue::Bool(value)),
            other => Err(wrong_type(property, "boolean", &other)),
        },
        SettingsValueKind::Int => match number(&value) {
            Some(value) => Ok(SettingsValue::Int(value)),
            None => Err(wrong_type(property, "number", &value)),
        },
        SettingsValueKind::Float => match number_float(&value) {
            Some(value) => Ok(SettingsValue::Float(value)),
            None => Err(wrong_type(property, "number", &value)),
        },
        SettingsValueKind::Token => match &value {
            Value::UserData(userdata) => {
                let item = userdata
                    .borrow::<EnumItemData>()
                    .map_err(|_| wrong_type(property, "EnumItem", &value))?;
                if let Some(expected) = property.enum_name
                    && item.enum_name != expected
                {
                    return Err(mlua::Error::RuntimeError(format!(
                        "{} expects Enum.{expected}, got Enum.{}",
                        property.name, item.enum_name
                    )));
                }
                Ok(SettingsValue::Token(item.value))
            }
            Value::Integer(value) if (0..=u32::MAX as i64).contains(value) => {
                Ok(SettingsValue::Token(*value as u32))
            }
            Value::Number(value) if value.is_finite() && *value >= 0.0 => {
                Ok(SettingsValue::Token(*value as u32))
            }
            _ => Err(wrong_type(property, "EnumItem", &value)),
        },
        SettingsValueKind::Vector2 => {
            let vector = crate::datatypes::userdata::<Vector2>(&value, "Vector2")
                .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
            Ok(SettingsValue::Vector2([vector.x, vector.y]))
        }
        SettingsValueKind::String => match value {
            Value::String(text) => {
                let text = text
                    .to_str()
                    .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
                Ok(SettingsValue::String(text.to_string().into()))
            }
            other => Err(wrong_type(property, "string", &other)),
        },
    }
}

fn number(value: &Value) -> Option<i64> {
    match value {
        Value::Integer(value) => Some(*value),
        Value::Number(value) if value.is_finite() => Some(value.trunc() as i64),
        _ => None,
    }
}

fn number_float(value: &Value) -> Option<f32> {
    match value {
        Value::Integer(value) => Some(*value as f32),
        Value::Number(value) if value.is_finite() => Some(*value as f32),
        _ => None,
    }
}

fn wrong_type(property: &SettingsProperty, expected: &str, value: &Value) -> mlua::Error {
    mlua::Error::RuntimeError(format!(
        "{} must be a {expected} (got {})",
        property.name,
        value.type_name()
    ))
}

/// Builds `settings().Rendering`.
fn build_rendering(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    store: &Rc<RefCell<SettingsStore>>,
) -> Result<Table, ScriptError> {
    let table = lua.create_table()?;
    let index_host = Rc::clone(host);
    let index_store = Rc::clone(store);
    let index = lua.create_function(
        move |lua, (_this, key): (Table, Value)| -> mlua::Result<Value> {
            let key = match key {
                Value::String(text) => text
                    .to_str()
                    .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?
                    .to_string(),
                _ => return Ok(Value::Nil),
            };
            match key.as_str() {
                "QualityLevel" | "GraphicsQuality" => {
                    return Ok(Value::Integer(index_store.borrow().rendering_quality()));
                }
                "EditQualityLevel" => {
                    return Ok(Value::Integer(index_store.borrow().rendering_quality()));
                }
                "SavedQualityLevel" => {
                    let saved = index_store
                        .borrow()
                        .get_int("SavedQualityLevel")
                        .unwrap_or(0)
                        .clamp(0, 10);
                    return enum_item_value(lua, &index_host, "SavedQualitySetting", saved as u32)
                        .map_err(mlua::Error::from);
                }
                "EnableFRM" => return Ok(Value::Boolean(false)),
                "MeshCacheSize" => return Ok(Value::Integer(0)),
                "MeshPartDetailLevel" => return Ok(Value::Integer(0)),
                "GetMaxQualityLevel" => {
                    return Ok(Value::Function(
                        lua.create_function(|_, _: Value| Ok(MAX_QUALITY_LEVEL))?,
                    ));
                }
                "GetQualityLevel" | "GetEditQualityLevel" => {
                    let value_store = Rc::clone(&index_store);
                    return Ok(Value::Function(lua.create_function(
                        move |_, _: Value| Ok(value_store.borrow().rendering_quality()),
                    )?));
                }
                "GetSavedQualityLevel" => {
                    let value_store = Rc::clone(&index_store);
                    return Ok(Value::Function(lua.create_function(
                        move |_, _: Value| {
                            Ok(value_store
                                .borrow()
                                .get_int("SavedQualityLevel")
                                .unwrap_or(0))
                        },
                    )?));
                }
                "SetQualityLevel" | "SetEditQualityLevel" => {
                    let call_host = Rc::clone(&index_host);
                    let call_store = Rc::clone(&index_store);
                    return Ok(Value::Function(lua.create_function(
                        move |lua, (_this, value): (Value, Value)| {
                            let level = number(&value).unwrap_or(0);
                            call_store.borrow_mut().set_rendering_quality(level);
                            flush_changes(lua, &call_host).map_err(mlua::Error::from)
                        },
                    )?));
                }
                "SetSavedQualityLevel" => {
                    let call_host = Rc::clone(&index_host);
                    let call_store = Rc::clone(&index_store);
                    return Ok(Value::Function(lua.create_function(
                        move |lua, (_this, value): (Value, Value)| {
                            let saved = number(&value).unwrap_or(0).clamp(0, 10) as u32;
                            call_store
                                .borrow_mut()
                                .set("SavedQualityLevel", SettingsValue::Token(saved))
                                .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
                            flush_changes(lua, &call_host).map_err(mlua::Error::from)
                        },
                    )?));
                }
                "SetMeshCacheSize" => {
                    return Ok(Value::Function(lua.create_function(|_, _: Value| Ok(()))?));
                }
                "Changed" => {
                    return signal(lua, &index_host, 2, "Rendering.Changed")
                        .map_err(mlua::Error::from);
                }
                "GetPropertyChangedSignal" => {
                    let signal_host = Rc::clone(&index_host);
                    return Ok(Value::Function(lua.create_function(
                        move |lua, (_this, name): (Value, String)| {
                            signal(
                                lua,
                                &signal_host,
                                1,
                                &property_signal_name(&format!("Rendering.{name}")),
                            )
                            .map_err(mlua::Error::from)
                        },
                    )?));
                }
                _ => {}
            }
            Ok(Value::Nil)
        },
    )?;
    let write_host = Rc::clone(host);
    let write_store = Rc::clone(store);
    let newindex = lua.create_function(
        move |lua, (_table, key, value): (Table, Value, Value)| -> mlua::Result<()> {
            let name = match key {
                Value::String(text) => text
                    .to_str()
                    .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?
                    .to_string(),
                _ => return Ok(()),
            };
            match name.as_str() {
                "QualityLevel" | "GraphicsQuality" | "EditQualityLevel" => {
                    let level = number(&value).unwrap_or(0);
                    write_store.borrow_mut().set_rendering_quality(level);
                }
                "SavedQualityLevel" => {
                    let saved = match &value {
                        Value::UserData(userdata) => userdata
                            .borrow::<EnumItemData>()
                            .map(|item| item.value)
                            .unwrap_or(0),
                        other => number(other).unwrap_or(0) as u32,
                    }
                    .clamp(0, 10);
                    write_store
                        .borrow_mut()
                        .set("SavedQualityLevel", SettingsValue::Token(saved))
                        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
                }
                _ => return Ok(()),
            }
            flush_changes(lua, &write_host).map_err(mlua::Error::from)
        },
    )?;
    let metatable = lua.create_table()?;
    metatable.set("__index", index)?;
    metatable.set("__newindex", newindex)?;
    metatable.set(
        "__tostring",
        lua.create_function(|_, _: Value| Ok("RenderingSettings".to_owned()))?,
    )?;
    table.set_metatable(Some(metatable))?;
    Ok(table)
}

/// Builds the `settings()` table, including the flag lookups CoreScripts use.
fn build_settings_object(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    game_settings: &Table,
    rendering: &Table,
) -> Result<Table, ScriptError> {
    let object = lua.create_table()?;
    let service_cache = lua.create_table()?;
    let service_game_settings = game_settings.clone();
    let service_rendering = rendering.clone();
    let service_cache_clone = service_cache.clone();
    object.set(
        "GetService",
        lua.create_function(move |lua, (_self, name): (Value, String)| {
            match name.as_str() {
                "GameSettings" | "UserGameSettings" => {
                    return Ok(Value::Table(service_game_settings.clone()));
                }
                "Rendering" => return Ok(Value::Table(service_rendering.clone())),
                _ => {}
            }
            if let Some(service) = service_cache_clone.get::<Option<Table>>(name.as_str())? {
                return Ok(Value::Table(service));
            }
            let service = lua.create_table()?;
            service_cache_clone.set(name.as_str(), service.clone())?;
            Ok(Value::Table(service))
        })?,
    )?;
    let flag_host = Rc::clone(host);
    object.set(
        "GetFFlag",
        lua.create_function(move |_, (_self, name): (Value, String)| {
            Ok(flag_bool(&flag_host, &name))
        })?,
    )?;
    let fast_host = Rc::clone(host);
    object.set(
        "GetFastFlag",
        lua.create_function(move |_, (_self, name): (Value, String)| {
            Ok(flag_bool(&fast_host, &name))
        })?,
    )?;
    let int_host = Rc::clone(host);
    object.set(
        "GetFInt",
        lua.create_function(move |_, (_self, name): (Value, String)| {
            let mut state = int_host.borrow_mut();
            match state.flags.effective(&name) {
                Some(FlagValue::Int(value)) => Ok(value),
                Some(_) => Ok(0i64),
                None => {
                    if let Some(text) = state.flags.report_missing(&name) {
                        state.output.push(OutputRecord {
                            kind: OutputKind::Warn,
                            text,
                        });
                    }
                    Ok(0i64)
                }
            }
        })?,
    )?;
    let string_host = Rc::clone(host);
    object.set(
        "GetFString",
        lua.create_function(move |lua, (_self, name): (Value, String)| {
            let mut state = string_host.borrow_mut();
            match state.flags.effective(&name) {
                Some(FlagValue::String(value)) => Ok(Value::String(lua.create_string(value)?)),
                Some(_) => Ok(Value::String(lua.create_string("")?)),
                None => {
                    if let Some(text) = state.flags.report_missing(&name) {
                        state.output.push(OutputRecord {
                            kind: OutputKind::Warn,
                            text,
                        });
                    }
                    Ok(Value::String(lua.create_string("")?))
                }
            }
        })?,
    )?;
    let variable_host = Rc::clone(host);
    object.set(
        "GetFVariable",
        lua.create_function(move |lua, (_self, name): (Value, String)| {
            let mut state = variable_host.borrow_mut();
            match state.flags.effective(&name) {
                Some(FlagValue::String(value)) => Ok(Value::String(lua.create_string(value)?)),
                Some(_) => Ok(Value::String(lua.create_string("")?)),
                None => {
                    if let Some(text) = state.flags.report_missing(&name) {
                        state.output.push(OutputRecord {
                            kind: OutputKind::Warn,
                            text,
                        });
                    }
                    Ok(Value::String(lua.create_string("")?))
                }
            }
        })?,
    )?;
    object.set("Rendering", rendering.clone())?;
    let network = lua.create_table()?;
    network.set("HttpProxyEnabled", Value::Boolean(false))?;
    network.set("HttpProxyURL", Value::String(lua.create_string("")?))?;
    object.set("Network", network)?;
    Ok(object)
}

fn flag_bool(host: &Rc<RefCell<HostState>>, name: &str) -> bool {
    let mut state = host.borrow_mut();
    match state.flags.effective(name) {
        Some(FlagValue::Bool(value)) => value,
        Some(_) => false,
        None => {
            if let Some(text) = state.flags.report_missing(name) {
                state.output.push(OutputRecord {
                    kind: OutputKind::Warn,
                    text,
                });
            }
            false
        }
    }
}

/// Builds the `UserSettings()` table.
fn build_user_settings_object(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    game_settings: &Table,
) -> Result<Table, ScriptError> {
    let object = lua.create_table()?;
    let service_game_settings = game_settings.clone();
    let service_host = Rc::clone(host);
    object.set(
        "GetService",
        lua.create_function(move |lua, (_self, name): (Value, String)| {
            if name == "UserGameSettings" || name == "GameSettings" {
                return Ok(Value::Table(service_game_settings.clone()));
            }
            let _ = &service_host;
            let _ = lua;
            Ok(Value::Nil)
        })?,
    )?;
    object.set("GameSettings", game_settings.clone())?;
    let feature_host = Rc::clone(host);
    object.set(
        "IsUserFeatureEnabled",
        lua.create_function(move |_, (_self, name): (Value, String)| {
            Ok(flag_bool(&feature_host, &name))
        })?,
    )?;
    let reset_host = Rc::clone(host);
    let reset_store = Rc::clone(&host.borrow().settings_store);
    object.set(
        "Reset",
        lua.create_function(move |lua, _: Value| {
            for property in PROPERTIES {
                let _ = reset_store
                    .borrow_mut()
                    .set(property.name, property.default.clone());
            }
            flush_changes(lua, &reset_host).map_err(mlua::Error::from)
        })?,
    )?;
    let save_store = Rc::clone(&host.borrow().settings_store);
    object.set(
        "SaveState",
        lua.create_function(move |_, _: Value| {
            let mut store = save_store.borrow_mut();
            let _ = store.save();
            Ok(())
        })?,
    )?;
    Ok(object)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::ScriptContextKind;
    use rbx_dom::ClassRegistry;
    use rbx_variant::Variant;

    #[derive(Debug, Clone, Copy, Default)]
    struct TestMetadata;

    impl ClassRegistry for TestMetadata {
        fn is_known(&self, _class: &str) -> bool {
            true
        }

        fn inherits(&self, _class: &str, base: &str) -> bool {
            matches!(base, "Object" | "Instance")
        }

        fn is_creatable(&self, _class: &str) -> bool {
            false
        }

        fn is_service(&self, class: &str) -> bool {
            class == "GuiService"
        }

        fn default_name(&self, class: &str) -> String {
            class.to_owned()
        }
    }

    impl crate::metadata::ScriptMetadata for TestMetadata {
        fn default_property(&self, class: &str, property: &str) -> Option<Variant> {
            match (class, property) {
                ("Workspace", "SignalBehavior") => Some(Variant::Enum(rbx_variant::EnumValue(0))),
                _ => None,
            }
        }

        fn enum_names(&self) -> Vec<String> {
            ["SavedQualitySetting", "PreferredTextSize"]
                .into_iter()
                .map(str::to_owned)
                .collect()
        }

        fn enum_items(&self, enumeration: &str) -> Option<Vec<(String, u32)>> {
            match enumeration {
                "SavedQualitySetting" => {
                    let mut items = vec![("Automatic".to_owned(), 0)];
                    for level in 1..=10 {
                        items.push((format!("QualityLevel{level}"), level));
                    }
                    Some(items)
                }
                "PreferredTextSize" => Some(
                    [("Medium", 1), ("Large", 2), ("Larger", 3), ("Largest", 4)]
                        .into_iter()
                        .map(|(name, value)| (name.to_owned(), value))
                        .collect(),
                ),
                _ => None,
            }
        }
    }

    fn context() -> crate::ScriptContext {
        let metadata: Rc<dyn crate::metadata::ScriptMetadata> = Rc::new(TestMetadata);
        crate::ScriptContext::with_metadata(ScriptContextKind::Client, metadata).expect("context")
    }

    fn run(context: &mut crate::ScriptContext, source: &str) -> Vec<String> {
        let lua = context.lua();
        let function = lua
            .load(source)
            .set_name("settings-test")
            .into_function()
            .expect("compile");
        let result = function.call::<mlua::MultiValue>(());
        let printed = context.printed_lines();
        if let Err(error) = result {
            panic!("{error}; printed: {printed:?}");
        }
        context.printed_lines()
    }

    #[test]
    fn user_game_settings_exposes_live_properties_and_signals() {
        let mut context = context();
        let lines = run(
            &mut context,
            r#"
local user_settings = UserSettings()
local game = user_settings:GetService("UserGameSettings")
print("volume", game.MasterVolume)
local changed = 0
local volume_signal = 0
game:GetPropertyChangedSignal("MasterVolume"):Connect(function()
    volume_signal += 1
end)
game.Changed:Connect(function(name)
    if name == "MasterVolume" then
        changed += 1
    end
end)
game.MasterVolume = 0.25
print("changed", game.MasterVolume, changed, volume_signal)
print("quality", game.SavedQualityLevel.Name, game.SavedQualityLevel.Value)
print("tostring", tostring(game.SavedQualityLevel), tostring(Enum.SavedQualitySetting))
game.SavedQualityLevel = Enum.SavedQualitySetting.QualityLevel3
print("quality2", game.SavedQualityLevel.Value)
local rendering = settings().Rendering
print("rendering", settings().Rendering.QualityLevel, settings().Rendering:GetMaxQualityLevel())
local invert = 0
game:SetCameraYInvertVisible()
game.CameraYInverted = true
print("invert", game:GetCameraYInvertValue(), game.IsUsingCameraYInverted)
local ps = 0
game.PerformanceStatsVisibleChanged:Connect(function(value)
    if value then ps = 1 end
end)
game.PerformanceStatsVisible = true
print("stats", game.PerformanceStatsVisible, ps)
"#,
        );
        assert!(lines.contains(&"volume 0.5".to_owned()), "{lines:?}");
        assert!(lines.contains(&"changed 0.25 1 1".to_owned()), "{lines:?}");
        assert!(
            lines.contains(&"quality Automatic 0".to_owned()),
            "{lines:?}"
        );
        assert!(lines.contains(&"quality2 3".to_owned()), "{lines:?}");
        assert!(
            lines.contains(
                &"tostring Enum.SavedQualitySetting.Automatic Enum.SavedQualitySetting".to_owned()
            ),
            "{lines:?}"
        );
        assert!(lines.contains(&"rendering 6 22".to_owned()), "{lines:?}");
        assert!(lines.contains(&"invert -1 true".to_owned()), "{lines:?}");
        assert!(lines.contains(&"stats true 1".to_owned()), "{lines:?}");
    }

    #[test]
    fn settings_rendering_quality_writes_reach_the_store() {
        let mut context = context();
        run(
            &mut context,
            r#"
settings().Rendering.QualityLevel = 7
print("quality", settings().Rendering.QualityLevel)
"#,
        );
        let store = context.user_settings_store();
        assert_eq!(store.borrow().rendering_quality(), 7);
        assert_eq!(store.borrow().get_int("GraphicsQualityLevel"), Some(7));
    }

    #[test]
    fn vector_and_token_writes_reach_the_store() {
        let mut context = context();
        run(
            &mut context,
            r#"
local game = UserSettings():GetService("UserGameSettings")
game.MouseSensitivityFirstPerson = Vector2.new(0.3, 0.3)
game.MouseSensitivityThirdPerson = Vector2.new(0.4, 0.4)
game.SavedQualityLevel = Enum.SavedQualitySetting.QualityLevel4
print("values", game.MouseSensitivityFirstPerson.X, game.MouseSensitivity, game.SavedQualityLevel.Value)
"#,
        );
        let store = context.user_settings_store();
        assert_eq!(
            store.borrow().get_vector2("MouseSensitivityFirstPerson"),
            Some([0.3, 0.3])
        );
        assert_eq!(
            store.borrow().get_vector2("MouseSensitivityThirdPerson"),
            Some([0.4, 0.4])
        );
        assert_eq!(store.borrow().get_float("MouseSensitivity"), Some(0.4));
        assert_eq!(store.borrow().get_int("SavedQualityLevel"), Some(4));
    }

    #[test]
    fn gui_service_fullscreen_toggles_the_setting_and_event() {
        let mut context = context();
        let lines = run(
            &mut context,
            r#"
local game_settings = UserSettings():GetService("UserGameSettings")
local seen = false
game_settings.FullscreenChanged:Connect(function(value)
    seen = value
end)
local property = false
game_settings:GetPropertyChangedSignal("Fullscreen"):Connect(function()
    property = true
end)
game:GetService("GuiService"):ToggleFullscreen()
print("full", game_settings:InFullScreen(), seen, property)
game:GetService("GuiService"):ToggleFullscreen()
print("full2", game_settings:InFullScreen())
"#,
        );
        assert!(
            lines.contains(&"full true true true".to_owned()),
            "{lines:?}"
        );
        assert!(lines.contains(&"full2 false".to_owned()), "{lines:?}");
        let store = context.user_settings_store();
        assert_eq!(store.borrow().get_bool("Fullscreen"), Some(false));
    }

    #[test]
    fn settings_aliases_read_the_same_values() {
        let mut context = context();
        run(
            &mut context,
            r#"
UserSettings().GameSettings.ChatVisible = false
print("chat", UserSettings():GetService("UserGameSettings").ChatVisible,
    settings():GetService("GameSettings").ChatVisible)
print("feature", UserSettings():IsUserFeatureEnabled("NoSuchFeature"))
"#,
        );
        let store = context.user_settings_store();
        assert_eq!(store.borrow().get_bool("ChatVisible"), Some(false));
    }
}
