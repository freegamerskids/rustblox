//! The local surface of `TextGenerator` and `WebStreamClient`.
//!
//! Neither object can do its real work in this client:
//!
//! - `TextGenerator:GenerateTextAsync` calls Roblox's language-model backend.
//!   There is no local model, so the member validates its request document
//!   first and then raises a typed failure naming the missing backend.
//! - `WebStreamClient` is created by `HttpService:CreateWebStreamClient`,
//!   which this host already refuses because the secure web transport is not
//!   installed. A client that exists anyway keeps a real connection state:
//!   `Close()` moves it to `Closed` and fires `Closed` when it was not
//!   already closed, while `Send()` fails for the missing transport.
//!
//! Both messages are asserted by `crates/player/tests/audio_media_api.rs` and
//! recorded in `docs/spec/audio.md` §8.15.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, Value};
use rbx_variant::{EnumValue, Variant};

use crate::host::HostState;
use crate::instance_api::InstanceData;
use crate::signal_api;

/// The `Enum.WebStreamClientState` value for `Closed`.
const WEB_STREAM_CLOSED: u32 = 3;

/// The script-visible methods of the two media objects.
pub(crate) fn member_function(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    key: &str,
) -> Option<Function> {
    match (instance.class_name(), key) {
        ("TextGenerator", "GenerateTextAsync") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, (this, request): (AnyUserData, Value)| {
                let data = this.borrow::<InstanceData>()?;
                require_class(&data, "TextGenerator", "GenerateTextAsync")?;
                validate_request(request)?;
                let _ = (&host, lua);
                Err::<(), _>(mlua::Error::RuntimeError(
                    "TextGenerator:GenerateTextAsync is unavailable: this host has no \
                     language-model backend"
                        .to_owned(),
                ))
            })
            .ok()
        }
        ("WebStreamClient", "Close") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, this: AnyUserData| {
                let data = this.borrow::<InstanceData>()?;
                require_class(&data, "WebStreamClient", "Close")?;
                close(lua, &host, &data.instance)
            })
            .ok()
        }
        ("WebStreamClient", "Send") => lua
            .create_function(move |_, (this, data): (AnyUserData, Value)| {
                let instance = this.borrow::<InstanceData>()?;
                require_class(&instance, "WebStreamClient", "Send")?;
                if !matches!(data, Value::String(_)) {
                    return Err(mlua::Error::RuntimeError(format!(
                        "WebStreamClient:Send expects a string, got {}",
                        data.type_name()
                    )));
                }
                Err::<(), _>(mlua::Error::RuntimeError(
                    "WebStreamClient:Send is unavailable: the secure web transport is not \
                     installed in this host"
                        .to_owned(),
                ))
            })
            .ok(),
        _ => None,
    }
}

fn require_class(data: &InstanceData, class: &str, member: &str) -> mlua::Result<()> {
    if data.instance.class_name() == class {
        Ok(())
    } else {
        Err(mlua::Error::RuntimeError(format!(
            "{member} is not a valid member of {}",
            data.instance.class_name()
        )))
    }
}

/// `WebStreamClient:Close()`: move the client to `Closed` and fire the event
/// on a real transition.
fn close(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
) -> mlua::Result<()> {
    let previous = match instance.get_property("ConnectionState") {
        Some(Variant::Enum(EnumValue(value))) => value,
        _ => 0,
    };
    instance
        .load_property(
            "ConnectionState",
            Variant::Enum(EnumValue(WEB_STREAM_CLOSED)),
        )
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    if previous != WEB_STREAM_CLOSED {
        signal_api::fire_named(lua, host, instance.referent(), "Closed", Vec::new())
            .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    }
    Ok(())
}

/// Validates the documented `GenerateTextAsync` request document.
///
/// The request is a dictionary; `UserPrompt`, `ContextToken` and
/// `JsonSchema` are strings and `MaxTokens` is a number of at least one,
/// rounded to the nearest integer by the real backend. Unknown keys are
/// rejected so a misspelt option is reported instead of silently ignored.
fn validate_request(request: Value) -> mlua::Result<()> {
    let Value::Table(table) = request else {
        return Err(mlua::Error::RuntimeError(format!(
            "TextGenerator:GenerateTextAsync expects a request table, got {}",
            request.type_name()
        )));
    };
    for pair in table.pairs::<Value, Value>() {
        let (key, value) = pair?;
        let Value::String(key) = key else {
            return Err(mlua::Error::RuntimeError(
                "TextGenerator:GenerateTextAsync request keys must be strings".to_owned(),
            ));
        };
        let key = key.to_str()?.to_owned();
        match key.as_str() {
            "UserPrompt" | "ContextToken" | "JsonSchema" => {
                if !matches!(value, Value::String(_)) {
                    return Err(mlua::Error::RuntimeError(format!(
                        "TextGenerator:GenerateTextAsync request.{key} must be a string, got {}",
                        value.type_name()
                    )));
                }
            }
            "MaxTokens" => {
                let tokens = match value {
                    Value::Integer(tokens) => tokens as f64,
                    Value::Number(tokens) => tokens,
                    other => {
                        return Err(mlua::Error::RuntimeError(format!(
                            "TextGenerator:GenerateTextAsync request.MaxTokens must be a \
                             number, got {}",
                            other.type_name()
                        )));
                    }
                };
                if !tokens.is_finite() || tokens < 0.5 {
                    return Err(mlua::Error::RuntimeError(
                        "TextGenerator:GenerateTextAsync request.MaxTokens must be at least 1"
                            .to_owned(),
                    ));
                }
            }
            other => {
                return Err(mlua::Error::RuntimeError(format!(
                    "TextGenerator:GenerateTextAsync does not accept the request key {other}"
                )));
            }
        }
    }
    Ok(())
}

/// The typed failures this module raises, for the coverage test.
#[cfg(test)]
pub(crate) const UNAVAILABLE_MESSAGES: [&str; 2] = [
    "TextGenerator:GenerateTextAsync is unavailable: this host has no language-model backend",
    "WebStreamClient:Send is unavailable: the secure web transport is not installed in this host",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_messages_name_the_member_and_reason() {
        for message in UNAVAILABLE_MESSAGES {
            assert!(message.contains(" is unavailable: "), "{message}");
        }
    }
}
