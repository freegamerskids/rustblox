//! `AnalyticsService`: the documented local behaviour of the analytics API.
//!
//! The public class reference
//! (`https://create.roblox.com/docs/reference/engine/classes/AnalyticsService`)
//! defines every `Log*`/`Fire*` member as a fire-and-forget report to Roblox's
//! analytics backend. The reference client rejects a call made outside the
//! server (`AnalyticsService can only be executed on the game server.`); on a
//! server this host validates the documented argument shapes and records
//! nothing, because no analytics backend is configured. The members have no
//! return value, so a successful call stays observable only through the
//! argument errors.
//!
//! `GetPlayerSegmentsAsync` has a documented no-data answer: when segment data
//! is unavailable it returns `HasData = false` and every bucket set to
//! `Unknown`. That is exactly the answer this host produces for a valid
//! player, and the two documented refusals (client call, invalid player) are
//! raised with the reference strings.
//!
//! `GetDurationLoggerTimestamp` returns the deterministic session clock in
//! milliseconds; it is the timestamp duration logging compares against.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{AnyUserData, Lua, Table, Value};

use crate::error::ScriptError;
use crate::host::HostState;
use crate::instance_api::InstanceData;

/// The documented error for a call made outside the server.
const SERVER_ONLY: &str = "AnalyticsService can only be executed on the game server.";

/// Requires an `AnalyticsService` receiver.
fn analytics_service(this: &AnyUserData, member: &str) -> mlua::Result<()> {
    let data = this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError(format!("{member} expects an AnalyticsService")))?;
    if data.instance.class_name() != "AnalyticsService" {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} is an AnalyticsService method"
        )));
    }
    Ok(())
}

/// Whether the host is a server context.
fn is_server(host: &Rc<RefCell<HostState>>) -> bool {
    host.borrow().kind == crate::ScriptContextKind::Server
}

/// Reads a required `Player` argument.
fn player_argument(value: &Value, member: &str) -> mlua::Result<()> {
    let Value::UserData(userdata) = value else {
        return Err(mlua::Error::RuntimeError(
            "AnalyticsService: instance must be a Player object.".to_owned(),
        ));
    };
    let class = userdata
        .borrow::<InstanceData>()
        .map_err(|_| {
            mlua::Error::RuntimeError(
                "AnalyticsService: instance must be a Player object.".to_owned(),
            )
        })?
        .instance
        .class_name();
    if class != "Player" {
        return Err(mlua::Error::RuntimeError(
            "AnalyticsService: instance must be a Player object.".to_owned(),
        ));
    }
    let _ = member;
    Ok(())
}

/// Reads an optional player argument; `nil` is allowed.
fn optional_player(value: &Value) -> mlua::Result<()> {
    match value {
        Value::Nil => Ok(()),
        value => player_argument(value, "player"),
    }
}

/// Validates an optional custom-fields dictionary.
fn custom_fields(value: &Value) -> mlua::Result<()> {
    match value {
        Value::Nil | Value::Table(_) => Ok(()),
        other => Err(mlua::Error::RuntimeError(format!(
            "AnalyticsService: Event field customFields is invalid. table expected, got {}",
            other.type_name()
        ))),
    }
}

/// The enum item userdata for `Enum.<name>.Unknown`.
fn unknown(lua: &Lua, host: &Rc<RefCell<HostState>>, enum_name: &str) -> mlua::Result<Value> {
    crate::enum_api::item_value(lua, host, enum_name, "Unknown")
        .map(Value::UserData)
        .map_err(mlua::Error::from)
}

/// Installs the `AnalyticsService` member functions into the context.
pub(crate) fn install(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let mut methods: Vec<(&'static str, mlua::Function)> = Vec::new();

    // Fire-and-forget reports. Each validates its documented argument shapes
    // and returns `()`; no analytics backend is configured.
    // `FireCustomEvent(player, eventCategory, customData)`.
    {
        let host = Rc::clone(host);
        let function = lua.create_function(
            move |_, (this, player, category, data): (AnyUserData, Value, String, Value)| {
                analytics_service(&this, "FireCustomEvent")?;
                if !is_server(&host) {
                    return Err(mlua::Error::RuntimeError(SERVER_ONLY.to_owned()));
                }
                optional_player(&player)?;
                let _ = (category, data);
                Ok(())
            },
        )?;
        methods.push(("FireCustomEvent", function));
    }
    {
        let host = Rc::clone(host);
        let function = lua.create_function(
            move |_, (this, category, value): (AnyUserData, String, Value)| {
                analytics_service(&this, "FireEvent")?;
                if !is_server(&host) {
                    return Err(mlua::Error::RuntimeError(SERVER_ONLY.to_owned()));
                }
                let _ = (category, value);
                Ok(())
            },
        )?;
        methods.push(("FireEvent", function));
    }
    {
        let host = Rc::clone(host);
        let function = lua.create_function(
            move |_,
                  (
                this,
                player,
                _item,
                _action,
                _category,
                _amount,
                _currency,
                _location,
                _data,
            ): (
                AnyUserData,
                Value,
                String,
                Value,
                String,
                i64,
                String,
                Value,
                Value,
            )| {
                analytics_service(&this, "FireInGameEconomyEvent")?;
                if !is_server(&host) {
                    return Err(mlua::Error::RuntimeError(SERVER_ONLY.to_owned()));
                }
                player_argument(&player, "FireInGameEconomyEvent")?;
                Ok(())
            },
        )?;
        methods.push(("FireInGameEconomyEvent", function));
    }
    {
        let host = Rc::clone(host);
        let function = lua.create_function(
            move |_,
                  (this, player, _level, message, _debug, _data): (
                AnyUserData,
                Value,
                Value,
                String,
                Value,
                Value,
            )| {
                analytics_service(&this, "FireLogEvent")?;
                if !is_server(&host) {
                    return Err(mlua::Error::RuntimeError(SERVER_ONLY.to_owned()));
                }
                player_argument(&player, "FireLogEvent")?;
                let _ = message;
                Ok(())
            },
        )?;
        methods.push(("FireLogEvent", function));
    }
    {
        let host = Rc::clone(host);
        let function = lua.create_function(
            move |_,
                  (this, player, _category, _status, _location, _statistics, _data): (
                AnyUserData,
                Value,
                String,
                Value,
                Value,
                Value,
                Value,
            )| {
                analytics_service(&this, "FirePlayerProgressionEvent")?;
                if !is_server(&host) {
                    return Err(mlua::Error::RuntimeError(SERVER_ONLY.to_owned()));
                }
                player_argument(&player, "FirePlayerProgressionEvent")?;
                Ok(())
            },
        )?;
        methods.push(("FirePlayerProgressionEvent", function));
    }

    // The `Log*` family. The player is required for every one.
    {
        let host = Rc::clone(host);
        let function = lua.create_function(
            move |_,
                  (this, player, name, value, fields): (
                AnyUserData,
                Value,
                String,
                Option<f64>,
                Option<Table>,
            )| {
                analytics_service(&this, "LogCustomEvent")?;
                if !is_server(&host) {
                    return Err(mlua::Error::RuntimeError(SERVER_ONLY.to_owned()));
                }
                player_argument(&player, "LogCustomEvent")?;
                if name.is_empty() {
                    return Ok(());
                }
                let _ = value;
                custom_fields(&fields.map(Value::Table).unwrap_or(Value::Nil))?;
                Ok(())
            },
        )?;
        methods.push(("LogCustomEvent", function));
    }
    {
        let host = Rc::clone(host);
        let function = lua.create_function(
            move |_,
                  (this, player, _flow, currency, amount, balance, transaction, sku, fields): (
                AnyUserData,
                Value,
                Value,
                String,
                f64,
                f64,
                String,
                String,
                Option<Table>,
            )| {
                analytics_service(&this, "LogEconomyEvent")?;
                if !is_server(&host) {
                    return Err(mlua::Error::RuntimeError(SERVER_ONLY.to_owned()));
                }
                player_argument(&player, "LogEconomyEvent")?;
                if currency.is_empty() || transaction.is_empty() {
                    return Ok(());
                }
                let _ = (amount, balance, sku);
                custom_fields(&fields.map(Value::Table).unwrap_or(Value::Nil))?;
                Ok(())
            },
        )?;
        methods.push(("LogEconomyEvent", function));
    }
    {
        let host = Rc::clone(host);
        let function = lua.create_function(
            move |_,
                  (this, player, funnel, session, step, step_name, fields): (
                AnyUserData,
                Value,
                String,
                String,
                i64,
                String,
                Option<Table>,
            )| {
                analytics_service(&this, "LogFunnelStepEvent")?;
                if !is_server(&host) {
                    return Err(mlua::Error::RuntimeError(SERVER_ONLY.to_owned()));
                }
                player_argument(&player, "LogFunnelStepEvent")?;
                if funnel.is_empty() || step_name.is_empty() {
                    return Ok(());
                }
                let _ = (session, step);
                custom_fields(&fields.map(Value::Table).unwrap_or(Value::Nil))?;
                Ok(())
            },
        )?;
        methods.push(("LogFunnelStepEvent", function));
    }
    {
        let host = Rc::clone(host);
        let function = lua.create_function(
            move |_,
                  (this, player, journey, node, session, fields): (
                AnyUserData,
                Value,
                String,
                String,
                String,
                Option<Table>,
            )| {
                analytics_service(&this, "LogJourneyEvent")?;
                if !is_server(&host) {
                    return Err(mlua::Error::RuntimeError(SERVER_ONLY.to_owned()));
                }
                player_argument(&player, "LogJourneyEvent")?;
                if journey.is_empty() || node.is_empty() {
                    return Ok(());
                }
                let _ = session;
                custom_fields(&fields.map(Value::Table).unwrap_or(Value::Nil))?;
                Ok(())
            },
        )?;
        methods.push(("LogJourneyEvent", function));
    }
    {
        let host = Rc::clone(host);
        let function = lua.create_function(
            move |_,
                  (this, player, step, step_name, fields): (
                AnyUserData,
                Value,
                i64,
                String,
                Option<Table>,
            )| {
                analytics_service(&this, "LogOnboardingFunnelStepEvent")?;
                if !is_server(&host) {
                    return Err(mlua::Error::RuntimeError(SERVER_ONLY.to_owned()));
                }
                player_argument(&player, "LogOnboardingFunnelStepEvent")?;
                if step_name.is_empty() {
                    return Ok(());
                }
                let _ = step;
                custom_fields(&fields.map(Value::Table).unwrap_or(Value::Nil))?;
                Ok(())
            },
        )?;
        methods.push(("LogOnboardingFunnelStepEvent", function));
    }
    for member in [
        "LogProgressionStartEvent",
        "LogProgressionCompleteEvent",
        "LogProgressionFailEvent",
    ] {
        let host = Rc::clone(host);
        let function = lua.create_function(
            move |_,
                  (this, player, path, level, level_name, fields): (
                AnyUserData,
                Value,
                String,
                i64,
                String,
                Option<Table>,
            )| {
                analytics_service(&this, member)?;
                if !is_server(&host) {
                    return Err(mlua::Error::RuntimeError(SERVER_ONLY.to_owned()));
                }
                player_argument(&player, member)?;
                if path.is_empty() || level_name.is_empty() {
                    return Ok(());
                }
                let _ = level;
                custom_fields(&fields.map(Value::Table).unwrap_or(Value::Nil))?;
                Ok(())
            },
        )?;
        methods.push((member, function));
    }
    {
        let host = Rc::clone(host);
        let function = lua.create_function(
            move |_,
                  (this, player, path, _status, level, level_name, fields): (
                AnyUserData,
                Value,
                String,
                Value,
                i64,
                String,
                Option<Table>,
            )| {
                analytics_service(&this, "LogProgressionEvent")?;
                if !is_server(&host) {
                    return Err(mlua::Error::RuntimeError(SERVER_ONLY.to_owned()));
                }
                player_argument(&player, "LogProgressionEvent")?;
                if path.is_empty() || level_name.is_empty() {
                    return Ok(());
                }
                let _ = level;
                custom_fields(&fields.map(Value::Table).unwrap_or(Value::Nil))?;
                Ok(())
            },
        )?;
        methods.push(("LogProgressionEvent", function));
    }

    // Local and documented no-data members.
    let duration_timestamp = {
        let host = Rc::clone(host);
        lua.create_function(move |_, this: AnyUserData| {
            analytics_service(&this, "GetDurationLoggerTimestamp")?;
            Ok((host.borrow().time * 1000.0) as i64)
        })?
    };
    methods.push(("GetDurationLoggerTimestamp", duration_timestamp));

    let player_segments = {
        let host = Rc::clone(host);
        lua.create_function(move |lua, (this, player): (AnyUserData, Value)| {
            analytics_service(&this, "GetPlayerSegmentsAsync")?;
            if !is_server(&host) {
                return Err(mlua::Error::RuntimeError(
                    "AnalyticsService:GetPlayerSegmentsAsync can only be called on the server"
                        .to_owned(),
                ));
            }
            if player_argument(&player, "GetPlayerSegmentsAsync").is_err() {
                return Err(mlua::Error::RuntimeError(
                    "AnalyticsService:GetPlayerSegmentsAsync received an invalid Player".to_owned(),
                ));
            }
            // The documented no-data answer: no segment backend is configured.
            let table = lua.create_table()?;
            table.set("HasData", false)?;
            for field in [
                "ActivePayerStatus",
                "WhenUserFirstPlayed",
                "PlatformSpenderStatus",
                "ExperienceActivationStatus",
                "EngagementLevel",
                "PlatformActivationStatus",
                "UserNewReturningStatus",
                "UserAcquisitionSource",
            ] {
                let enum_name = match field {
                    "PlatformSpenderStatus" => "PlayerPlatformSpenderStatus",
                    "PlatformActivationStatus" => "PlayerPlatformActivationStatus",
                    other => other,
                };
                table.set(field, unknown(lua, &host, enum_name)?)?;
            }
            Ok(table)
        })?
    };
    methods.push(("GetPlayerSegmentsAsync", player_segments));

    let mut state = host.borrow_mut();
    for (name, function) in methods {
        state
            .functions
            .service_methods
            .insert(("AnalyticsService".to_owned(), name.to_owned()), function);
    }
    Ok(())
}
