//! Core-script engine members: flags, engine features and `AddCoreScriptLocal`.
//!
//! These members are `RobloxScriptSecurity` or `LocalUserSecurity` in the
//! reflected database. The host answers them only when the running thread is a
//! core script; a place script gets the same rejection the official client
//! gives it.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, Value};
use rbx_dom::Instance;

use crate::error::ScriptError;
use crate::flags::FlagValue;
use crate::host::{HostState, is_a};
use crate::instance_api::InstanceData;
use rbx_services::localization::{
    FormatArgs, LocalizationEntry, Translator, contents_from_entries, entries_from_contents,
    normalize_locale,
};
use rbx_variant::Variant;

/// The message id of one protocol method request or response.
fn protocol_message_id(protocol: &str, method: &str, response: bool) -> String {
    let suffix = if response { "Response" } else { "Request" };
    format!("{protocol}.{method}.{suffix}")
}

/// Registers a MessageBus callback and returns its connection object.
fn subscribe_message(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    message: &str,
    callback: Function,
    once: bool,
    sticky: bool,
) -> mlua::Result<mlua::Table> {
    if sticky && let Some(payload) = host.borrow().last_messages.get(message).cloned() {
        callback.call::<()>(payload)?;
    }
    let id = {
        let mut state = host.borrow_mut();
        let id = state.next_message_subscription;
        state.next_message_subscription += 1;
        state
            .message_subscriptions
            .push(crate::host::MessageSubscription {
                id,
                message: message.to_owned(),
                callback,
                once,
            });
        id
    };
    let connection = lua.create_table()?;
    let remove = Rc::clone(host);
    let disconnect = lua.create_function(move |_, _: Value| {
        remove
            .borrow_mut()
            .message_subscriptions
            .retain(|subscription| subscription.id != id);
        Ok(())
    })?;
    connection.set("Disconnect", disconnect.clone())?;
    connection.set("disconnect", disconnect)?;
    Ok(connection)
}

/// Delivers one message to the current subscribers and records it for
/// `GetLast`.
fn deliver_message(
    host: &Rc<RefCell<HostState>>,
    message: &str,
    payload: &mlua::Table,
) -> mlua::Result<()> {
    let subscriptions: Vec<(u64, Function, bool)> = {
        let mut state = host.borrow_mut();
        state
            .last_messages
            .insert(message.to_owned(), payload.clone());
        state
            .message_subscriptions
            .iter()
            .filter(|subscription| subscription.message == message)
            .map(|subscription| {
                (
                    subscription.id,
                    subscription.callback.clone(),
                    subscription.once,
                )
            })
            .collect()
    };
    for (id, callback, once) in subscriptions {
        if once {
            host.borrow_mut()
                .message_subscriptions
                .retain(|subscription| subscription.id != id);
        }
        callback.call::<()>(payload.clone())?;
    }
    Ok(())
}

/// The security decision for one core-only member.
fn require_core(host: &Rc<RefCell<HostState>>, member: &str) -> Result<(), ScriptError> {
    if host.borrow().is_core_script_current() {
        Ok(())
    } else {
        Err(ScriptError::NotPermitted {
            class: "DataModel".to_owned(),
            member: member.to_owned(),
        })
    }
}

/// Requires the receiver of an `AvatarChatService` method.
fn avatar_chat_service(this: &AnyUserData, member: &str) -> mlua::Result<()> {
    let data = this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError(format!("{member} expects an AvatarChatService")))?;
    if data.instance.class_name() != "AvatarChatService" {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} is an AvatarChatService method"
        )));
    }
    Ok(())
}

/// The item value of an enum argument, checked against `enum_name`.
fn feature_bit(value: &Value, enum_name: &str, member: &str) -> mlua::Result<u32> {
    let Value::UserData(userdata) = value else {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{member}' (Enum.{enum_name} expected)"
        )));
    };
    let item = userdata
        .borrow::<crate::enum_api::EnumItemData>()
        .map_err(|_| {
            mlua::Error::RuntimeError(format!(
                "invalid argument to '{member}' (Enum.{enum_name} expected)"
            ))
        })?;
    if item.enum_name != enum_name {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{member}' (Enum.{enum_name} expected)"
        )));
    }
    Ok(item.value)
}

/// Performs an app-shell web request and returns the response body.
///
/// A non-2xx status or a transport failure raises the script-visible error;
/// the message never contains the URL's query or the request headers.
fn web_request(
    host: &Rc<RefCell<HostState>>,
    request: crate::WebRequest,
    member: &str,
) -> Result<Vec<u8>, ScriptError> {
    let api = host.borrow().web_api.clone().ok_or_else(|| {
        ScriptError::Lua(format!(
            "HttpRbxApiService:{member} needs the app web transport"
        ))
    })?;
    let response = api
        .request(request)
        .map_err(|message| ScriptError::Lua(format!("HttpRbxApiService:{member}: {message}")))?;
    if !response.success {
        return Err(ScriptError::Lua(format!(
            "HttpRbxApiService:{member}: HTTP {}",
            response.status
        )));
    }
    Ok(response.body)
}

/// The wrapped Luau function for a core-script member of `instance`.
pub(crate) fn member_function(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    key: &str,
) -> Option<Function> {
    let class = instance.class_name();
    // `CloudLocalizationTable` inherits every `LocalizationTable` member.
    let class = if class == "CloudLocalizationTable" {
        "LocalizationTable"
    } else {
        class
    };
    match (class, key) {
        ("Players", "GetUserId") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _this: Value| {
                require_core(&host, "GetUserId")?;
                Ok(host.borrow().local_user_id.unwrap_or(0))
            })
            .ok()
        }
        ("Players", "SetLocalPlayerInfo") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, args: mlua::Variadic<Value>| -> mlua::Result<()> {
                require_core(&host, "SetLocalPlayerInfo")?;
                let mut values = args.into_iter();
                let Some(Value::UserData(players)) = values.next() else {
                    return Err(mlua::Error::RuntimeError(
                        "SetLocalPlayerInfo expects a Players receiver".to_owned(),
                    ));
                };
                let players = players
                    .borrow::<InstanceData>()
                    .map_err(|_| {
                        mlua::Error::RuntimeError(
                            "SetLocalPlayerInfo expects a Players receiver".to_owned(),
                        )
                    })?
                    .instance
                    .clone();
                if players.class_name() != "Players" {
                    return Err(mlua::Error::RuntimeError(
                        "SetLocalPlayerInfo is a Players method".to_owned(),
                    ));
                }
                let Some(Value::Integer(user_id)) = values.next() else {
                    return Err(mlua::Error::RuntimeError(
                        "SetLocalPlayerInfo expects a user id".to_owned(),
                    ));
                };
                let Some(Value::String(name)) = values.next() else {
                    return Err(mlua::Error::RuntimeError(
                        "SetLocalPlayerInfo expects a user name".to_owned(),
                    ));
                };
                let Some(Value::String(display_name)) = values.next() else {
                    return Err(mlua::Error::RuntimeError(
                        "SetLocalPlayerInfo expects a display name".to_owned(),
                    ));
                };
                let account_age = match values.next() {
                    Some(Value::Integer(age)) => i32::try_from(age).unwrap_or(0),
                    Some(Value::Number(age)) => age as i32,
                    _ => 0,
                };
                let is_under_13 = matches!(values.next(), Some(Value::Boolean(true)));
                let name = name
                    .to_str()
                    .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?
                    .to_owned();
                let display_name = display_name
                    .to_str()
                    .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?
                    .to_owned();
                {
                    let mut state = host.borrow_mut();
                    state.set_local_user_identity(Some(user_id));
                    for (key, value) in [
                        ("UserId", user_id.to_string()),
                        ("Username", name.clone()),
                        ("DisplayName", display_name.clone()),
                        ("IsUnder13", is_under_13.to_string()),
                    ] {
                        state.local_storage.insert(key.to_owned(), value);
                    }
                }
                if let Some(player) = players.find_first_child_which_is_a("Player", false) {
                    let _ = player.set_property("UserId", Variant::Int64(user_id));
                    let _ = player.set_property("Name", Variant::String(name));
                    let _ = player.set_property("DisplayName", Variant::String(display_name));
                    let _ = player.set_property("AccountAge", Variant::Int32(account_age));
                }
                Ok(())
            })
            .ok()
        }
        ("DataModel", "DefineFastFlag") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (_, name, default): (AnyUserData, String, bool)| {
                require_core(&host, "DefineFastFlag")?;
                let value = host
                    .borrow_mut()
                    .flags
                    .define(name, FlagValue::Bool(default));
                match value {
                    FlagValue::Bool(value) => Ok(value),
                    _ => Ok(default),
                }
            })
            .ok()
        }
        ("DataModel", "GetFastFlag") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (_, name): (AnyUserData, String)| {
                require_core(&host, "GetFastFlag")?;
                Ok(get_flag(&host, &name).unwrap_or(false))
            })
            .ok()
        }
        ("DataModel", "DefineFastInt") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (_, name, default): (AnyUserData, String, f64)| {
                require_core(&host, "DefineFastInt")?;
                let default = if default.is_finite() {
                    default as i64
                } else {
                    0
                };
                let value = host
                    .borrow_mut()
                    .flags
                    .define(name, FlagValue::Int(default));
                match value {
                    FlagValue::Int(value) => Ok(value),
                    _ => Ok(default),
                }
            })
            .ok()
        }
        ("DataModel", "GetFastInt") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (_, name): (AnyUserData, String)| {
                require_core(&host, "GetFastInt")?;
                Ok(get_int(&host, &name).unwrap_or(0))
            })
            .ok()
        }
        ("DataModel", "DefineFastString") => {
            let host = Rc::clone(host);
            lua.create_function(
                move |lua, (_, name, default): (AnyUserData, String, String)| {
                    require_core(&host, "DefineFastString")?;
                    let value = host
                        .borrow_mut()
                        .flags
                        .define(name, FlagValue::String(default.clone()));
                    match value {
                        FlagValue::String(value) => Ok(Value::String(lua.create_string(value)?)),
                        _ => Ok(Value::String(lua.create_string(default)?)),
                    }
                },
            )
            .ok()
        }
        ("DataModel", "GetFastString") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, (_, name): (AnyUserData, String)| {
                require_core(&host, "GetFastString")?;
                match get_string(&host, &name) {
                    Some(value) => Ok(Value::String(lua.create_string(value)?)),
                    None => Ok(Value::String(lua.create_string("")?)),
                }
            })
            .ok()
        }
        ("DataModel", "SetFlagVersion") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (_, _version): (AnyUserData, Value)| {
                require_core(&host, "SetFlagVersion")?;
                Ok(())
            })
            .ok()
        }
        ("DataModel", "GetEngineFeature") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (_, name): (AnyUserData, String)| {
                require_core(&host, "GetEngineFeature")?;
                Ok(host.borrow().flags.engine_feature(&name))
            })
            .ok()
        }
        ("AppStorageService" | "LocalStorageService", "GetItem") => {
            let host = Rc::clone(host);
            lua.create_function(
                move |_, (_, key, default): (AnyUserData, String, Option<String>)| {
                    require_core(&host, "GetItem")?;
                    let state = host.borrow();
                    Ok(state
                        .local_storage
                        .get(&key)
                        .cloned()
                        .or(default)
                        .unwrap_or_default())
                },
            )
            .ok()
        }
        ("AppStorageService" | "LocalStorageService", "SetItem") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (_, key, value): (AnyUserData, String, String)| {
                require_core(&host, "SetItem")?;
                host.borrow_mut().local_storage.insert(key, value);
                Ok(())
            })
            .ok()
        }
        ("AppStorageService" | "LocalStorageService", "Flush") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, "Flush")?;
                Ok(())
            })
            .ok()
        }
        ("AppStorageService" | "LocalStorageService", "WhenLoaded") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, args: mlua::Variadic<Value>| {
                require_core(&host, "WhenLoaded")?;
                // The in-memory store is already loaded; the app passes a
                // callback and treats storage as ready when it runs.
                for value in args.into_iter().skip(1) {
                    if let Value::Function(callback) = value {
                        callback.call::<()>(())?;
                    }
                }
                Ok(())
            })
            .ok()
        }
        ("LocalizationTable", "SetEntries") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (this, entries): (AnyUserData, Value)| {
                let instance = this.borrow::<InstanceData>()?.instance.clone();
                let entries = localization_entries(&entries)?;
                persist_entries(&host, &instance, &entries)?;
                Ok(())
            })
            .ok()
        }
        ("LocalizationTable", "GetEntries") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, this: AnyUserData| {
                let instance = this.borrow::<InstanceData>()?.instance.clone();
                let entries = localization_entries_for(&host, &instance);
                entries_table(lua, &entries)
            })
            .ok()
        }
        ("LocalizationTable", "GetContents") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, this: AnyUserData| {
                let instance = this.borrow::<InstanceData>()?.instance.clone();
                let contents = contents_for(&host, &instance);
                Ok(Value::String(lua.create_string(&contents)?))
            })
            .ok()
        }
        ("LocalizationTable", "SetContents") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (this, contents): (AnyUserData, String)| {
                let instance = this.borrow::<InstanceData>()?.instance.clone();
                let entries = entries_from_contents(&contents).map_err(mlua::Error::external)?;
                persist_entries(&host, &instance, &entries)?;
                Ok(())
            })
            .ok()
        }
        ("LocalizationTable", "GetString") => {
            let host = Rc::clone(host);
            lua.create_function(
                move |_, (this, locale, key): (AnyUserData, String, String)| {
                    let instance = this.borrow::<InstanceData>()?.instance.clone();
                    let entries = localization_entries_for(&host, &instance);
                    let translator = Translator::new(locale, source_locale(&instance), entries);
                    Ok(translator.format_by_key(&key, &FormatArgs::new()))
                },
            )
            .ok()
        }
        ("LocalizationTable", "GetTranslator") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, (this, locale): (AnyUserData, String)| {
                let instance = this.borrow::<InstanceData>()?.instance.clone();
                let entries = localization_entries_for(&host, &instance);
                let translator = Translator::new(locale, source_locale(&instance), entries);
                translator_table(lua, translator)
            })
            .ok()
        }
        ("LocalizationTable", "SetEntryValue") => {
            let host = Rc::clone(host);
            lua.create_function(
                move |_,
                      (this, key, source, context, locale, text): (
                    AnyUserData,
                    String,
                    String,
                    Option<String>,
                    String,
                    String,
                )| {
                    let instance = this.borrow::<InstanceData>()?.instance.clone();
                    let mut entries = localization_entries_for(&host, &instance);
                    if let Some(entry) = entries.iter_mut().find(|entry| {
                        entry.key == key && entry.source == source && entry.context == context
                    }) {
                        entry.values.insert(normalize_locale(&locale), text);
                    } else {
                        let mut entry = LocalizationEntry {
                            key,
                            source,
                            context,
                            ..LocalizationEntry::default()
                        };
                        entry.values.insert(normalize_locale(&locale), text);
                        entries.push(entry);
                    }
                    persist_entries(&host, &instance, &entries)?;
                    Ok(())
                },
            )
            .ok()
        }
        ("LocalizationTable", "SetIsExemptFromUGCAnalytics") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (_, _value): (AnyUserData, bool)| {
                require_core(&host, "SetIsExemptFromUGCAnalytics")?;
                Ok(())
            })
            .ok()
        }
        ("LocalizationTable", "RemoveEntry") => {
            let host = Rc::clone(host);
            lua.create_function(
                move |_,
                      (this, key, source, context): (
                    AnyUserData,
                    String,
                    String,
                    Option<String>,
                )| {
                    let instance = this.borrow::<InstanceData>()?.instance.clone();
                    let mut entries = localization_entries_for(&host, &instance);
                    entries.retain(|entry| {
                        !(entry.key == key && entry.source == source && entry.context == context)
                    });
                    persist_entries(&host, &instance, &entries)?;
                    Ok(())
                },
            )
            .ok()
        }
        ("LocalizationTable", "RemoveEntryValue") => {
            let host = Rc::clone(host);
            lua.create_function(
                move |_,
                      (this, key, source, context, locale): (
                    AnyUserData,
                    String,
                    String,
                    Option<String>,
                    String,
                )| {
                    let instance = this.borrow::<InstanceData>()?.instance.clone();
                    let mut entries = localization_entries_for(&host, &instance);
                    if let Some(entry) = entries.iter_mut().find(|entry| {
                        entry.key == key && entry.source == source && entry.context == context
                    }) {
                        entry.values.remove(&normalize_locale(&locale));
                    }
                    persist_entries(&host, &instance, &entries)?;
                    Ok(())
                },
            )
            .ok()
        }
        ("LocalizationTable", "RemoveKey") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (this, key): (AnyUserData, String)| {
                let instance = this.borrow::<InstanceData>()?.instance.clone();
                let mut entries = localization_entries_for(&host, &instance);
                entries.retain(|entry| entry.key != key);
                persist_entries(&host, &instance, &entries)?;
                Ok(())
            })
            .ok()
        }
        ("LocalizationTable", "RemoveTargetLocale") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (this, locale): (AnyUserData, String)| {
                let instance = this.borrow::<InstanceData>()?.instance.clone();
                let mut entries = localization_entries_for(&host, &instance);
                let locale = normalize_locale(&locale);
                for entry in &mut entries {
                    entry.values.remove(&locale);
                }
                persist_entries(&host, &instance, &entries)?;
                Ok(())
            })
            .ok()
        }
        ("LocalizationTable", "SetEntryContext") => {
            let host = Rc::clone(host);
            lua.create_function(
                move |_,
                      (this, key, source, context, new_context): (
                    AnyUserData,
                    String,
                    String,
                    Option<String>,
                    String,
                )| {
                    let instance = this.borrow::<InstanceData>()?.instance.clone();
                    let mut entries = localization_entries_for(&host, &instance);
                    if let Some(entry) = entries.iter_mut().find(|entry| {
                        entry.key == key && entry.source == source && entry.context == context
                    }) {
                        entry.context = (!new_context.is_empty()).then_some(new_context);
                    }
                    persist_entries(&host, &instance, &entries)?;
                    Ok(())
                },
            )
            .ok()
        }
        ("LocalizationTable", "SetEntryExample") => {
            let host = Rc::clone(host);
            lua.create_function(
                move |_,
                      (this, key, source, context, example): (
                    AnyUserData,
                    String,
                    String,
                    Option<String>,
                    String,
                )| {
                    let instance = this.borrow::<InstanceData>()?.instance.clone();
                    let mut entries = localization_entries_for(&host, &instance);
                    if let Some(entry) = entries.iter_mut().find(|entry| {
                        entry.key == key && entry.source == source && entry.context == context
                    }) {
                        entry.example = (!example.is_empty()).then_some(example);
                    }
                    persist_entries(&host, &instance, &entries)?;
                    Ok(())
                },
            )
            .ok()
        }
        ("LocalizationTable", "SetEntryKey") => {
            let host = Rc::clone(host);
            lua.create_function(
                move |_,
                      (this, key, source, context, new_key): (
                    AnyUserData,
                    String,
                    String,
                    Option<String>,
                    String,
                )| {
                    let instance = this.borrow::<InstanceData>()?.instance.clone();
                    let mut entries = localization_entries_for(&host, &instance);
                    if let Some(entry) = entries.iter_mut().find(|entry| {
                        entry.key == key && entry.source == source && entry.context == context
                    }) {
                        entry.key = new_key;
                    }
                    persist_entries(&host, &instance, &entries)?;
                    Ok(())
                },
            )
            .ok()
        }
        ("LocalizationTable", "SetEntrySource") => {
            let host = Rc::clone(host);
            lua.create_function(
                move |_,
                      (this, key, source, context, new_source): (
                    AnyUserData,
                    String,
                    String,
                    Option<String>,
                    String,
                )| {
                    let instance = this.borrow::<InstanceData>()?.instance.clone();
                    let mut entries = localization_entries_for(&host, &instance);
                    if let Some(entry) = entries.iter_mut().find(|entry| {
                        entry.key == key && entry.source == source && entry.context == context
                    }) {
                        entry.source = new_source;
                    }
                    persist_entries(&host, &instance, &entries)?;
                    Ok(())
                },
            )
            .ok()
        }
        ("LocalizationTable", "SetEntry") => {
            let host = Rc::clone(host);
            lua.create_function(
                move |_, (this, key, locale, text): (AnyUserData, String, String, String)| {
                    let instance = this.borrow::<InstanceData>()?.instance.clone();
                    let mut entries = localization_entries_for(&host, &instance);
                    match entries.iter_mut().find(|entry| entry.key == key) {
                        Some(entry) => {
                            entry.values.insert(normalize_locale(&locale), text);
                        }
                        None => {
                            let mut entry = LocalizationEntry {
                                key,
                                source: text.clone(),
                                ..LocalizationEntry::default()
                            };
                            entry.values.insert(normalize_locale(&locale), text);
                            entries.push(entry);
                        }
                    }
                    persist_entries(&host, &instance, &entries)?;
                    Ok(())
                },
            )
            .ok()
        }
        ("LocalizationService", "GetCorescriptLocalizations") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, _: AnyUserData| {
                let referents = host.borrow().core_localization_tables.clone();
                let array = lua.create_table()?;
                for (index, referent) in referents.into_iter().enumerate() {
                    if let Some(instance) = host.borrow().instance(referent) {
                        array.raw_set(
                            index + 1,
                            crate::instance_api::instance_value(lua, &host, &instance)?,
                        )?;
                    }
                }
                Ok(array)
            })
            .ok()
        }
        ("LocalizationService", "GetTableEntries") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, (_, table): (AnyUserData, Value)| {
                let instance = instance_argument(&table, "GetTableEntries", 1)?;
                let entries = localization_entries_for(&host, &instance);
                entries_table(lua, &entries)
            })
            .ok()
        }
        ("LocalizationService", "GetTranslatorForLocale")
        | ("LocalizationService", "GetTranslatorForLocaleAsync") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, (_, locale): (AnyUserData, String)| {
                translator_table(lua, service_translator(&host, &locale))
            })
            .ok()
        }
        ("LocalizationService", "GetTranslatorForPlayer")
        | ("LocalizationService", "GetTranslatorForPlayerAsync") => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            lua.create_function(move |lua, (_, player): (AnyUserData, Value)| {
                let instance = instance_argument(&player, &member, 1)?;
                let locale = player_locale(&host, &instance);
                translator_table(lua, service_translator(&host, &locale))
            })
            .ok()
        }
        ("LocalizationService", "SetRobloxLocaleId") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (_, locale): (AnyUserData, String)| {
                require_core(&host, "SetRobloxLocaleId")?;
                host.borrow_mut().locale = normalize_locale(&locale);
                Ok(())
            })
            .ok()
        }
        ("LocalizationService", "GetIsLoadingInternalTranslations") => {
            lua.create_function(|_, _: AnyUserData| Ok(false)).ok()
        }
        ("LocalizationService", "GetCountryRegionForPlayerAsync") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, (_, _player): (AnyUserData, Value)| {
                require_core(&host, "GetCountryRegionForPlayerAsync")?;
                Ok(Value::String(lua.create_string("")?))
            })
            .ok()
        }
        ("StarterGui", "RegisterGetCore") => {
            let host = Rc::clone(host);
            lua.create_function(
                move |_, (_, name, callback): (AnyUserData, String, Function)| {
                    require_core(&host, "RegisterGetCore")?;
                    host.borrow_mut().get_core_callbacks.insert(name, callback);
                    Ok(())
                },
            )
            .ok()
        }
        ("StarterGui", "RegisterSetCore") => {
            let host = Rc::clone(host);
            lua.create_function(
                move |_, (_, name, callback): (AnyUserData, String, Function)| {
                    require_core(&host, "RegisterSetCore")?;
                    host.borrow_mut().set_core_callbacks.insert(name, callback);
                    Ok(())
                },
            )
            .ok()
        }
        ("Teams", "GetTeams") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, _: AnyUserData| {
                require_core(&host, "GetTeams")?;
                Ok(Value::Table(lua.create_table()?))
            })
            .ok()
        }
        ("Teams", "GetTeam") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: (AnyUserData, Value)| {
                require_core(&host, "GetTeam")?;
                Ok(Value::Nil)
            })
            .ok()
        }
        ("PlayerScripts", "GetRegisteredComputerCameraMovementModes")
        | ("PlayerScripts", "GetRegisteredTouchCameraMovementModes")
        | ("PlayerScripts", "GetRegisteredComputerMovementModes")
        | ("PlayerScripts", "GetRegisteredTouchMovementModes") => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            lua.create_function(move |lua, _: AnyUserData| {
                require_core(&host, &member)?;
                Ok(Value::Table(lua.create_table()?))
            })
            .ok()
        }
        ("PlayerScripts", "RegisterComputerCameraMovementMode")
        | ("PlayerScripts", "RegisterTouchCameraMovementMode")
        | ("PlayerScripts", "RegisterComputerMovementMode")
        | ("PlayerScripts", "RegisterTouchMovementMode") => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            lua.create_function(move |_, _args: mlua::Variadic<Value>| {
                require_core(&host, &member)?;
                Ok(())
            })
            .ok()
        }
        ("RunService", "GetRobloxVersion") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, _: AnyUserData| {
                require_core(&host, "GetRobloxVersion")?;
                let version = host
                    .borrow()
                    .metadata
                    .version()
                    .unwrap_or_else(|| "0.0.0".to_owned());
                Ok(Value::String(lua.create_string(version)?))
            })
            .ok()
        }
        ("RunService", "GetCoreScriptVersion") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, _: AnyUserData| {
                require_core(&host, "GetCoreScriptVersion")?;
                let version = host
                    .borrow()
                    .metadata
                    .version()
                    .unwrap_or_else(|| "0.0.0".to_owned());
                Ok(Value::String(lua.create_string(version)?))
            })
            .ok()
        }
        ("RunService", "GetRobloxClientChannel") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, _: AnyUserData| {
                require_core(&host, "GetRobloxClientChannel")?;
                Ok(Value::String(lua.create_string("production")?))
            })
            .ok()
        }
        ("RunService", "GetRobloxArchitecture") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, _: AnyUserData| {
                require_core(&host, "GetRobloxArchitecture")?;
                Ok(Value::String(lua.create_string("x64")?))
            })
            .ok()
        }
        ("RunService", "GetTotalScriptPlusExecutionTime") | ("RunService", "GetPhysicsStepId") => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, &member)?;
                Ok(0i64)
            })
            .ok()
        }
        ("RunService", "GetRobloxGuiFocused") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, "GetRobloxGuiFocused")?;
                Ok(host.borrow().gui_focused)
            })
            .ok()
        }
        ("RunService", "SetRobloxGuiFocused") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (_, focused): (AnyUserData, bool)| {
                require_core(&host, "SetRobloxGuiFocused")?;
                host.borrow_mut().gui_focused = focused;
                Ok(())
            })
            .ok()
        }
        ("RunService", "GetRobloxClientIxpEnrolledExperiments")
        | ("RunService", "GetControlAndVariantRolloutFlags") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, _: AnyUserData| {
                require_core(&host, "GetRobloxClientIxpEnrolledExperiments")?;
                Ok(Value::Table(lua.create_table()?))
            })
            .ok()
        }
        ("CaptureService", "RetrieveCaptures") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, _: AnyUserData| {
                require_core(&host, "RetrieveCaptures")?;
                Ok(Value::Table(lua.create_table()?))
            })
            .ok()
        }
        ("CaptureService", "IsCapturing") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, "IsCapturing")?;
                Ok(false)
            })
            .ok()
        }
        ("Player", "GetUnder13") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, "GetUnder13")?;
                Ok(false)
            })
            .ok()
        }
        ("AdService", "GetAdTeleportInfo") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, "GetAdTeleportInfo")?;
                Ok((0i64, 0i64))
            })
            .ok()
        }
        ("AdService", "IsAdLoaded") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, "IsAdLoaded")?;
                Ok(false)
            })
            .ok()
        }
        ("AdService", "GetInterstitialAdStatus") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, _: AnyUserData| {
                require_core(&host, "GetInterstitialAdStatus")?;
                Ok(Value::String(lua.create_string("Unavailable")?))
            })
            .ok()
        }
        ("AdService", "GetAdAvailabilityNowAsync")
        | ("AdService", "GetAdAvailabilityNowForUniverseAsync")
        | ("AdService", "GetCampaignEligibilityAsync")
        | ("AdService", "GetUniversalAppAdsEligibility")
        | ("AdService", "GetReportAdInfo") => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            lua.create_function(move |lua, _args: mlua::Variadic<Value>| {
                require_core(&host, &member)?;
                Ok(Value::Table(lua.create_table()?))
            })
            .ok()
        }
        ("RbxAnalyticsService", "GetPlaySessionId") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, _: AnyUserData| {
                require_core(&host, "GetPlaySessionId")?;
                let id = format!("rustblox-{:010x}", (host.borrow().time * 1000.0) as u64);
                Ok(Value::String(lua.create_string(id)?))
            })
            .ok()
        }
        ("RbxAnalyticsService", "GetSessionId") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, _: AnyUserData| {
                require_core(&host, "GetSessionId")?;
                Ok(Value::String(lua.create_string("rustblox-session")?))
            })
            .ok()
        }
        ("RbxAnalyticsService", "ReportCounter")
        | ("RbxAnalyticsService", "ReportStats")
        | ("RbxAnalyticsService", "ReportEvent")
        | ("RbxAnalyticsService", "SetRBXEvent")
        | ("RbxAnalyticsService", "SendEventDeferred")
        | ("RbxAnalyticsService", "SendEventImmediately")
        | ("RbxAnalyticsService", "ReportInfluxSeries")
        | ("RbxAnalyticsService", "SetRBXEventStream") => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            lua.create_function(move |_, _args: mlua::Variadic<Value>| {
                require_core(&host, &member)?;
                Ok(())
            })
            .ok()
        }
        ("InsertService", "LoadLocalAsset") | ("InsertService", "LoadAsset") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, (_, path): (AnyUserData, Value)| {
                require_core(&host, "LoadLocalAsset")?;
                let name = match &path {
                    Value::String(text) => text
                        .to_str()
                        .ok()
                        .and_then(|text| {
                            text.rsplit('/')
                                .next()
                                .map(|name| name.trim_end_matches(".rbxm").to_owned())
                        })
                        .unwrap_or_else(|| "Asset".to_owned()),
                    _ => "Asset".to_owned(),
                };
                let dom = Rc::clone(&host.borrow().dom);
                let model = dom
                    .new_instance_with_parent("Model", None)
                    .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
                model
                    .set_name(&name)
                    .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
                Ok(Value::UserData(crate::instance_api::instance_value(
                    lua, &host, &model,
                )?))
            })
            .ok()
        }
        ("DataModel", "IsLoaded") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, "IsLoaded")?;
                Ok(true)
            })
            .ok()
        }
        ("ThirdPartyUserService", "IsSingleSignOnSupported") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, "IsSingleSignOnSupported")?;
                Ok(false)
            })
            .ok()
        }
        ("HttpService", "GetUserAgent") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, "GetUserAgent")?;
                if let Some(api) = host.borrow().web_api.clone() {
                    return Ok(api.user_agent());
                }
                // The user agent the error reporter and analytics attach to
                // outbound requests. No request leaves the offline host.
                Ok("Roblox/WinInet".to_owned())
            })
            .ok()
        }
        ("UserService", "GetUserInfosByUserIdsAsync") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, args: mlua::Variadic<Value>| {
                require_core(&host, "GetUserInfosByUserIdsAsync")?;
                let Some(Value::Table(ids)) = args.get(1).or_else(|| args.first()) else {
                    return Err(mlua::Error::RuntimeError(
                        "invalid argument #1 to 'GetUserInfosByUserIdsAsync' (table expected)"
                            .to_owned(),
                    ));
                };
                let local_id = host.borrow().local_user_id;
                let local_name = host
                    .borrow()
                    .dom
                    .root()
                    .find_first_child_which_is_a("Player", true)
                    .map(|player| player.name())
                    .unwrap_or_default();
                let result = lua.create_table()?;
                let mut index = 1;
                for id in ids.sequence_values::<Value>() {
                    let id = match id? {
                        Value::Integer(id) => Some(id),
                        Value::Number(number) if number.is_finite() => Some(number as i64),
                        _ => None,
                    };
                    let Some(id) = id else { continue };
                    if Some(id) != local_id {
                        continue;
                    }
                    let info = lua.create_table()?;
                    info.set("Id", id)?;
                    info.set("Username", lua.create_string(&local_name)?)?;
                    info.set("DisplayName", lua.create_string(&local_name)?)?;
                    info.set("HasVerifiedBadge", false)?;
                    result.set(index, info)?;
                    index += 1;
                }
                Ok(Value::Table(result))
            })
            .ok()
        }
        ("DeviceIdService", "GetDeviceId" | "GetDeviceIdAsync") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, _: AnyUserData| {
                require_core(&host, "GetDeviceId")?;
                // A stable synthetic device id in GUID form; the real id is
                // platform-assigned and never leaves the device.
                Ok(Value::String(
                    lua.create_string("00000000-0000-0000-0000-000000000000")?,
                ))
            })
            .ok()
        }
        ("NotificationService", "ActionEnabled") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _args: mlua::Variadic<Value>| {
                require_core(&host, "ActionEnabled")?;
                // The app shell exposes every notification action it
                // registers; the host has no platform notification centre.
                Ok(true)
            })
            .ok()
        }
        ("NotificationService", "SwitchedToAppShellFeature") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _args: mlua::Variadic<Value>| {
                require_core(&host, "SwitchedToAppShellFeature")?;
                Ok(())
            })
            .ok()
        }
        (
            "AppUpdateService",
            "CheckForUpdate" | "PerformUpdate" | "GetUpdateInfo" | "GetPlatformUpdateInfo",
        ) => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            lua.create_function(move |_, _args: mlua::Variadic<Value>| {
                require_core(&host, &member)?;
                // The desktop host is updated by the caller's build process;
                // there is no in-app updater to notify or perform.
                Ok(Value::Nil)
            })
            .ok()
        }
        ("RbxAnalyticsService", "ReleaseRBXEventStream" | "StartRBXEventStream") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _args: mlua::Variadic<Value>| {
                require_core(&host, "ReleaseRBXEventStream")?;
                Ok(())
            })
            .ok()
        }
        (
            "EventIngestService",
            "SetRBXEventStream" | "SetRBXEventStreamAsync" | "SendEventImmediately",
        ) => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _args: mlua::Variadic<Value>| {
                require_core(&host, "SetRBXEventStream")?;
                Ok(())
            })
            .ok()
        }
        (
            "RunService",
            "setThrottleFramerateEnabled" | "setFrameRateLimit" | "SetFrameRateLimit",
        ) => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _args: mlua::Variadic<Value>| {
                require_core(&host, "setThrottleFramerateEnabled")?;
                Ok(())
            })
            .ok()
        }
        ("LinkingService", "StopLuaUrlDelivery") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _args: mlua::Variadic<Value>| {
                require_core(&host, "StopLuaUrlDelivery")?;
                host.borrow_mut().lua_url_listening = false;
                Ok(())
            })
            .ok()
        }
        ("ExperienceService", "RegisterForExperienceJoin") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _args: mlua::Variadic<Value>| {
                require_core(&host, "RegisterForExperienceJoin")?;
                // The app host has no experience-join transition to notify;
                // the callback is accepted and never fired.
                Ok(())
            })
            .ok()
        }
        ("LinkingService", "StartLuaUrlDelivery") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, _args: mlua::Variadic<Value>| {
                require_core(&host, "StartLuaUrlDelivery")?;
                host.borrow_mut().lua_url_listening = true;
                let pending = host.borrow_mut().pending_lua_url.take();
                let Some((url, attribution)) = pending else {
                    return Ok(Value::Nil);
                };
                let result = lua.create_table()?;
                result.set("url", url)?;
                if let Some(attribution) = attribution {
                    result.set("attributionUrl", attribution)?;
                }
                Ok(Value::Table(result))
            })
            .ok()
        }
        ("LinkingService", "GetLastLuaUrl") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, _: AnyUserData| {
                require_core(&host, "GetLastLuaUrl")?;
                match host.borrow().last_lua_url.clone() {
                    Some(url) => Ok(Value::String(lua.create_string(&url)?)),
                    None => Ok(Value::Nil),
                }
            })
            .ok()
        }
        ("StartupMessageService", "getStartupMessage" | "getStartupMessageAsync") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, "getStartupMessage")?;
                // No platform startup message is queued on this host.
                Ok(Value::Nil)
            })
            .ok()
        }
        ("SystemThemeService", "isSystemThemeAvailable") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, "isSystemThemeAvailable")?;
                // The desktop host has no OS theme bridge; the app's own
                // theme is selected by its settings.
                Ok(false)
            })
            .ok()
        }
        ("SystemThemeService", "getSystemTheme" | "getSystemThemeAsync") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, _: AnyUserData| {
                require_core(&host, "getSystemTheme")?;
                Ok(crate::input::enum_item_value(
                    lua,
                    &host,
                    "SystemThemeValue",
                    0,
                )?)
            })
            .ok()
        }
        ("HttpRbxApiService", "GetAsyncFullUrl") => {
            let host = Rc::clone(host);
            lua.create_function(
                move |lua, (_this, url, _priority): (AnyUserData, String, Value)| {
                    require_core(&host, "GetAsyncFullUrl")?;
                    let response =
                        web_request(&host, crate::WebRequest::get(&url), "GetAsyncFullUrl")?;
                    lua.create_string(&response)
                },
            )
            .ok()
        }
        ("HttpRbxApiService", "PostAsyncFullUrl") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, args: mlua::Variadic<Value>| {
                require_core(&host, "PostAsyncFullUrl")?;
                let Some(Value::String(url)) = args.first() else {
                    return Err(mlua::Error::RuntimeError(
                        "invalid argument #1 to 'PostAsyncFullUrl' (string expected)".to_owned(),
                    ));
                };
                let body = match args.get(1) {
                    Some(Value::String(body)) => body.as_bytes().to_vec(),
                    Some(Value::Buffer(body)) => body.to_vec(),
                    _ => Vec::new(),
                };
                let mut headers = Vec::new();
                if let Some(Value::UserData(content_type)) = args.get(3)
                    && let Ok(item) = content_type.borrow::<crate::enum_api::EnumItemData>()
                    && item.enum_name == "HttpContentType"
                {
                    headers.push((
                        "Content-Type".to_owned(),
                        match item.item_name.as_str() {
                            "ApplicationJson" => "application/json".to_owned(),
                            "ApplicationXml" => "application/xml".to_owned(),
                            "TextPlain" => "text/plain".to_owned(),
                            other => format!("application/{other}"),
                        },
                    ));
                }
                if headers.is_empty() {
                    headers.push(("Content-Type".to_owned(), "application/json".to_owned()));
                }
                let request = crate::WebRequest {
                    method: "POST".to_owned(),
                    url: url.to_str()?.to_string(),
                    headers,
                    body,
                };
                let response = web_request(&host, request, "PostAsyncFullUrl")?;
                lua.create_string(&response)
            })
            .ok()
        }
        ("TelemetryService", "LogCounter" | "LogStat") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _args: mlua::Variadic<Value>| {
                require_core(&host, "LogCounter")?;
                Ok(0.0f64)
            })
            .ok()
        }
        ("VideoCaptureService", "GetCameraDevices") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, _: AnyUserData| {
                require_core(&host, "GetCameraDevices")?;
                // No capture device is enumerated offline.
                lua.create_table()
            })
            .ok()
        }
        ("VideoCaptureService", "ClearMockInput") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, "ClearMockInput")?;
                Ok(())
            })
            .ok()
        }
        ("AchievementService", "IsAvailable") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, "IsAvailable")?;
                // Achievements need the live user service; offline there is
                // nothing to show.
                Ok(false)
            })
            .ok()
        }
        ("EventIngestService", "SendEventDeferred" | "SendEvent") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _args: mlua::Variadic<Value>| {
                require_core(&host, "SendEventDeferred")?;
                Ok(())
            })
            .ok()
        }
        ("TelemetryService", "LogEvent") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _args: mlua::Variadic<Value>| {
                require_core(&host, "LogEvent")?;
                Ok(())
            })
            .ok()
        }
        ("ExperienceService", "RegisterForExperienceLeave") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _args: mlua::Variadic<Value>| {
                require_core(&host, "RegisterForExperienceLeave")?;
                Ok(())
            })
            .ok()
        }
        ("ThirdPartyUserService", "IsChatRestrictionSupported") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, "IsChatRestrictionSupported")?;
                Ok(false)
            })
            .ok()
        }
        ("TeleportService", "GetThirdPartyTeleportInfo") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (_, _): (AnyUserData, Value)| {
                require_core(&host, "GetThirdPartyTeleportInfo")?;
                Ok((0i64, 0i64))
            })
            .ok()
        }
        ("ReplicatedFirst", "IsDefaultLoadingGuiRemoved") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, "IsDefaultLoadingGuiRemoved")?;
                Ok(true)
            })
            .ok()
        }
        ("VRService", "IsVRAppBuild") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, "IsVRAppBuild")?;
                Ok(false)
            })
            .ok()
        }
        ("VRService", "GetUserCFrame") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, (_, _): (AnyUserData, Value)| {
                require_core(&host, "GetUserCFrame")?;
                crate::datatypes::create_userdata(lua, rbx_math::CFrame::IDENTITY)
            })
            .ok()
        }
        ("FaceAnimatorService", "IsStarted") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, "IsStarted")?;
                Ok(false)
            })
            .ok()
        }
        ("AvatarChatService", "GetClientFeaturesAsync" | "GetServerFeaturesAsync")
        | ("AvatarChatService", "PollClientFeatures" | "PollServerFeatures") => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            lua.create_function(move |_, this: AnyUserData| {
                require_core(&host, &member)?;
                avatar_chat_service(&this, &member)?;
                // No avatar-chat feature bit is enabled for an offline
                // desktop client: neither the universe/place nor the user is
                // voice- or video-eligible.
                Ok(0i64)
            })
            .ok()
        }
        ("AvatarChatService", "IsEnabled") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (this, mask, feature): (AnyUserData, i64, Value)| {
                require_core(&host, "IsEnabled")?;
                avatar_chat_service(&this, "IsEnabled")?;
                let bit = feature_bit(&feature, "AvatarChatServiceFeature", "IsEnabled")?;
                Ok(mask & i64::from(bit) != 0)
            })
            .ok()
        }
        ("AvatarChatService", "IsPlaceEnabled" | "IsUniverseEnabled" | "EnableVoice") => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            lua.create_function(move |_, this: AnyUserData| {
                require_core(&host, &member)?;
                avatar_chat_service(&this, &member)?;
                Ok(false)
            })
            .ok()
        }
        ("AvatarChatService", "deviceMeetsRequirementsForFeature") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (this, _feature): (AnyUserData, Value)| {
                require_core(&host, "deviceMeetsRequirementsForFeature")?;
                avatar_chat_service(&this, "deviceMeetsRequirementsForFeature")?;
                Ok(false)
            })
            .ok()
        }
        ("AvatarChatService", "DebugCounterGet") => {
            let host = Rc::clone(host);
            lua.create_function(
                move |_, (this, _label, _player): (AnyUserData, String, i64)| {
                    require_core(&host, "DebugCounterGet")?;
                    avatar_chat_service(&this, "DebugCounterGet")?;
                    Ok(0i64)
                },
            )
            .ok()
        }
        ("MemStorageService", "GetItem") => {
            let host = Rc::clone(host);
            lua.create_function(
                move |_, (_, key, default): (AnyUserData, String, Option<String>)| {
                    require_core(&host, "GetItem")?;
                    // The reflected return type is `string`: a missing item
                    // reads as the empty string (or the supplied default),
                    // never nil. `UnsuccessfulJoin.consumeUnsuccessfulJoin`
                    // relies on this: it treats any non-empty value as a
                    // Cloud Play fallback marker.
                    let state = host.borrow();
                    Ok(state
                        .mem_storage
                        .get(&key)
                        .cloned()
                        .or(default)
                        .unwrap_or_default())
                },
            )
            .ok()
        }
        ("MemStorageService", "HasItem") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (_, key): (AnyUserData, String)| {
                require_core(&host, "HasItem")?;
                Ok(host.borrow().mem_storage.contains_key(&key))
            })
            .ok()
        }
        ("MemStorageService", "SetItem") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (_, key, value): (AnyUserData, String, String)| {
                require_core(&host, "SetItem")?;
                host.borrow_mut().mem_storage.insert(key, value);
                Ok(())
            })
            .ok()
        }
        ("MemStorageService", "RemoveItem") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (_, key): (AnyUserData, String)| {
                require_core(&host, "RemoveItem")?;
                Ok(host.borrow_mut().mem_storage.remove(&key).is_some())
            })
            .ok()
        }
        ("MemStorageService", "Bind" | "BindAndFire") => {
            let host = Rc::clone(host);
            let with_value = key == "BindAndFire";
            lua.create_function(
                move |lua, (_, key, callback): (AnyUserData, String, Function)| {
                    require_core(&host, if with_value { "BindAndFire" } else { "Bind" })?;
                    let id = {
                        let mut state = host.borrow_mut();
                        let id = state.next_mem_storage_binding;
                        state.next_mem_storage_binding = id.wrapping_add(1);
                        state
                            .mem_storage_bindings
                            .entry(key.clone())
                            .or_default()
                            .push((id, callback.clone()));
                        id
                    };
                    if with_value {
                        let stored = host.borrow().mem_storage.get(&key).cloned();
                        let value = match stored {
                            Some(text) => Value::String(lua.create_string(&text)?),
                            None => Value::Nil,
                        };
                        callback.call::<()>(value).map_err(mlua::Error::external)?;
                    }
                    let connection = lua.create_table()?;
                    let remove_host = Rc::clone(&host);
                    let remove_key = key.clone();
                    let disconnect = lua.create_function(move |_, _: Value| {
                        if let Some(bindings) = remove_host
                            .borrow_mut()
                            .mem_storage_bindings
                            .get_mut(&remove_key)
                        {
                            bindings.retain(|(bound, _)| *bound != id);
                        }
                        Ok(())
                    })?;
                    connection.set("Disconnect", disconnect.clone())?;
                    connection.set("disconnect", disconnect)?;
                    Ok(Value::Table(connection))
                },
            )
            .ok()
        }
        ("MemStorageService", "Fire") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (_, key, value): (AnyUserData, String, Value)| {
                require_core(&host, "Fire")?;
                if let Value::String(text) = &value {
                    let _ = text.to_str().map(|text| {
                        host.borrow_mut()
                            .mem_storage
                            .insert(key.clone(), text.to_owned());
                    });
                }
                let callbacks: Vec<Function> = {
                    let state = host.borrow();
                    state
                        .mem_storage_bindings
                        .get(&key)
                        .map(|bindings| {
                            bindings
                                .iter()
                                .map(|(_, callback)| callback.clone())
                                .collect()
                        })
                        .unwrap_or_default()
                };
                for callback in callbacks {
                    callback
                        .call::<()>(value.clone())
                        .map_err(mlua::Error::external)?;
                }
                Ok(())
            })
            .ok()
        }
        ("MemStorageService", "Call") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _args: mlua::Variadic<Value>| {
                require_core(&host, "Call")?;
                Ok(Value::Nil)
            })
            .ok()
        }
        ("IXPService", "GetUserLayerLoadingStatus")
        | ("IXPService", "GetCreatorLayerLoadingStatus")
        | ("IXPService", "GetBrowserTrackerLayerLoadingStatus")
        | ("IXPService", "GetUserStatusForLayer")
        | ("IXPService", "GetCreatorStatusForLayer")
        | ("IXPService", "GetBrowserTrackerStatusForLayer") => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            lua.create_function(move |lua, _args: mlua::Variadic<Value>| {
                require_core(&host, &member)?;
                let item =
                    crate::enum_api::item_value(lua, &host, "IXPLoadingStatus", "Initialized")?;
                Ok(Value::UserData(item))
            })
            .ok()
        }
        ("IXPService", "GetUserLayerVariables")
        | ("IXPService", "GetCreatorLayerVariables")
        | ("IXPService", "GetBrowserTrackerLayerVariables") => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            lua.create_function(move |lua, _args: mlua::Variadic<Value>| {
                require_core(&host, &member)?;
                Ok(Value::Table(lua.create_table()?))
            })
            .ok()
        }
        ("IXPService", "GetRegisteredUserLayersToStatus")
        | ("IXPService", "GetRegisteredCreatorLayersToStatus") => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            lua.create_function(move |lua, _args: mlua::Variadic<Value>| {
                require_core(&host, &member)?;
                Ok(Value::Table(lua.create_table()?))
            })
            .ok()
        }
        ("IXPService", "InitializeUserLayers")
        | ("IXPService", "InitializeCreatorLayers")
        | ("IXPService", "ClearUserLayers")
        | ("IXPService", "ClearCreatorLayers")
        | ("IXPService", "LogUserLayerExposure")
        | ("IXPService", "LogCreatorLayerExposure")
        | ("IXPService", "LogBrowserTrackerLayerExposure")
        | ("IXPService", "LogFlagLinkedLayerExposure") => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            lua.create_function(move |_, _args: mlua::Variadic<Value>| {
                require_core(&host, &member)?;
                Ok(())
            })
            .ok()
        }
        ("LinkingService", "RegisterLuaUrl") | ("LinkingService", "RegisterLuaUrlWithPolicy") => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            let policy_argument = member == "RegisterLuaUrlWithPolicy";
            lua.create_function(move |_, args: mlua::Variadic<Value>| {
                require_core(&host, &member)?;
                let mut url: Option<String> = None;
                let mut policy: Option<String> = None;
                let mut callback: Option<mlua::Function> = None;
                for value in args.iter().skip(1) {
                    match value {
                        Value::String(text) if url.is_none() => {
                            url = Some(text.to_string_lossy().to_owned());
                        }
                        Value::String(text) if policy_argument && policy.is_none() => {
                            policy = Some(text.to_string_lossy().to_owned());
                        }
                        Value::Function(function) => callback = Some(function.clone()),
                        Value::Boolean(value) if policy_argument && policy.is_none() => {
                            policy = Some(value.to_string());
                        }
                        Value::Integer(value) if policy_argument && policy.is_none() => {
                            policy = Some(value.to_string());
                        }
                        Value::Number(value) if policy_argument && policy.is_none() => {
                            policy = Some(value.to_string());
                        }
                        _ => {}
                    }
                }
                let Some(url) = url else {
                    return Err(mlua::Error::RuntimeError(format!(
                        "LinkingService.{member} expects a URL pattern"
                    )));
                };
                let registration = crate::host::LuaUrlRegistration {
                    url,
                    policy,
                    has_callback: callback.is_some(),
                };
                host.borrow_mut()
                    .linking_urls
                    .push((registration, callback));
                Ok(true)
            })
            .ok()
        }
        ("AudioFocusService", "GetFocusedContextId") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, "GetFocusedContextId")?;
                // One stable context id: the desktop host has no
                // app-versus-experience audio-focus split yet.
                Ok(1i64)
            })
            .ok()
        }
        ("MessageBusService", "Publish") | ("MessageBusService", "Fire") => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            lua.create_function(move |lua, args: mlua::Variadic<Value>| {
                require_core(&host, &member)?;
                let message = args
                    .get(1)
                    .and_then(|value| value.as_string().map(|text| text.to_string_lossy()));
                let payload = args
                    .get(2)
                    .and_then(|value| match value {
                        Value::Table(table) => Some(table.clone()),
                        _ => None,
                    })
                    .unwrap_or(lua.create_table()?);
                let message = message.ok_or_else(|| {
                    mlua::Error::RuntimeError(format!(
                        "MessageBusService:{member} expects a message id"
                    ))
                })?;
                host.borrow_mut()
                    .published_messages
                    .push_back((message, payload));
                Ok(())
            })
            .ok()
        }
        ("MessageBusService", "SetRequestHandler") => {
            let host = Rc::clone(host);
            lua
                .create_function(
                    move |_,
                          (_, protocol, method, callback): (
                        AnyUserData,
                        String,
                        String,
                        Function,
                    )| {
                        require_core(&host, "SetRequestHandler")?;
                        host.borrow_mut()
                            .protocol_handlers
                            .insert((protocol, method), callback);
                        Ok(())
                    },
                )
                .ok()
        }
        ("MessageBusService", "PublishProtocolMethodRequest") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, args: mlua::Variadic<Value>| {
                require_core(&host, "PublishProtocolMethodRequest")?;
                let protocol = args
                    .get(1)
                    .and_then(|value| value.as_string().map(|text| text.to_string_lossy()))
                    .ok_or_else(|| {
                        mlua::Error::RuntimeError(
                        "MessageBusService:PublishProtocolMethodRequest expects a protocol name"
                            .to_owned(),
                    )
                    })?;
                let method = args
                    .get(2)
                    .and_then(|value| value.as_string().map(|text| text.to_string_lossy()))
                    .ok_or_else(|| {
                        mlua::Error::RuntimeError(
                            "MessageBusService:PublishProtocolMethodRequest expects a method name"
                                .to_owned(),
                        )
                    })?;
                let payload = args
                    .get(3)
                    .and_then(|value| match value {
                        Value::Table(table) => Some(table.clone()),
                        _ => None,
                    })
                    .unwrap_or(lua.create_table()?);
                let message = protocol_message_id(&protocol, &method, false);
                host.borrow_mut()
                    .published_messages
                    .push_back((message.clone(), payload.clone()));
                deliver_message(&host, &message, &payload)?;
                Ok(())
            })
            .ok()
        }
        ("MessageBusService", "PublishProtocolMethodResponse") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, args: mlua::Variadic<Value>| {
                require_core(&host, "PublishProtocolMethodResponse")?;
                let protocol = args
                    .get(1)
                    .and_then(|value| value.as_string().map(|text| text.to_string_lossy()))
                    .ok_or_else(|| {
                        mlua::Error::RuntimeError(
                        "MessageBusService:PublishProtocolMethodResponse expects a protocol name"
                            .to_owned(),
                    )
                    })?;
                let method = args
                    .get(2)
                    .and_then(|value| value.as_string().map(|text| text.to_string_lossy()))
                    .ok_or_else(|| {
                        mlua::Error::RuntimeError(
                            "MessageBusService:PublishProtocolMethodResponse expects a method name"
                                .to_owned(),
                        )
                    })?;
                let payload = args
                    .get(3)
                    .and_then(|value| match value {
                        Value::Table(table) => Some(table.clone()),
                        _ => None,
                    })
                    .unwrap_or(lua.create_table()?);
                if let Some(code) = args.get(4).and_then(Value::as_integer) {
                    let _ = payload.set("responseCode", code);
                }
                let message = protocol_message_id(&protocol, &method, true);
                host.borrow_mut()
                    .published_messages
                    .push_back((message.clone(), payload.clone()));
                deliver_message(&host, &message, &payload)?;
                Ok(())
            })
            .ok()
        }
        ("MessageBusService", "MakeRequest") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, args: mlua::Variadic<Value>| {
                require_core(&host, "MakeRequest")?;
                let protocol = args
                    .get(1)
                    .and_then(|value| value.as_string().map(|text| text.to_string_lossy()))
                    .ok_or_else(|| {
                        mlua::Error::RuntimeError(
                            "MessageBusService:MakeRequest expects a protocol name".to_owned(),
                        )
                    })?;
                let method = args
                    .get(2)
                    .and_then(|value| value.as_string().map(|text| text.to_string_lossy()))
                    .ok_or_else(|| {
                        mlua::Error::RuntimeError(
                            "MessageBusService:MakeRequest expects a method name".to_owned(),
                        )
                    })?;
                let payload = args
                    .get(3)
                    .and_then(|value| match value {
                        Value::Table(table) => Some(table.clone()),
                        _ => None,
                    })
                    .unwrap_or(lua.create_table()?);
                let callback = args.get(4).and_then(|value| match value {
                    Value::Function(function) => Some(function.clone()),
                    _ => None,
                });
                let response_id = protocol_message_id(&protocol, &method, true);
                if let Some(callback) = callback {
                    let connection =
                        subscribe_message(lua, &host, &response_id, callback, true, false)?;
                    drop(connection);
                }
                let request_id = protocol_message_id(&protocol, &method, false);
                host.borrow_mut()
                    .published_messages
                    .push_back((request_id, payload));
                Ok(())
            })
            .ok()
        }
        ("MessageBusService", "GetLast") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, (_, mid): (AnyUserData, String)| {
                require_core(&host, "GetLast")?;
                let payload = host.borrow().last_messages.get(&mid).cloned();
                Ok(match payload {
                    Some(payload) => Value::Table(payload),
                    None => Value::Table(lua.create_table()?),
                })
            })
            .ok()
        }
        ("MessageBusService", "Call") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, _args: mlua::Variadic<Value>| {
                require_core(&host, "Call")?;
                Ok(Value::Table(lua.create_table()?))
            })
            .ok()
        }
        ("MessageBusService", "Subscribe") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, args: mlua::Variadic<Value>| {
                require_core(&host, "Subscribe")?;
                let message = args
                    .get(1)
                    .and_then(|value| value.as_string().map(|text| text.to_string_lossy()))
                    .ok_or_else(|| {
                        mlua::Error::RuntimeError(
                            "MessageBusService:Subscribe expects a message id".to_owned(),
                        )
                    })?;
                let callback = args.get(2).and_then(|value| match value {
                    Value::Function(function) => Some(function.clone()),
                    _ => None,
                });
                let callback = callback.ok_or_else(|| {
                    mlua::Error::RuntimeError(
                        "MessageBusService:Subscribe expects a callback".to_owned(),
                    )
                })?;
                let once = args.get(3).and_then(Value::as_boolean).unwrap_or(false);
                let sticky = args.get(4).and_then(Value::as_boolean).unwrap_or(false);
                Ok(Value::Table(subscribe_message(
                    lua, &host, &message, callback, once, sticky,
                )?))
            })
            .ok()
        }
        ("MessageBusService", "SubscribeToProtocolMethodRequest") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, args: mlua::Variadic<Value>| {
                require_core(&host, "SubscribeToProtocolMethodRequest")?;
                let protocol = args
                    .get(1)
                    .and_then(|value| value.as_string().map(|text| text.to_string_lossy()))
                    .ok_or_else(|| {
                        mlua::Error::RuntimeError(
                            "MessageBusService:SubscribeToProtocolMethodRequest expects a protocol"
                                .to_owned(),
                        )
                    })?;
                let method = args
                    .get(2)
                    .and_then(|value| value.as_string().map(|text| text.to_string_lossy()))
                    .ok_or_else(|| {
                        mlua::Error::RuntimeError(
                            "MessageBusService:SubscribeToProtocolMethodRequest expects a method"
                                .to_owned(),
                        )
                    })?;
                let callback = args.get(3).and_then(|value| match value {
                    Value::Function(function) => Some(function.clone()),
                    _ => None,
                });
                let callback = callback.ok_or_else(|| {
                    mlua::Error::RuntimeError(
                        "MessageBusService:SubscribeToProtocolMethodRequest expects a callback"
                            .to_owned(),
                    )
                })?;
                let once = args.get(4).and_then(Value::as_boolean).unwrap_or(false);
                let sticky = args.get(5).and_then(Value::as_boolean).unwrap_or(false);
                let message = protocol_message_id(&protocol, &method, false);
                Ok(Value::Table(subscribe_message(
                    lua, &host, &message, callback, once, sticky,
                )?))
            })
            .ok()
        }
        ("MessageBusService", "SubscribeToProtocolMethodResponse") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, args: mlua::Variadic<Value>| {
                require_core(&host, "SubscribeToProtocolMethodResponse")?;
                let protocol = args
                    .get(1)
                    .and_then(|value| value.as_string().map(|text| text.to_string_lossy()))
                    .ok_or_else(|| {
                        mlua::Error::RuntimeError(
                        "MessageBusService:SubscribeToProtocolMethodResponse expects a protocol"
                            .to_owned(),
                    )
                    })?;
                let method = args
                    .get(2)
                    .and_then(|value| value.as_string().map(|text| text.to_string_lossy()))
                    .ok_or_else(|| {
                        mlua::Error::RuntimeError(
                            "MessageBusService:SubscribeToProtocolMethodResponse expects a method"
                                .to_owned(),
                        )
                    })?;
                let callback = args.get(3).and_then(|value| match value {
                    Value::Function(function) => Some(function.clone()),
                    _ => None,
                });
                let callback = callback.ok_or_else(|| {
                    mlua::Error::RuntimeError(
                        "MessageBusService:SubscribeToProtocolMethodResponse expects a callback"
                            .to_owned(),
                    )
                })?;
                let once = args.get(4).and_then(Value::as_boolean).unwrap_or(false);
                let sticky = args.get(5).and_then(Value::as_boolean).unwrap_or(false);
                let message = protocol_message_id(&protocol, &method, true);
                Ok(Value::Table(subscribe_message(
                    lua, &host, &message, callback, once, sticky,
                )?))
            })
            .ok()
        }
        ("MessageBusService", "GetProtocolMethodRequestMessageId") => {
            let host = Rc::clone(host);
            lua.create_function(
                move |_, (_, protocol, method): (AnyUserData, String, String)| {
                    require_core(&host, "GetProtocolMethodRequestMessageId")?;
                    Ok(protocol_message_id(&protocol, &method, false))
                },
            )
            .ok()
        }
        ("MessageBusService", "GetProtocolMethodResponseMessageId") => {
            let host = Rc::clone(host);
            lua.create_function(
                move |_, (_, protocol, method): (AnyUserData, String, String)| {
                    require_core(&host, "GetProtocolMethodResponseMessageId")?;
                    Ok(protocol_message_id(&protocol, &method, true))
                },
            )
            .ok()
        }
        ("MessageBusService", "GetMessageId") => {
            let host = Rc::clone(host);
            lua.create_function(
                move |_, (_, namespace, name): (AnyUserData, String, String)| {
                    require_core(&host, "GetMessageId")?;
                    Ok(format!("{namespace}.{name}"))
                },
            )
            .ok()
        }
        ("ScriptContext", "AddCoreScriptLocal") => {
            let host = Rc::clone(host);
            lua.create_function(
                move |lua, (this, name, parent): (AnyUserData, String, Value)| {
                    require_core(&host, "AddCoreScriptLocal")?;
                    let _ = this;
                    let parent = instance_argument(&parent, "AddCoreScriptLocal", 2)?;
                    let script =
                        crate::corescript::add_core_script_local(lua, &host, &name, &parent)?;
                    Ok(match script {
                        Some(script) => Value::UserData(crate::instance_api::instance_value(
                            lua, &host, &script,
                        )?),
                        None => Value::Nil,
                    })
                },
            )
            .ok()
        }
        _ => None,
    }
}

/// Host-computed members of core services.
pub(crate) fn property(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    key: &str,
) -> Result<Option<Value>, ScriptError> {
    let class = instance.class_name();
    let class = if class == "CloudLocalizationTable" {
        "LocalizationTable"
    } else {
        class
    };
    let metadata = host.borrow().metadata.clone();
    if is_a(metadata.as_ref(), class, "DataModel") && key == "IsSFFlagsLoaded" {
        if !host.borrow().is_core_script_current() {
            return Ok(None);
        }
        return Ok(Some(Value::Boolean(host.borrow().flags.loaded())));
    }
    if class == "DataModel" && matches!(key, "GameId" | "PlaceId") {
        return Ok(Some(Value::Integer(0)));
    }
    if class == "DataModel" && matches!(key, "JobId" | "PrivateServerId") {
        return Ok(Some(Value::String(lua.create_string("")?)));
    }
    if class == "ContentProvider" && key == "BaseUrl" {
        return Ok(Some(Value::String(
            lua.create_string("https://www.roblox.com")?,
        )));
    }
    if class == "LocalizationService" {
        let state = host.borrow();
        let value = match key {
            "RobloxLocaleId" => Some(
                state
                    .forced_play_mode_locale
                    .clone()
                    .unwrap_or_else(|| state.locale.clone()),
            ),
            "SystemLocaleId" => Some(state.system_locale.clone()),
            "RobloxForcePlayModeRobloxLocaleId"
            | "RobloxForcePlayModeGameLocaleId"
            | "ForcePlayModeGameLocaleId" => state.forced_play_mode_locale.clone(),
            "GameSourceLanguageId" => Some("en-us".to_owned()),
            _ => None,
        };
        if let Some(value) = value {
            return Ok(Some(Value::String(lua.create_string(&value)?)));
        }
    }
    if class == "LocalizationTable" && key == "Contents" {
        let contents = contents_for(host, instance);
        return Ok(Some(Value::String(lua.create_string(&contents)?)));
    }
    if class == "LocalizationTable" && key == "SourceLocaleId" {
        let locale = match instance.get_property("SourceLocaleId") {
            Some(Variant::String(locale)) if !locale.is_empty() => locale,
            _ => "en-us".to_owned(),
        };
        return Ok(Some(Value::String(lua.create_string(&locale)?)));
    }
    if class == "AvatarChatService" {
        if !host.borrow().is_core_script_current() {
            return Ok(None);
        }
        // The avatar-chat rollout state for an offline desktop client: no
        // feature bits, but the client-resolution phase has completed so the
        // voice manager does not wait for a fetch.
        let value = match key {
            "ClientFeatures" | "ServerFeatures" => Some(Value::Integer(0)),
            "ClientFeaturesInitialized" => Some(Value::Boolean(true)),
            _ => None,
        };
        if let Some(value) = value {
            return Ok(Some(value));
        }
    }
    if class == "Player" && key == "LocaleId" {
        let locale = match instance.get_property("LocaleId") {
            Some(Variant::String(locale)) if !locale.is_empty() => locale,
            _ => host.borrow().locale.clone(),
        };
        return Ok(Some(Value::String(lua.create_string(&locale)?)));
    }
    Ok(None)
}

/// Writes a localization member the reflected property path cannot express.
///
/// Returns whether the write was handled.
pub(crate) fn write_property(
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    name: &str,
    value: &Value,
) -> Result<bool, ScriptError> {
    let class = instance.class_name();
    let class = if class == "CloudLocalizationTable" {
        "LocalizationTable"
    } else {
        class
    };
    match (class, name) {
        (
            "LocalizationService",
            "RobloxForcePlayModeRobloxLocaleId"
            | "RobloxForcePlayModeGameLocaleId"
            | "ForcePlayModeGameLocaleId",
        ) => {
            if !host.borrow().is_core_script_current() {
                return Err(ScriptError::NotPermitted {
                    class: class.to_owned(),
                    member: name.to_owned(),
                });
            }
            let forced = match value {
                Value::String(text) => Some(normalize_locale(
                    &text
                        .to_str()
                        .map_err(|error| ScriptError::Lua(error.to_string()))?,
                )),
                Value::Nil => None,
                _ => {
                    return Err(ScriptError::InvalidPropertyType {
                        property: name.to_owned(),
                        expected: "string or nil",
                    });
                }
            };
            host.borrow_mut().forced_play_mode_locale = forced;
            Ok(true)
        }
        ("LocalizationTable", "SourceLocaleId") => {
            let locale = match value {
                Value::String(text) => normalize_locale(
                    &text
                        .to_str()
                        .map_err(|error| ScriptError::Lua(error.to_string()))?,
                ),
                _ => {
                    return Err(ScriptError::InvalidPropertyType {
                        property: name.to_owned(),
                        expected: "string",
                    });
                }
            };
            instance
                .load_property("SourceLocaleId", Variant::String(locale))
                .map_err(|error| ScriptError::Lua(error.to_string()))?;
            Ok(true)
        }
        ("LocalizationTable", "Contents") => {
            if let Value::String(text) = value {
                let text = text
                    .to_str()
                    .map_err(|error| ScriptError::Lua(error.to_string()))?;
                let entries = entries_from_contents(&text).map_err(|error| {
                    ScriptError::Lua(format!("LocalizationTable.Contents: {error}"))
                })?;
                host.borrow_mut()
                    .localization_tables
                    .insert(instance.referent(), std::rc::Rc::new(entries));
            }
            // The reflected write below still stores the string on the instance.
            Ok(false)
        }
        _ => Ok(false),
    }
}

/// The entries of one table, parsing `Contents` on first use.
fn localization_entries_for(
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
) -> Vec<LocalizationEntry> {
    let referent = instance.referent();
    if let Some(entries) = host.borrow().localization_tables.get(&referent) {
        return entries.as_ref().clone();
    }
    let entries = instance
        .get_property("Contents")
        .and_then(|value| match value {
            Variant::String(contents) => Some(contents),
            _ => None,
        })
        .and_then(|contents| entries_from_contents(&contents).ok())
        .unwrap_or_default();
    host.borrow_mut()
        .localization_tables
        .insert(referent, std::rc::Rc::new(entries.clone()));
    entries
}

/// Stores entries and mirrors them into the instance's `Contents` property.
fn persist_entries(
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    entries: &[LocalizationEntry],
) -> mlua::Result<()> {
    let contents = contents_from_entries(entries);
    instance
        .load_property("Contents", Variant::String(contents))
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    host.borrow_mut()
        .localization_tables
        .insert(instance.referent(), std::rc::Rc::new(entries.to_vec()));
    Ok(())
}

/// The serialized contents of one table.
fn contents_for(host: &Rc<RefCell<HostState>>, instance: &Instance) -> String {
    if let Some(entries) = host.borrow().localization_tables.get(&instance.referent()) {
        return contents_from_entries(entries);
    }
    match instance.get_property("Contents") {
        Some(Variant::String(contents)) => contents,
        _ => String::new(),
    }
}

/// The source locale of one table.
fn source_locale(instance: &Instance) -> String {
    match instance.get_property("SourceLocaleId") {
        Some(Variant::String(locale)) if !locale.is_empty() => normalize_locale(&locale),
        _ => "en-us".to_owned(),
    }
}

/// Finds every `LocalizationTable` under the `LocalizationService`.
fn service_localization_tables(host: &Rc<RefCell<HostState>>) -> Vec<Instance> {
    let data_model = host.borrow().data_model.clone();
    let Ok(Some(service)) = data_model.get_service("LocalizationService") else {
        return Vec::new();
    };
    service
        .descendants()
        .into_iter()
        .filter(|instance| instance.class_name() == "LocalizationTable")
        .collect()
}

/// A translator over every table under `LocalizationService`.
fn service_translator(host: &Rc<RefCell<HostState>>, locale: &str) -> Translator {
    let mut entries = Vec::new();
    for table in service_localization_tables(host) {
        entries.extend(localization_entries_for(host, &table));
    }
    Translator::new(locale, "en-us", entries)
}

/// A player's locale, falling back to the service locale.
fn player_locale(host: &Rc<RefCell<HostState>>, player: &Instance) -> String {
    match player.get_property("LocaleId") {
        Some(Variant::String(locale)) if !locale.is_empty() => normalize_locale(&locale),
        _ => host.borrow().locale.clone(),
    }
}

fn instance_argument(value: &Value, member: &str, position: usize) -> mlua::Result<Instance> {
    match value {
        Value::UserData(userdata) if userdata.is::<InstanceData>() => {
            Ok(userdata.borrow::<InstanceData>()?.instance.clone())
        }
        other => Err(mlua::Error::RuntimeError(format!(
            "invalid argument #{position} to '{member}' (Instance expected, got {})",
            other.type_name()
        ))),
    }
}

fn get_flag(host: &Rc<RefCell<HostState>>, name: &str) -> Option<bool> {
    let mut state = host.borrow_mut();
    match state.flags.effective(name) {
        Some(FlagValue::Bool(value)) => Some(value),
        Some(_) => None,
        None => {
            if let Some(text) = state.flags.report_missing(name) {
                state.output.push(crate::OutputRecord {
                    kind: crate::OutputKind::Warn,
                    text,
                });
            }
            None
        }
    }
}

fn get_int(host: &Rc<RefCell<HostState>>, name: &str) -> Option<i64> {
    let mut state = host.borrow_mut();
    match state.flags.effective(name) {
        Some(FlagValue::Int(value)) => Some(value),
        Some(_) => None,
        None => {
            if let Some(text) = state.flags.report_missing(name) {
                state.output.push(crate::OutputRecord {
                    kind: crate::OutputKind::Warn,
                    text,
                });
            }
            None
        }
    }
}

fn get_string(host: &Rc<RefCell<HostState>>, name: &str) -> Option<String> {
    let mut state = host.borrow_mut();
    match state.flags.effective(name) {
        Some(FlagValue::String(value)) => Some(value),
        Some(_) => None,
        None => {
            if let Some(text) = state.flags.report_missing(name) {
                state.output.push(crate::OutputRecord {
                    kind: crate::OutputKind::Warn,
                    text,
                });
            }
            None
        }
    }
}

/// A translator object: a plain table with `LocaleId` and the documented
/// methods, matching how the core scripts call it.
fn translator_table(lua: &Lua, translator: Translator) -> mlua::Result<mlua::Table> {
    let table = lua.create_table()?;
    table.set("LocaleId", translator.locale_id().to_owned())?;
    let format_translator = translator.clone();
    table.set(
        "FormatByKey",
        lua.create_function(
            move |_, (_, key, args): (Value, String, Option<mlua::Table>)| {
                let args = format_args(args.as_ref())?;
                Ok(format_translator.format_by_key(&key, &args))
            },
        )?,
    )?;
    let translate_translator = translator.clone();
    table.set(
        "Translate",
        lua.create_function(
            move |_, (_, context, text): (Value, Option<Value>, String)| {
                Ok(translate_translator
                    .translate(context_string(context.as_ref()).as_deref(), &text))
            },
        )?,
    )?;
    let roblox_translator = translator;
    table.set(
        "RobloxOnlyTranslate",
        lua.create_function(
            move |_, (_, context, text): (Value, Option<Value>, String)| {
                Ok(roblox_translator.translate(context_string(context.as_ref()).as_deref(), &text))
            },
        )?,
    )?;
    Ok(table)
}

/// The translation context of a `Translate` call.
///
/// The documented context is an `Instance` (or nil); the entry tables our
/// translator serves match on a string context, and a plain string remains
/// accepted for callers that pass one.
fn context_string(context: Option<&Value>) -> Option<String> {
    match context {
        Some(Value::String(text)) => text.to_str().ok().map(|text| text.to_owned()),
        _ => None,
    }
}

/// Converts a Lua argument table to [`FormatArgs`].
fn format_args(args: Option<&mlua::Table>) -> mlua::Result<FormatArgs> {
    let Some(args) = args else {
        return Ok(FormatArgs::new());
    };
    let mut positional = std::collections::BTreeMap::new();
    let mut format = FormatArgs::new();
    for pair in args.clone().pairs::<Value, Value>() {
        let (key, value) = pair?;
        let text = value.to_string()?;
        match key {
            Value::Integer(index) if index >= 1 => {
                positional.insert(index as usize, text);
            }
            Value::Number(number) if number >= 1.0 => {
                positional.insert(number.round() as usize, text);
            }
            Value::String(name) => {
                format.named.insert(name.to_str()?.to_owned(), text);
            }
            _ => {}
        }
    }
    if let Some(max) = positional.keys().next_back().copied() {
        format.positional.resize(max, String::new());
        for (index, text) in positional {
            if (1..=max).contains(&index) {
                format.positional[index - 1] = text;
            }
        }
    }
    Ok(format)
}

/// Builds the Lua array `LocalizationTable:GetEntries` returns.
fn entries_table(lua: &Lua, entries: &[LocalizationEntry]) -> mlua::Result<mlua::Table> {
    let array = lua.create_table()?;
    for (index, entry) in entries.iter().enumerate() {
        let item = lua.create_table()?;
        item.set("Key", entry.key.clone())?;
        item.set("Source", entry.source.clone())?;
        if let Some(context) = &entry.context {
            item.set("Context", context.clone())?;
        }
        if let Some(example) = &entry.example {
            item.set("Example", example.clone())?;
        }
        let values = lua.create_table()?;
        for (locale, text) in &entry.values {
            values.set(locale.clone(), text.clone())?;
        }
        item.set("Values", values)?;
        array.raw_set(index + 1, item)?;
    }
    Ok(array)
}

fn localization_entries(value: &Value) -> mlua::Result<Vec<LocalizationEntry>> {
    let Value::Table(array) = value else {
        return Err(mlua::Error::RuntimeError(
            "SetEntries expects a table".to_owned(),
        ));
    };
    let mut entries = Vec::new();
    for item in array.sequence_values::<mlua::Table>() {
        let item = item?;
        let entry = LocalizationEntry {
            key: item.get::<Option<String>>("Key")?.unwrap_or_default(),
            source: item.get::<Option<String>>("Source")?.unwrap_or_default(),
            context: item.get::<Option<String>>("Context")?,
            example: item.get::<Option<String>>("Example")?,
            values: match item.get::<Option<mlua::Table>>("Values")? {
                Some(values) => {
                    let mut map = std::collections::BTreeMap::new();
                    for pair in values.pairs::<String, String>() {
                        let (locale, text) = pair?;
                        map.insert(normalize_locale(&locale), text);
                    }
                    map
                }
                None => std::collections::BTreeMap::new(),
            },
        };
        entries.push(entry);
    }
    Ok(entries)
}
