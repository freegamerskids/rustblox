//! `TextChatService`, `TextChannel` and the text-chat message pipeline.
//!
//! The host implements the engine half of Roblox's text-chat API: default
//! `RBXGeneral`/`RBXSystem` channels, the configuration objects the in-
//! experience chat UI reads, client sends, server delivery gating and the
//! `MessageReceived` events. The offline session has no text-filter backend,
//! so a message passes through unchanged with
//! `Enum.TextChatMessageStatus.Success`; the record still carries the status
//! the online path would report.
//!
//! The network boundary is [`crate::NetworkService`]: a client send becomes a
//! [`crate::ChatMessageData`] record, and the server delivers one record per
//! allowed `TextSource`. No Roblox wire signal is invented.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, MultiValue, Value};
use rbx_dom::Instance;
use rbx_variant::{EnumValue, Ref, Variant};

use crate::ScriptContextKind;
use crate::error::ScriptError;
use crate::host::{HostState, is_a};
use crate::instance_api::{self, InstanceData};
use crate::net::ChatMessageData;
use crate::signal_api;

/// The numeric `Enum.TextChatMessageStatus.Success` value.
const STATUS_SUCCESS: u32 = 2;
/// The numeric `Enum.TextChatMessageStatus.MessageTooLong` value.
const STATUS_MESSAGE_TOO_LONG: u32 = 8;

/// Prefix added to simulated Unix timestamps so the chat UI formats a modern
/// date while the host clock stays deterministic.
const TIMESTAMP_EPOCH_MS: i64 = 1_700_000_000_000;

/// The classes the engine creates under `TextChatService` before the chat UI
/// reads their properties.
pub(crate) const CONFIGURATION_CLASSES: [&str; 4] = [
    "ChatWindowConfiguration",
    "ChatInputBarConfiguration",
    "BubbleChatConfiguration",
    "ChannelTabsConfiguration",
];

/// Per-context text-chat engine state.
#[derive(Default)]
pub(crate) struct ChatRuntime {
    next_message: u64,
    timestamps: HashMap<Ref, i64>,
    configurations_for: Option<Ref>,
    /// Properties a callback explicitly wrote on a returned
    /// `TextChatMessageProperties`; creation defaults are not overrides.
    pub(crate) written_properties: std::collections::HashSet<(Ref, String)>,
}

/// The prebuilt member functions behind the text-chat classes.
pub(crate) fn install(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let mut methods: HashMap<&'static str, mlua::Function> = HashMap::new();

    methods.insert(
        "SendAsync",
        lua.create_function(
            |lua, (this, message, metadata): (AnyUserData, String, Option<String>)| {
                let (channel, host) = instance_self(&this)?;
                let metadata = metadata.unwrap_or_default();
                let message = send_async(lua, &host, &channel, message, metadata)?;
                Ok(Value::UserData(instance_api::instance_value(
                    lua, &host, &message,
                )?))
            },
        )?,
    );
    methods.insert(
        "DisplaySystemMessage",
        lua.create_function(
            |lua, (this, message, metadata): (AnyUserData, String, Option<String>)| {
                let (channel, host) = instance_self(&this)?;
                let metadata = metadata.unwrap_or_default();
                let message = display_system_message(lua, &host, &channel, message, metadata)?;
                Ok(Value::UserData(instance_api::instance_value(
                    lua, &host, &message,
                )?))
            },
        )?,
    );
    methods.insert(
        "AddUserAsync",
        lua.create_function(|lua, (this, user_id): (AnyUserData, Value)| {
            let (channel, host) = instance_self(&this)?;
            let user_id = number_argument(&user_id)?;
            let (source, created) = add_user(&host, &channel, user_id)?;
            let value = instance_api::instance_value(lua, &host, &source)?;
            Ok((Value::UserData(value), Value::Boolean(created)))
        })?,
    );
    methods.insert(
        "SetDirectChatRequester",
        lua.create_function(|_, (this, requester): (AnyUserData, AnyUserData)| {
            let (channel, host) = instance_self(&this)?;
            let (requester, _) = instance_self(&requester)?;
            if !requester.is_a("Player") {
                return Err(mlua::Error::RuntimeError(
                    "SetDirectChatRequester expects a Player".to_owned(),
                ));
            }
            channel
                .load_property(
                    "DirectChatRequester",
                    Variant::Ref(Some(requester.referent())),
                )
                .map_err(|error| mlua::Error::from(ScriptError::from(error)))?;
            let _ = host;
            Ok(())
        })?,
    );
    methods.insert(
        "SendInternalAsync",
        lua.create_function(
            |lua, (this, message, metadata): (AnyUserData, String, Option<String>)| {
                let (channel, host) = instance_self(&this)?;
                let metadata = metadata.unwrap_or_default();
                let message = send_async(lua, &host, &channel, message, metadata)?;
                Ok(Value::UserData(instance_api::instance_value(
                    lua, &host, &message,
                )?))
            },
        )?,
    );
    methods.insert(
        "SendDictatedSpeechAsync",
        lua.create_function(|lua, (this, message): (AnyUserData, String)| {
            let (channel, host) = instance_self(&this)?;
            let message = send_async(lua, &host, &channel, message, String::new())?;
            Ok(Value::UserData(instance_api::instance_value(
                lua, &host, &message,
            )?))
        })?,
    );
    methods.insert(
        "SendPresetAsync",
        lua.create_function(|lua, (this, message): (AnyUserData, String)| {
            let (channel, host) = instance_self(&this)?;
            let message = send_async(lua, &host, &channel, message, String::new())?;
            Ok(Value::UserData(instance_api::instance_value(
                lua, &host, &message,
            )?))
        })?,
    );
    methods.insert(
        "DisplayBubble",
        lua.create_function(
            |lua, (this, adornee, message): (AnyUserData, AnyUserData, String)| {
                let (service, host) = instance_self(&this)?;
                let (adornee, _) = instance_self(&adornee)?;
                display_bubble(lua, &host, &service, &adornee, message)
                    .map(|_| ())
                    .map_err(mlua::Error::from)
            },
        )?,
    );
    methods.insert(
        "SetAbsolutePosition",
        lua.create_function(|lua, (this, value): (AnyUserData, Value)| {
            set_configuration_vector(lua, &this, "AbsolutePosition", &value)
                .map_err(mlua::Error::from)
        })?,
    );
    methods.insert(
        "SetAbsoluteSize",
        lua.create_function(|lua, (this, value): (AnyUserData, Value)| {
            set_configuration_vector(lua, &this, "AbsoluteSize", &value).map_err(mlua::Error::from)
        })?,
    );
    methods.insert(
        "DeriveNewMessageProperties",
        lua.create_function(|lua, this: AnyUserData| {
            let (_, host) = instance_self(&this)?;
            let dom = host.borrow().dom.clone();
            let properties = dom
                .create_for_load("ChatWindowMessageProperties")
                .map_err(|error| mlua::Error::from(ScriptError::from(error)))?;
            let _ = properties.load_property(
                "FontFace",
                Variant::Font(rbx_variant::Font {
                    family: "rbxasset://fonts/families/GothamSSm.json".to_owned(),
                    weight: 400,
                    style: rbx_variant::FontStyle::Normal,
                    cached_face_id: None,
                }),
            );
            Ok(Value::UserData(instance_api::instance_value(
                lua,
                &host,
                &properties,
            )?))
        })?,
    );
    methods.insert(
        "CanUserChatAsync",
        lua.create_function(|_, (_this, _user): (AnyUserData, Value)| Ok(true))?,
    );
    methods.insert(
        "CanUsersChatAsync",
        lua.create_function(|_, (_this, _from, _to): (AnyUserData, Value, Value)| Ok(true))?,
    );
    // The legacy `Chat` service wrappers. `Chat`/`ChatLocal` fire `Chatted`
    // and render the message through the native text-chat bubble surface;
    // the filter wrappers return the input because this client has no remote
    // text filter over its local loopback chat.
    for name in ["Chat", "ChatLocal"] {
        methods.insert(
            name,
            lua.create_function(
                move |lua, (this, adornee, message, color): (AnyUserData, Value, Value, Value)| {
                    let (_service, host) = instance_self(&this)?;
                    let adornee = match adornee {
                        Value::UserData(userdata) => userdata
                            .borrow::<InstanceData>()
                            .map_err(|_| {
                                mlua::Error::RuntimeError(format!(
                                    "invalid argument #1 to '{name}' (Instance expected)"
                                ))
                            })?
                            .instance
                            .clone(),
                        other => {
                            return Err(mlua::Error::RuntimeError(format!(
                                "invalid argument #1 to '{name}' (Instance expected, got {})",
                                other.type_name()
                            )));
                        }
                    };
                    let message = match message {
                        Value::String(text) => text
                            .to_str()
                            .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?
                            .to_string(),
                        other => {
                            return Err(mlua::Error::RuntimeError(format!(
                                "invalid argument #2 to '{name}' (string expected, got {})",
                                other.type_name()
                            )));
                        }
                    };
                    let color = match color {
                        Value::Nil => 0,
                        value => value
                            .as_userdata()
                            .and_then(|userdata| {
                                userdata
                                    .borrow::<crate::enum_api::EnumItemData>()
                                    .ok()
                                    .map(|item| item.value)
                            })
                            .ok_or_else(|| {
                                mlua::Error::RuntimeError(format!(
                                    "invalid argument #3 to '{name}' (ChatColor expected)"
                                ))
                            })?,
                    };
                    if let Some(service) = find_service(&host, "TextChatService") {
                        display_bubble(lua, &host, &service, &adornee, message.clone())
                            .map_err(mlua::Error::from)?;
                    }
                    crate::signal_api::fire_named(
                        lua,
                        &host,
                        this.borrow::<InstanceData>()
                            .map_err(|_| {
                                mlua::Error::RuntimeError(format!(
                                    "invalid argument to '{name}' (Chat expected)"
                                ))
                            })?
                            .instance
                            .referent(),
                        "Chatted",
                        vec![
                            Value::UserData(crate::instance_api::instance_value(
                                lua, &host, &adornee,
                            )?),
                            Value::String(lua.create_string(&message)?),
                            crate::anim_api::enum_item_for_value(lua, &host, "ChatColor", color)?,
                        ],
                    )
                    .map_err(mlua::Error::from)?;
                    Ok(())
                },
            )?,
        );
    }
    for name in [
        "FilterStringAsync",
        "FilterStringForBroadcast",
        "FilterStringForPlayerAsync",
    ] {
        methods.insert(
            name,
            lua.create_function(move |_, args: MultiValue| {
                let values = args.into_vec();
                if values.is_empty() {
                    return Err(mlua::Error::RuntimeError(format!(
                        "{name} expects a Chat receiver"
                    )));
                }
                let text = match values.get(1) {
                    Some(Value::String(text)) => text.clone(),
                    _ => {
                        return Err(mlua::Error::RuntimeError(format!(
                            "invalid argument #1 to '{name}' (string expected)"
                        )));
                    }
                };
                Ok(Value::String(text))
            })?,
        );
    }
    methods.insert(
        "RegisterChatCallback",
        lua.create_function(
            |_, (this, callback_type, callback): (AnyUserData, Value, Function)| {
                let (_, host) = instance_self(&this)?;
                let kind = callback_type_value(&callback_type).ok_or_else(|| {
                    mlua::Error::RuntimeError(
                        "invalid argument #1 to 'RegisterChatCallback' (ChatCallbackType expected)"
                            .to_owned(),
                    )
                })?;
                if kind == 17 && host.borrow().kind == ScriptContextKind::Client {
                    return Err(mlua::Error::RuntimeError(
                        "OnServerReceivingMessage can only be registered on the server".to_owned(),
                    ));
                }
                if kind != 17 && host.borrow().kind == ScriptContextKind::Server {
                    return Err(mlua::Error::RuntimeError(
                        "this chat callback can only be registered on the client".to_owned(),
                    ));
                }
                host.borrow_mut().chat_callbacks.insert(kind, callback);
                Ok(())
            },
        )?,
    );
    methods.insert(
        "InvokeChatCallback",
        lua.create_function(|_, args: MultiValue| {
            let mut values = args.into_vec();
            if values.is_empty() {
                return Err(mlua::Error::RuntimeError(
                    "InvokeChatCallback expects a Chat receiver".to_owned(),
                ));
            }
            let this = match values.remove(0) {
                Value::UserData(userdata) => userdata,
                other => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "InvokeChatCallback expects a Chat receiver, got {}",
                        other.type_name()
                    )));
                }
            };
            let (_, host) = instance_self(&this)?;
            let callback_type = values.first().cloned().unwrap_or(Value::Nil);
            let kind = callback_type_value(&callback_type).ok_or_else(|| {
                mlua::Error::RuntimeError(
                    "invalid argument #1 to 'InvokeChatCallback' (ChatCallbackType expected)"
                        .to_owned(),
                )
            })?;
            let callback = host.borrow().chat_callbacks.get(&kind).cloned();
            let Some(callback) = callback else {
                return Err(mlua::Error::RuntimeError(format!(
                    "no chat callback is registered for ChatCallbackType {kind}"
                )));
            };
            let arguments = MultiValue::from_vec(values.drain(1..).collect());
            let result = callback.call::<MultiValue>(arguments)?;
            Ok(result)
        })?,
    );
    methods.insert(
        "SetBubbleChatSettings",
        lua.create_function(|_, (this, settings): (AnyUserData, Value)| {
            let (_, host) = instance_self(&this)?;
            if host.borrow().kind != ScriptContextKind::Client {
                return Err(mlua::Error::RuntimeError(
                    "SetBubbleChatSettings can only be called on the client".to_owned(),
                ));
            }
            if !matches!(settings, Value::Table(_)) {
                return Err(mlua::Error::RuntimeError(
                    "invalid argument #1 to 'SetBubbleChatSettings' (table expected)".to_owned(),
                ));
            }
            // The native bubble surface has no configurable settings, so a
            // validated call changes nothing.
            Ok(())
        })?,
    );
    methods.insert(
        "CanUsersDirectChatAsync",
        lua.create_function(|lua, (_this, _from, users): (AnyUserData, Value, Value)| {
            let table = lua.create_table()?;
            let count = match &users {
                Value::Table(table) => table.raw_len().min(16),
                _ => 0,
            };
            for index in 1..=count {
                table.raw_set(index, true)?;
            }
            Ok(table)
        })?,
    );
    methods.insert(
        "GetChatGroupsAsync",
        lua.create_function(|lua, _: AnyUserData| lua.create_table())?,
    );
    methods.insert(
        "GetPresetsAsync",
        lua.create_function(|lua, _: AnyUserData| lua.create_table())?,
    );
    methods.insert(
        "GetTextChannelWindows",
        lua.create_function(|lua, _: AnyUserData| lua.create_table())?,
    );
    methods.insert(
        "ChatIsLoaded",
        lua.create_function(|_, _: AnyUserData| Ok(()))?,
    );
    methods.insert(
        "IsProtectedChatEnabled",
        lua.create_function(|_, _: AnyUserData| Ok(false))?,
    );
    methods.insert(
        "HasAllocatedUniverseChatContext",
        lua.create_function(|_, (_this, _context): (AnyUserData, Option<String>)| Ok(false))?,
    );
    methods.insert(
        "GetChatableUserCountAsync",
        lua.create_function(
            |_, (_this, _user, _context): (AnyUserData, Value, Option<String>)| Ok(1),
        )?,
    );
    methods.insert(
        "SendEnableChatButtonClicked",
        lua.create_function(|_, _: AnyUserData| Ok(()))?,
    );
    methods.insert(
        "SendEnableChatButtonShown",
        lua.create_function(|_, _: AnyUserData| Ok(()))?,
    );
    methods.insert(
        "SendExpChatLoadSuccess",
        lua.create_function(|_, _: MultiValue| Ok(()))?,
    );
    methods.insert(
        "SendExpChatMessageClientRendered",
        lua.create_function(|_, _: MultiValue| Ok(()))?,
    );
    methods.insert(
        "SendExpChatWindowScroll",
        lua.create_function(|_, _: MultiValue| Ok(()))?,
    );
    methods.insert(
        "SendExpChatWindowStatusChange",
        lua.create_function(|_, _: MultiValue| Ok(()))?,
    );
    methods.insert(
        "SendTextChatCommandClientSent",
        lua.create_function(|_, _: MultiValue| Ok(()))?,
    );
    methods.insert(
        "SendUniverseChatMessageAsync",
        lua.create_function(|_, _: MultiValue| Ok(Value::Nil))?,
    );
    methods.insert(
        "SendUniverseChatPresetAsync",
        lua.create_function(|_, _: MultiValue| Ok(Value::Nil))?,
    );
    methods.insert(
        "SendDictatedSpeechUniverseChatAsync",
        lua.create_function(|_, _: MultiValue| Ok(Value::Nil))?,
    );
    methods.insert(
        "setModerationModeEnabled",
        lua.create_function(|_, _: MultiValue| Ok(false))?,
    );

    host.borrow_mut().functions.textchat_methods.extend(methods);
    Ok(())
}

/// The member function for an instance, when `key` is a text-chat method.
pub(crate) fn member_function(
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    key: &str,
) -> Option<mlua::Function> {
    let class = instance.class_name();
    let allowed = match class {
        "Chat" => matches!(
            key,
            "CanUserChatAsync"
                | "CanUsersChatAsync"
                | "Chat"
                | "ChatLocal"
                | "FilterStringAsync"
                | "FilterStringForBroadcast"
                | "FilterStringForPlayerAsync"
                | "InvokeChatCallback"
                | "RegisterChatCallback"
                | "SetBubbleChatSettings"
        ),
        "TextChannel" => matches!(
            key,
            "SendAsync"
                | "DisplaySystemMessage"
                | "AddUserAsync"
                | "SetDirectChatRequester"
                | "SendInternalAsync"
                | "SendDictatedSpeechAsync"
                | "SendPresetAsync"
        ),
        "TextChatService" => matches!(
            key,
            "DisplayBubble"
                | "CanUserChatAsync"
                | "CanUsersChatAsync"
                | "CanUsersDirectChatAsync"
                | "GetChatGroupsAsync"
                | "GetPresetsAsync"
                | "GetTextChannelWindows"
                | "ChatIsLoaded"
                | "IsProtectedChatEnabled"
                | "HasAllocatedUniverseChatContext"
                | "GetChatableUserCountAsync"
                | "SendEnableChatButtonClicked"
                | "SendEnableChatButtonShown"
                | "SendExpChatLoadSuccess"
                | "SendExpChatMessageClientRendered"
                | "SendExpChatWindowScroll"
                | "SendExpChatWindowStatusChange"
                | "SendTextChatCommandClientSent"
                | "SendUniverseChatMessageAsync"
                | "SendUniverseChatPresetAsync"
                | "SendDictatedSpeechUniverseChatAsync"
                | "setModerationModeEnabled"
        ),
        "ChatWindowConfiguration" => key == "DeriveNewMessageProperties",
        "ChannelTabsConfiguration" => matches!(key, "SetAbsolutePosition" | "SetAbsoluteSize"),
        _ => false,
    };
    if !allowed {
        return None;
    }
    host.borrow().functions.textchat_methods.get(key).cloned()
}

/// Stores a `ChannelTabsConfiguration` rectangle reported by the channel bar.
fn set_configuration_vector(
    lua: &Lua,
    this: &AnyUserData,
    name: &'static str,
    value: &Value,
) -> Result<(), ScriptError> {
    let (configuration, host) = instance_self(this).map_err(ScriptError::from)?;
    if configuration.class_name() != "ChannelTabsConfiguration" {
        return Err(ScriptError::Lua(format!(
            "{name} expects a ChannelTabsConfiguration"
        )));
    }
    let variant =
        crate::convert::lua_to_variant(lua, &host, value, Some(rbx_variant::VariantType::Vector2))?;
    configuration.load_property(name, variant)?;
    crate::host::flush(lua, &host)?;
    Ok(())
}

/// Host-computed properties of the text-chat classes.
pub(crate) fn property(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    key: &str,
) -> Result<Option<Value>, ScriptError> {
    let class = instance.class_name();
    if class == "TextChatService" {
        if host.borrow().kind == crate::ScriptContextKind::Client {
            ensure_configurations(host, instance)?;
        } else {
            ensure_default_channels(host, instance)?;
        }
        return Ok(None);
    }
    match (class, key) {
        // The desktop, signed-in client reports an unrestricted text-chat
        // availability. The property is hidden and not replicated; scripts
        // in the in-experience chat read it to choose the enabled surface.
        ("Player", "ChatAvailabilityStatus") => {
            // The offline desktop client has no account privacy record; the
            // unrestricted value is the one its signed-in surface reports.
            Ok(Some(Value::String(lua.create_string("Enabled")?)))
        }
        ("TextSource", "UserId") => {
            // The visible user id is client-side state backed by the hidden
            // replicated copy; the stored `UserId` stays 0 on a client.
            Ok(Some(Value::Number(user_id(host, instance) as f64)))
        }
        ("TextSource", "Username" | "DisplayName") => {
            let stored = get_string(host, instance, key);
            if !stored.is_empty() {
                return Ok(Some(Value::String(lua.create_string(stored)?)));
            }
            let user_id = user_id(host, instance);
            let fallback = find_player_by_user_id(host, user_id)
                .map(|player| {
                    if key == "DisplayName" {
                        get_string(host, &player, "DisplayName")
                            .chars()
                            .collect::<String>()
                    } else {
                        player.name()
                    }
                })
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| instance.name());
            Ok(Some(Value::String(lua.create_string(fallback)?)))
        }
        ("ChatInputBarConfiguration", "IsFocused") => {
            let focused = host.borrow().gui.as_ref().is_some_and(|gui| {
                match instance.get_property("TextBox") {
                    Some(Variant::Ref(Some(text_box))) => gui.is_text_box_focused(text_box),
                    _ => false,
                }
            });
            Ok(Some(Value::Boolean(focused)))
        }
        ("TextChatMessage", "Timestamp") => {
            let millis = host
                .borrow()
                .chat
                .timestamps
                .get(&instance.referent())
                .copied()
                .unwrap_or(TIMESTAMP_EPOCH_MS);
            Ok(Some(crate::datatypes::datetime_value(lua, millis)?))
        }
        _ => Ok(None),
    }
}

/// Applies the engine-side configuration writes the chat UI issues.
///
/// The configuration classes expose `*Write` members with core identity; the
/// engine stores the visible read-only value the UI and scripts read back.
pub(crate) fn write_property(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    class: &str,
    name: &str,
    value: &Value,
) -> Result<bool, ScriptError> {
    let configuration = matches!(
        class,
        "ChatWindowConfiguration"
            | "ChatInputBarConfiguration"
            | "BubbleChatConfiguration"
            | "ChannelTabsConfiguration"
    );
    let target = match (configuration, name) {
        (true, "AbsolutePositionWrite" | "AbsoluteSizeWrite" | "IsFocusedWrite") => {
            name.strip_suffix("Write").unwrap_or(name)
        }
        // The chat layout code writes the measured rect directly as core
        // identity; the member is read-only for place scripts.
        (true, "AbsolutePosition" | "AbsoluteSize") => {
            if !host.borrow().is_core_script_current() {
                return Ok(false);
            }
            name
        }
        _ => return Ok(false),
    };
    let expected = {
        let metadata = host.borrow().metadata.clone();
        metadata
            .property_spec(class, target)
            .and_then(|spec| spec.value_type)
    };
    let variant = crate::convert::lua_to_variant(lua, host, value, expected)?;
    // The read side is declared read-only in the instance tree; the engine
    // stores the measured rect behind it.
    instance.load_property(target, variant)?;
    crate::host::flush(lua, host)?;
    Ok(true)
}

/// Creates the configuration objects the in-experience chat UI reads.
fn ensure_configurations(
    host: &Rc<RefCell<HostState>>,
    service: &Instance,
) -> Result<(), ScriptError> {
    if host.borrow().chat.configurations_for == Some(service.referent()) {
        return Ok(());
    }
    for class in CONFIGURATION_CLASSES {
        if service
            .children()
            .into_iter()
            .any(|child| child.class_name() == class)
        {
            continue;
        }
        let dom = host.borrow().dom.clone();
        let configuration = dom.create_for_load(class)?;
        configuration.load_property("Name", Variant::String(class.to_owned()))?;
        // The documented face default is a concrete family; the reflected
        // `FontFace` default has no value, and the chat UI rejects a `Font`
        // whose weight is zero.
        configuration.load_property(
            "FontFace",
            Variant::Font(rbx_variant::Font {
                family: "rbxasset://fonts/families/GothamSSm.json".to_owned(),
                weight: 400,
                style: rbx_variant::FontStyle::Normal,
                cached_face_id: None,
            }),
        )?;
        if class == "ChatWindowConfiguration" {
            // The desktop anchor is the bottom-left: the compact input bar
            // sits above the health bar and hotbar and the log above the bar.
            // The player engine keeps the log closed until the input is first
            // focused, so the client joins with only the bar on screen.
            configuration.load_property(
                "VerticalAlignment",
                Variant::Enum(rbx_variant::EnumValue(2)),
            )?;
        }
        configuration.set_parent(Some(service))?;
    }
    host.borrow_mut().chat.configurations_for = Some(service.referent());
    Ok(())
}

/// Creates the default `RBXGeneral` and `RBXSystem` channels when the place
/// enables `ChatVersion = TextChatService`.
///
/// The function is idempotent: it runs at boot, when a script first fetches
/// the service, and when `CreateDefaultTextChannels`/`ChatVersion` is written.
pub(crate) fn ensure_default_channels(
    host: &Rc<RefCell<HostState>>,
    service: &Instance,
) -> Result<(), ScriptError> {
    let version = enum_number(host, service, "ChatVersion").unwrap_or(0);
    if version != 1 {
        return Ok(());
    }
    let create = bool_property(host, service, "CreateDefaultTextChannels").unwrap_or(true);
    if !create {
        return Ok(());
    }
    for (name, add_players) in [("RBXGeneral", true), ("RBXSystem", false)] {
        let channel = service
            .children()
            .into_iter()
            .find(|child| child.class_name() == "TextChannel" && child.name() == name);
        let channel = match channel {
            Some(channel) => channel,
            None => {
                let dom = host.borrow().dom.clone();
                let channel = dom.create_for_load("TextChannel")?;
                channel.load_property("Name", Variant::String(name.to_owned()))?;
                channel.load_property("IsDefaultTextChannel", Variant::Bool(true))?;
                channel.load_property("AddPlayersOnJoin", Variant::Bool(add_players))?;
                channel.set_parent(Some(service))?;
                channel
            }
        };
        if add_players {
            for player in players(host) {
                ensure_source(host, &channel, &player)?;
            }
        }
    }
    Ok(())
}

/// Adds the joining player's `TextSource` to default channels.
pub(crate) fn on_player_added(host: &Rc<RefCell<HostState>>, player: &Instance) {
    let Some(service) = find_service(host, "TextChatService") else {
        return;
    };
    if enum_number(host, &service, "ChatVersion").unwrap_or(0) != 1
        || !bool_property(host, &service, "CreateDefaultTextChannels").unwrap_or(true)
    {
        return;
    }
    let _ = ensure_default_channels(host, &service);
    let _ = ensure_source_in_defaults(host, &service, player);
}

/// Removes a leaving player's `TextSource` from every channel.
pub(crate) fn on_player_removing(host: &Rc<RefCell<HostState>>, player: &Instance) {
    let Some(service) = find_service(host, "TextChatService") else {
        return;
    };
    let user_id = user_id(host, player);
    if user_id == 0 {
        return;
    }
    for channel in service
        .descendants()
        .into_iter()
        .filter(|instance| instance.class_name() == "TextChannel")
    {
        for source in channel
            .children()
            .into_iter()
            .filter(|child| child.class_name() == "TextSource")
        {
            if user_id_of_source(host, &source) == user_id {
                let _ = source.destroy();
            }
        }
    }
}

fn ensure_source_in_defaults(
    host: &Rc<RefCell<HostState>>,
    service: &Instance,
    player: &Instance,
) -> Result<(), ScriptError> {
    for channel in service
        .children()
        .into_iter()
        .filter(|child| child.class_name() == "TextChannel")
    {
        if channel.name() == "RBXGeneral" {
            ensure_source(host, &channel, player)?;
        }
    }
    Ok(())
}

/// Initialises the native text-chat surface when a context boots.
///
/// The server creates `TextChatService` and its default channels even when no
/// script has fetched the service: the channels replicate with the join
/// snapshot and `ExperienceChatMain` waits for `RBXGeneral` before mounting
/// its UI. A place that already configured the service keeps its stored
/// `ChatVersion`. A client replica creates its configuration objects and waits
/// for the server's copy, so a replicated `ChatVersion` is never overwritten.
pub(crate) fn initialize(host: &Rc<RefCell<HostState>>) {
    let kind = host.borrow().kind;
    if kind == crate::ScriptContextKind::Client {
        if let Some(service) = find_service(host, "TextChatService") {
            let _ = ensure_configurations(host, &service);
        }
        return;
    }
    let data_model = host.borrow().data_model.clone();
    let (service, placed) = match data_model.find_service("TextChatService") {
        Ok(Some(service)) => (service, true),
        _ => match data_model.get_service("TextChatService") {
            Ok(Some(service)) => (service, false),
            _ => return,
        },
    };
    if !placed {
        // A place without a `TextChatService` entry gets the pinned desktop
        // default surface (the reflection default still names the legacy
        // chat). A place that saved the service keeps its stored value.
        let _ = service.load_property("ChatVersion", Variant::Enum(EnumValue(1)));
    }
    let _ = ensure_default_channels(host, &service);
}

/// Applies a `GetService("TextChatService")` fetch to the native surface.
pub(crate) fn on_get_service(host: &Rc<RefCell<HostState>>, service: &Instance) {
    if service.class_name() != "TextChatService" {
        return;
    }
    let kind = host.borrow().kind;
    let _ = match kind {
        crate::ScriptContextKind::Client => ensure_configurations(host, service),
        _ => ensure_default_channels(host, service),
    };
}

/// The offline answer for a platform policy request made through
/// `HttpService:RequestInternal`.
///
/// The unauthenticated local host has no account and no network. The desktop
/// client resolves the AMP text-chat communication restriction through the
/// access-management service; an offline host answers with the unrestricted
/// policy values, matching the same no-account defaults `PolicyService`
/// reports. Other URLs keep the typed failure.
pub(crate) fn offline_http_response(url: &str) -> Option<String> {
    if !url.contains("access-management/v1/feature-access") {
        return None;
    }
    Some(
        r#"{"features":[{"featureName":"CurrentUserRequiresTrustedFriendsForCommunication","access":"Granted"},{"featureName":"AllowThirdPartySummary","access":"Granted"},{"featureName":"EligibleForThirdPartySummary","access":"Granted"}]}"#
            .to_owned(),
    )
}

/// Called when a script writes one of the properties that gates the default
/// channels.
pub(crate) fn on_service_property_changed(
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    name: &str,
) {
    if instance.class_name() != "TextChatService"
        || !matches!(name, "ChatVersion" | "CreateDefaultTextChannels")
    {
        return;
    }
    let _ = ensure_default_channels(host, instance);
}

// -- Send and receive ------------------------------------------------------

fn send_async(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    channel: &Instance,
    text: String,
    metadata: String,
) -> Result<Instance, ScriptError> {
    if !is_text_channel(host, channel) {
        return Err(ScriptError::Lua(
            "SendAsync expects a TextChannel".to_owned(),
        ));
    }
    if host.borrow().kind != crate::ScriptContextKind::Client {
        return Err(ScriptError::Lua(
            "TextChannel:SendAsync can only be called from a client".to_owned(),
        ));
    }
    let player = local_player(host).ok_or_else(|| {
        ScriptError::Lua("TextChannel:SendAsync requires a local player".to_owned())
    })?;
    let source = ensure_local_source(host, channel, &player)?;
    let (text, metadata, status) = if metadata.len() > 200 {
        (String::new(), String::new(), STATUS_MESSAGE_TOO_LONG)
    } else {
        (text, metadata, STATUS_SUCCESS)
    };
    let message = new_message(host, channel, Some(&source), &text, &metadata, status)?;
    let message = run_incoming_callbacks(lua, host, channel, message)?;
    fire_message(lua, host, channel, &message)?;
    if status == STATUS_SUCCESS {
        let data = message_data(host, channel, &source, &message, &text, &metadata);
        if let Some(service) = host.borrow().network.clone() {
            let _ = service.borrow_mut().send_chat(data);
        }
    }
    Ok(message)
}

pub(crate) fn display_system_message(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    channel: &Instance,
    text: String,
    metadata: String,
) -> Result<Instance, ScriptError> {
    if !is_text_channel(host, channel) {
        return Err(ScriptError::Lua(
            "DisplaySystemMessage expects a TextChannel".to_owned(),
        ));
    }
    if host.borrow().kind != crate::ScriptContextKind::Client {
        return Err(ScriptError::Lua(
            "TextChannel:DisplaySystemMessage can only be called from a client".to_owned(),
        ));
    }
    let message = new_message(host, channel, None, &text, &metadata, STATUS_SUCCESS)?;
    let message = run_incoming_callbacks(lua, host, channel, message)?;
    fire_message(lua, host, channel, &message)?;
    Ok(message)
}

/// Handles a `TextChannel:SendAsync` that reached the server.
pub(crate) fn server_receive(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    channel: Ref,
    sender: Ref,
    data: ChatMessageData,
) -> Result<(), ScriptError> {
    let resolved = host.borrow().instance(channel);
    let channel = resolved
        .filter(|candidate| is_text_channel(host, candidate))
        .or_else(|| {
            let service = find_service(host, "TextChatService")?;
            let name = if data.channel_name.is_empty() {
                "RBXGeneral"
            } else {
                &data.channel_name
            };
            service
                .children()
                .into_iter()
                .find(|child| child.class_name() == "TextChannel" && child.name() == name)
        });
    let Some(channel) = channel else {
        return Ok(());
    };
    let Some(player) = host
        .borrow()
        .instance(sender)
        .or_else(|| find_player_by_user_id(host, data.sender_user_id))
    else {
        return Ok(());
    };
    let source = ensure_source(host, &channel, &player)?;
    // Preserve the sender's message identity so the client can replace its
    // optimistic local entry with the server-delivered one.
    let (message_id, timestamp_ms) = if data.message_id.is_empty() {
        let message = new_message(
            host,
            &channel,
            Some(&source),
            &data.text,
            &data.metadata,
            data.status,
        )?;
        let message_id = get_string(host, &message, "MessageId");
        let timestamp = host
            .borrow()
            .chat
            .timestamps
            .get(&message.referent())
            .copied()
            .unwrap_or(TIMESTAMP_EPOCH_MS);
        let _ = message.destroy();
        (message_id, timestamp)
    } else {
        (
            data.message_id.clone(),
            if data.timestamp_ms > 0 {
                data.timestamp_ms
            } else {
                TIMESTAMP_EPOCH_MS
            },
        )
    };
    let message = new_message_with_id(
        host,
        &channel,
        Some(&source),
        &data.text,
        &data.metadata,
        data.status,
        &message_id,
        timestamp_ms,
    )?;
    let mut receivers: Vec<(Instance, bool)> = Vec::new();
    let sources: Vec<Instance> = channel
        .children()
        .into_iter()
        .filter(|child| child.class_name() == "TextSource")
        .collect();
    if sources.is_empty() {
        receivers.push((player.clone(), true));
    } else {
        for text_source in sources {
            let user_id = user_id_of_source(host, &text_source);
            let Some(receiver) = find_player_by_user_id(host, user_id) else {
                continue;
            };
            let is_sender = receiver.referent() == player.referent();
            let deliver =
                is_sender || channel_callback_allows(lua, host, &channel, &message, &text_source)?;
            receivers.push((receiver, deliver));
        }
    }
    fire_message(lua, host, &channel, &message)?;
    let payload = message_data(
        host,
        &channel,
        &source,
        &message,
        &data.text,
        &data.metadata,
    );
    let network = host.borrow().network.clone();
    for (receiver, deliver) in receivers {
        if !deliver {
            continue;
        }
        if let Some(network) = &network {
            let _ = network
                .borrow_mut()
                .deliver_chat(Some(receiver.referent()), payload.clone());
        }
    }
    Ok(())
}

/// Handles a message the server delivered to this client.
pub(crate) fn client_receive(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    data: ChatMessageData,
) -> Result<(), ScriptError> {
    let resolved = host.borrow().instance(data.channel);
    let channel = resolved
        .filter(|candidate| is_text_channel(host, candidate))
        .or_else(|| {
            let service = find_service(host, "TextChatService")?;
            let name = if data.channel_name.is_empty() {
                "RBXGeneral"
            } else {
                &data.channel_name
            };
            service
                .children()
                .into_iter()
                .find(|child| child.class_name() == "TextChannel" && child.name() == name)
        });
    let Some(channel) = channel else {
        return Ok(());
    };
    let source = find_source(host, &channel, data.sender_user_id).or_else(|| {
        let dom = host.borrow().dom.clone();
        let source = dom.create_for_load("TextSource").ok()?;
        let _ = source.load_property("Name", Variant::String(data.sender_name.clone()));
        let _ = source.load_property("UserId", Variant::Int64(data.sender_user_id));
        let _ = source.load_property("UserIdReplicated", Variant::Int64(data.sender_user_id));
        let _ = source.load_property("CanSend", Variant::Bool(true));
        let _ = source.load_property("Username", Variant::String(data.sender_name.clone()));
        let _ = source.load_property(
            "DisplayName",
            Variant::String(data.sender_display_name.clone()),
        );
        let _ = source.set_parent(Some(&channel));
        Some(source)
    });
    let message = new_message_with_id(
        host,
        &channel,
        source.as_ref(),
        &data.text,
        &data.metadata,
        data.status,
        &data.message_id,
        data.timestamp_ms,
    )?;
    if !data.prefix_text.is_empty() {
        let _ = message.load_property("PrefixText", Variant::String(data.prefix_text));
    }
    let message = run_incoming_callbacks(lua, host, &channel, message)?;
    fire_message(lua, host, &channel, &message)
}

/// Displays an engine bubble over a part or character.
fn display_bubble(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    service: &Instance,
    adornee: &Instance,
    text: String,
) -> Result<Instance, ScriptError> {
    let message = new_message(host, service, None, &text, "", STATUS_SUCCESS)?;
    let value = instance_api::instance_value(lua, host, &message)?;
    signal_api::fire_named(
        lua,
        host,
        service.referent(),
        "BubbleDisplayed",
        vec![
            Value::UserData(instance_api::instance_value(lua, host, adornee)?),
            Value::UserData(value),
        ],
    )?;
    Ok(message)
}

// -- Messages --------------------------------------------------------------

fn new_message(
    host: &Rc<RefCell<HostState>>,
    channel: &Instance,
    source: Option<&Instance>,
    text: &str,
    metadata: &str,
    status: u32,
) -> Result<Instance, ScriptError> {
    let message_id = {
        let mut state = host.borrow_mut();
        state.chat.next_message += 1;
        format!(
            "{}-{}-{}",
            TIMESTAMP_EPOCH_MS + (state.time * 1000.0) as i64,
            state.chat.next_message,
            state.kind as u8
        )
    };
    let timestamp = {
        let state = host.borrow();
        TIMESTAMP_EPOCH_MS + (state.time * 1000.0) as i64
    };
    new_message_with_id(
        host,
        channel,
        source,
        text,
        metadata,
        status,
        &message_id,
        timestamp,
    )
}

#[allow(clippy::too_many_arguments)]
fn new_message_with_id(
    host: &Rc<RefCell<HostState>>,
    channel: &Instance,
    source: Option<&Instance>,
    text: &str,
    metadata: &str,
    status: u32,
    message_id: &str,
    timestamp_ms: i64,
) -> Result<Instance, ScriptError> {
    let dom = host.borrow().dom.clone();
    let message = dom.create_for_load("TextChatMessage")?;
    set(
        &message,
        "MessageId",
        Variant::String(message_id.to_owned()),
    )?;
    set(&message, "Metadata", Variant::String(metadata.to_owned()))?;
    set(&message, "Text", Variant::String(text.to_owned()))?;
    set(&message, "TextInternal", Variant::String(text.to_owned()))?;
    set(&message, "OriginalText", Variant::String(text.to_owned()))?;
    set(&message, "PrefixText", Variant::String(String::new()))?;
    set(
        &message,
        "PrefixTextInternal",
        Variant::String(String::new()),
    )?;
    set(&message, "Status", Variant::Enum(EnumValue(status)))?;
    set(&message, "IsHistorical", Variant::Bool(false))?;
    set(&message, "ForModeration", Variant::Bool(false))?;
    set(&message, "IsHiddenMessage", Variant::Bool(false))?;
    set(&message, "WasRewritten", Variant::Bool(false))?;
    if let Some(source) = source {
        set(
            &message,
            "TextSource",
            Variant::Ref(Some(source.referent())),
        )?;
    }
    if channel.class_name() == "TextChannel" {
        set(
            &message,
            "TextChannel",
            Variant::Ref(Some(channel.referent())),
        )?;
    }
    host.borrow_mut()
        .chat
        .timestamps
        .insert(message.referent(), timestamp_ms);
    Ok(message)
}

fn message_data(
    host: &Rc<RefCell<HostState>>,
    channel: &Instance,
    source: &Instance,
    message: &Instance,
    text: &str,
    metadata: &str,
) -> ChatMessageData {
    ChatMessageData {
        channel: channel.referent(),
        channel_name: channel.name().to_owned(),
        text: text.to_owned(),
        metadata: metadata.to_owned(),
        message_id: get_string(host, message, "MessageId"),
        timestamp_ms: host
            .borrow()
            .chat
            .timestamps
            .get(&message.referent())
            .copied()
            .unwrap_or(TIMESTAMP_EPOCH_MS),
        sender_user_id: user_id_of_source(host, source),
        sender_name: get_string(host, source, "Username"),
        sender_display_name: get_string(host, source, "DisplayName"),
        prefix_text: get_string(host, message, "PrefixText"),
        status: get_variant(host, message, "Status")
            .and_then(|value| match value {
                Variant::Enum(value) => Some(value.0),
                _ => None,
            })
            .unwrap_or(STATUS_SUCCESS),
    }
}

fn run_incoming_callbacks(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    channel: &Instance,
    message: Instance,
) -> Result<Instance, ScriptError> {
    let mut current = message;
    let owners = std::iter::once(find_ancestor(channel, "TextChatService"))
        .flatten()
        .chain(std::iter::once(channel.clone()));
    for owner in owners {
        let key = (owner.referent(), "OnIncomingMessage".to_owned());
        let (callback, core) = {
            let state = host.borrow();
            (
                state.callback_values.get(&key).cloned(),
                state
                    .callback_core_owners
                    .get(&key)
                    .copied()
                    .unwrap_or(false),
            )
        };
        let Some(callback) = callback else {
            continue;
        };
        let argument = instance_api::instance_value(lua, host, &current)?;
        let previous_core = {
            let mut state = host.borrow_mut();
            let previous = state.callback_core;
            state.callback_core = previous || core;
            previous
        };
        let returned = callback.call::<MultiValue>((Value::UserData(argument),));
        host.borrow_mut().callback_core = previous_core;
        let returned = match returned {
            Ok(values) => values,
            Err(error) => return Err(ScriptError::from(error)),
        };
        let Some(Value::UserData(properties)) = returned.into_iter().next() else {
            continue;
        };
        let (properties, _) = match instance_self(&properties) {
            Ok(properties) => properties,
            Err(_) => continue,
        };
        if properties.class_name() != "TextChatMessageProperties" {
            continue;
        }
        let stored = properties.properties();
        let written = {
            let mut state = host.borrow_mut();
            let referent = properties.referent();
            let names: Vec<String> = state
                .chat
                .written_properties
                .iter()
                .filter(|(owner, _)| *owner == referent)
                .map(|(_, name)| name.clone())
                .collect();
            for name in &names {
                state
                    .chat
                    .written_properties
                    .remove(&(referent, name.clone()));
            }
            names
        };
        if stored.is_empty() || written.is_empty() {
            continue;
        }
        current = clone_message(host, &current)?;
        for (name, value) in stored {
            if written.contains(&name)
                && matches!(name.as_str(), "Text" | "PrefixText" | "Translation")
            {
                let _ = current.load_property(&name, value);
            }
        }
    }
    Ok(current)
}

fn clone_message(
    host: &Rc<RefCell<HostState>>,
    message: &Instance,
) -> Result<Instance, ScriptError> {
    let dom = host.borrow().dom.clone();
    let clone = dom.create_for_load("TextChatMessage")?;
    for (name, value) in message.properties() {
        let _ = clone.load_property(&name, value);
    }
    let timestamp = host
        .borrow()
        .chat
        .timestamps
        .get(&message.referent())
        .copied();
    if let Some(timestamp) = timestamp {
        host.borrow_mut()
            .chat
            .timestamps
            .insert(clone.referent(), timestamp);
    }
    Ok(clone)
}

fn fire_message(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    channel: &Instance,
    message: &Instance,
) -> Result<(), ScriptError> {
    let value = Value::UserData(instance_api::instance_value(lua, host, message)?);
    signal_api::fire_named(
        lua,
        host,
        channel.referent(),
        "MessageReceived",
        vec![value.clone()],
    )?;
    if let Some(service) = find_ancestor(channel, "TextChatService") {
        signal_api::fire_named(
            lua,
            host,
            service.referent(),
            "MessageReceived",
            vec![value],
        )?;
    }
    Ok(())
}

fn channel_callback_allows(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    channel: &Instance,
    message: &Instance,
    receiver: &Instance,
) -> Result<bool, ScriptError> {
    let callback = {
        let state = host.borrow();
        state
            .callback_values
            .get(&(channel.referent(), "ShouldDeliverCallback".to_owned()))
            .cloned()
    };
    let Some(callback) = callback else {
        return Ok(true);
    };
    let message = instance_api::instance_value(lua, host, message)?;
    let receiver = instance_api::instance_value(lua, host, receiver)?;
    let returned = callback
        .call::<MultiValue>((Value::UserData(message), Value::UserData(receiver)))
        .map_err(ScriptError::from)?;
    let allowed = returned
        .into_iter()
        .next()
        .is_some_and(|value| !matches!(value, Value::Nil | Value::Boolean(false)));
    Ok(allowed)
}

// -- Sources and channels --------------------------------------------------

fn ensure_local_source(
    host: &Rc<RefCell<HostState>>,
    channel: &Instance,
    player: &Instance,
) -> Result<Instance, ScriptError> {
    if let Some(source) = find_source(host, channel, user_id(host, player)) {
        return Ok(source);
    }
    ensure_source(host, channel, player)
}

fn ensure_source(
    host: &Rc<RefCell<HostState>>,
    channel: &Instance,
    player: &Instance,
) -> Result<Instance, ScriptError> {
    let user_id = user_id(host, player);
    if let Some(source) = find_source(host, channel, user_id) {
        return Ok(source);
    }
    let dom = host.borrow().dom.clone();
    let source = dom.create_for_load("TextSource")?;
    let username = player.name();
    let display_name = get_string(host, player, "DisplayName");
    let display_name = if display_name.is_empty() {
        username.clone()
    } else {
        display_name
    };
    source.load_property("Name", Variant::String(username.clone()))?;
    source.load_property("UserId", Variant::Int64(user_id))?;
    source.load_property("UserIdReplicated", Variant::Int64(user_id))?;
    source.load_property("Username", Variant::String(username))?;
    source.load_property("DisplayName", Variant::String(display_name))?;
    source.load_property("CanSend", Variant::Bool(true))?;
    source.set_parent(Some(channel))?;
    Ok(source)
}

fn find_source(
    host: &Rc<RefCell<HostState>>,
    channel: &Instance,
    user_id: i64,
) -> Option<Instance> {
    if user_id == 0 {
        return None;
    }
    channel.descendants().into_iter().find(|child| {
        child.class_name() == "TextSource" && user_id_of_source(host, child) == user_id
    })
}

fn add_user(
    host: &Rc<RefCell<HostState>>,
    channel: &Instance,
    user_id: i64,
) -> Result<(Instance, bool), ScriptError> {
    if host.borrow().kind == crate::ScriptContextKind::Client {
        return Err(ScriptError::Lua(
            "AddUserAsync can only be called from the server".to_owned(),
        ));
    }
    if let Some(source) = find_source(host, channel, user_id) {
        return Ok((source, false));
    }
    let Some(player) = find_player_by_user_id(host, user_id) else {
        return Err(ScriptError::Lua(
            "the user is not in this server".to_owned(),
        ));
    };
    let source = ensure_source(host, channel, &player)?;
    Ok((source, true))
}

fn is_text_channel(host: &Rc<RefCell<HostState>>, instance: &Instance) -> bool {
    let metadata = host.borrow().metadata.clone();
    is_a(metadata.as_ref(), instance.class_name(), "TextChannel")
}

// -- Small helpers ---------------------------------------------------------

fn instance_self(this: &AnyUserData) -> mlua::Result<(Instance, Rc<RefCell<HostState>>)> {
    let data = this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError("expected an Instance".to_owned()))?;
    Ok((data.instance.clone(), Rc::clone(&data.host)))
}

fn number_argument(value: &Value) -> mlua::Result<i64> {
    match value {
        Value::Integer(value) => Ok(*value),
        Value::Number(value) => Ok(*value as i64),
        other => Err(mlua::Error::RuntimeError(format!(
            "expected a user id number, got {}",
            other.type_name()
        ))),
    }
}

/// The numeric `ChatCallbackType` of an enum item argument.
fn callback_type_value(value: &Value) -> Option<u32> {
    match value {
        Value::UserData(userdata) if userdata.is::<crate::enum_api::EnumItemData>() => userdata
            .borrow::<crate::enum_api::EnumItemData>()
            .ok()
            .map(|item| item.value),
        Value::Integer(value) => u32::try_from(*value).ok(),
        Value::Number(value) if value.is_finite() && *value >= 0.0 => Some(*value as u32),
        _ => None,
    }
}

fn find_service(host: &Rc<RefCell<HostState>>, class: &str) -> Option<Instance> {
    host.borrow().data_model.find_service(class).ok().flatten()
}

fn players(host: &Rc<RefCell<HostState>>) -> Vec<Instance> {
    find_service(host, "Players")
        .map(|players| {
            players
                .children()
                .into_iter()
                .filter(|child| child.is_a("Player"))
                .collect()
        })
        .unwrap_or_default()
}

fn local_player(host: &Rc<RefCell<HostState>>) -> Option<Instance> {
    let reference = host
        .borrow()
        .network
        .as_ref()
        .and_then(|network| network.borrow().local_player())?;
    host.borrow().instance(reference)
}

fn find_player_by_user_id(host: &Rc<RefCell<HostState>>, wanted: i64) -> Option<Instance> {
    if wanted == 0 {
        return None;
    }
    players(host)
        .into_iter()
        .find(|player| user_id(host, player) == wanted)
}

fn find_ancestor(instance: &Instance, class: &str) -> Option<Instance> {
    let mut current = instance.parent();
    while let Some(candidate) = current {
        if candidate.class_name() == class {
            return Some(candidate);
        }
        current = candidate.parent();
    }
    None
}

fn user_id(host: &Rc<RefCell<HostState>>, instance: &Instance) -> i64 {
    // `TextSource.UserId` is not replicated; the client reads the hidden
    // `UserIdReplicated` copy the server writes alongside it.
    for name in ["UserId", "UserIdReplicated"] {
        match get_variant(host, instance, name) {
            Some(Variant::Int64(value)) if value != 0 => return value,
            Some(Variant::Int32(value)) if value != 0 => return i64::from(value),
            Some(Variant::Float64(value)) if value != 0.0 => return value as i64,
            Some(Variant::Float32(value)) if value != 0.0 => return value as i64,
            _ => {}
        }
    }
    0
}

fn user_id_of_source(host: &Rc<RefCell<HostState>>, source: &Instance) -> i64 {
    user_id(host, source)
}

fn get_variant(host: &Rc<RefCell<HostState>>, instance: &Instance, name: &str) -> Option<Variant> {
    // Engine reads must see hidden fields such as `UserIdReplicated` and
    // `Username`; the script-facing access rules are applied by the member
    // dispatcher, not by this helper.
    if let Some(value) = instance.get_property_for_load(name) {
        return Some(value);
    }
    let metadata = host.borrow().metadata.clone();
    metadata.default_property(instance.class_name(), name)
}

fn get_string(host: &Rc<RefCell<HostState>>, instance: &Instance, name: &str) -> String {
    match get_variant(host, instance, name) {
        Some(Variant::String(value)) => value,
        Some(Variant::ContentId(value)) => value.0,
        _ => String::new(),
    }
}

fn bool_property(host: &Rc<RefCell<HostState>>, instance: &Instance, name: &str) -> Option<bool> {
    match get_variant(host, instance, name) {
        Some(Variant::Bool(value)) => Some(value),
        _ => None,
    }
}

fn enum_number(host: &Rc<RefCell<HostState>>, instance: &Instance, name: &str) -> Option<u32> {
    match get_variant(host, instance, name) {
        Some(Variant::Enum(value)) => Some(value.0),
        _ => None,
    }
}

fn set(instance: &Instance, name: &str, value: Variant) -> Result<(), ScriptError> {
    instance.load_property(name, value)?;
    Ok(())
}
