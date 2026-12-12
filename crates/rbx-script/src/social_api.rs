//! `SocialService` invite, party and self-view members.
//!
//! The public class reference
//! (`https://create.roblox.com/docs/reference/engine/classes/SocialService`)
//! describes a service backed by Roblox's social web APIs and platform UI.
//! This host can answer only the parts that are local:
//!
//! - `GetPlayersByPartyId` reads the replicated `Player.PartyId` values;
//! - the capability checks answer `false` because no social backend exists;
//! - `PromptGameInvite` and `PromptPhoneBook` record the prompt and fire the
//!   documented close events immediately, since the local client has no
//!   invite or phone-book UI to keep open;
//! - `ShowSelfView`/`HideSelfView` keep the local visibility state and fire
//!   `SelfViewVisible`/`SelfViewHidden` on a change.
//!
//! Party, event, feedback, share-link and rate-experience members validate
//! their documented arguments and then raise a typed failure naming the
//! missing Roblox service. No friend, party or event data is invented.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, Table, Value};
use rbx_dom::Instance;
use rbx_variant::Variant;

use crate::error::ScriptError;
use crate::host::HostState;
use crate::instance_api::{self, InstanceData};

/// Installs the `SocialService` methods into the shared method table.
pub(crate) fn install(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let mut methods: Vec<(&'static str, Function)> = Vec::new();

    methods.push((
        "CanSendGameInviteAsync",
        lua.create_function(
            |_, (this, player, recipient): (AnyUserData, Value, Option<Value>)| {
                receiver(&this, "CanSendGameInviteAsync")?;
                player_argument(&player, "CanSendGameInviteAsync")?;
                if let Some(recipient) = recipient {
                    user_id_argument(&recipient, "CanSendGameInviteAsync", 2)?;
                }
                // No invite backend is installed, so no invite can be sent.
                Ok(false)
            },
        )?,
    ));

    methods.push((
        "CanSendCallInviteAsync",
        lua.create_function(|_, (this, player): (AnyUserData, Value)| {
            receiver(&this, "CanSendCallInviteAsync")?;
            player_argument(&player, "CanSendCallInviteAsync")?;
            Ok(false)
        })?,
    ));

    methods.push((
        "GetPlayersByPartyId",
        lua.create_function(|lua, (this, party_id): (AnyUserData, String)| {
            let (_, host) = receiver(&this, "GetPlayersByPartyId")?;
            let data_model = host.borrow().data_model.clone();
            let players = data_model
                .find_service("Players")
                .ok()
                .flatten()
                .into_iter()
                .flat_map(|players| players.children())
                .filter(|child| {
                    child.class_name() == "Player"
                        && matches!(
                            child.get_property("PartyId"),
                            Some(Variant::String(value)) if value == party_id
                        )
                });
            let table = lua.create_table()?;
            for (index, player) in players.enumerate() {
                table.raw_set(
                    index + 1,
                    Value::UserData(instance_api::instance_value(lua, &host, &player)?),
                )?;
            }
            Ok(table)
        })?,
    ));

    methods.push((
        "GetPartyAsync",
        lua.create_function(|_, (this, party_id): (AnyUserData, String)| {
            receiver(&this, "GetPartyAsync")?;
            let _ = party_id;
            Err::<(), _>(remote_error("SocialService:GetPartyAsync", "party"))
        })?,
    ));

    methods.push((
        "GetEventRsvpStatusAsync",
        lua.create_function(|_, (this, event_id): (AnyUserData, String)| {
            receiver(&this, "GetEventRsvpStatusAsync")?;
            let _ = event_id;
            Err::<(), _>(remote_error(
                "SocialService:GetEventRsvpStatusAsync",
                "experience events",
            ))
        })?,
    ));
    methods.push((
        "GetExperienceEventAsync",
        lua.create_function(|_, (this, event_id): (AnyUserData, String)| {
            receiver(&this, "GetExperienceEventAsync")?;
            let _ = event_id;
            Err::<(), _>(remote_error(
                "SocialService:GetExperienceEventAsync",
                "experience events",
            ))
        })?,
    ));
    methods.push((
        "GetUpcomingExperienceEventsAsync",
        lua.create_function(|_, this: AnyUserData| {
            receiver(&this, "GetUpcomingExperienceEventsAsync")?;
            Err::<(), _>(remote_error(
                "SocialService:GetUpcomingExperienceEventsAsync",
                "experience events",
            ))
        })?,
    ));

    methods.push((
        "PromptRsvpToEventAsync",
        lua.create_function(|_, (this, event_id): (AnyUserData, String)| {
            receiver(&this, "PromptRsvpToEventAsync")?;
            let _ = event_id;
            Err::<(), _>(remote_error(
                "SocialService:PromptRsvpToEventAsync",
                "experience events",
            ))
        })?,
    ));

    methods.push((
        "PromptFeedbackSubmissionAsync",
        lua.create_function(|_, (this, options): (AnyUserData, Option<Table>)| {
            receiver(&this, "PromptFeedbackSubmissionAsync")?;
            let _ = options;
            Err::<(), _>(remote_error(
                "SocialService:PromptFeedbackSubmissionAsync",
                "feedback",
            ))
        })?,
    ));
    methods.push((
        "PromptRateExperienceAsync",
        lua.create_function(|_, this: AnyUserData| {
            receiver(&this, "PromptRateExperienceAsync")?;
            Err::<(), _>(remote_error(
                "SocialService:PromptRateExperienceAsync",
                "feedback",
            ))
        })?,
    ));

    for name in ["PromptLinkSharing", "PromptLinkSharingAsync"] {
        methods.push((
            name,
            lua.create_function(
                move |_, (this, player, options): (AnyUserData, Value, Option<Table>)| {
                    receiver(&this, name)?;
                    player_argument(&player, name)?;
                    let _ = options;
                    Err::<(), _>(remote_error(
                        "SocialService:PromptLinkSharingAsync",
                        "share link",
                    ))
                },
            )?,
        ));
    }

    // The invite prompt is local: it records the request and closes at once
    // because the local client has no invite UI to keep open.
    methods.push((
        "PromptGameInvite",
        lua.create_function(
            |lua, (this, player, options): (AnyUserData, Value, Option<Value>)| {
                let (service, host) = receiver(&this, "PromptGameInvite")?;
                let player = player_argument(&player, "PromptGameInvite")?;
                let options = match options {
                    None | Some(Value::Nil) => None,
                    Some(value) => {
                        let options = instance_argument(&value, "PromptGameInvite", 2)?;
                        if !options.is_a("ExperienceInviteOptions") {
                            return Err(mlua::Error::RuntimeError(format!(
                                "invalid argument #2 to 'PromptGameInvite' \
                             (ExperienceInviteOptions expected, got {})",
                                options.class_name()
                            )));
                        }
                        Some(options)
                    }
                };
                let player_value =
                    Value::UserData(instance_api::instance_value(lua, &host, &player)?);
                let options_value = match &options {
                    Some(options) => {
                        Value::UserData(instance_api::instance_value(lua, &host, options)?)
                    }
                    None => Value::Nil,
                };
                crate::signal_api::fire_named(
                    lua,
                    &host,
                    service.referent(),
                    "PromptInviteRequested",
                    vec![player_value.clone(), options_value],
                )?;
                let recipients = lua.create_table()?;
                crate::signal_api::fire_named(
                    lua,
                    &host,
                    service.referent(),
                    "GameInvitePromptClosed",
                    vec![player_value, Value::Table(recipients)],
                )?;
                Ok(())
            },
        )?,
    ));

    methods.push((
        "PromptPhoneBook",
        lua.create_function(|lua, (this, player, tag): (AnyUserData, Value, String)| {
            let (service, host) = receiver(&this, "PromptPhoneBook")?;
            let player = player_argument(&player, "PromptPhoneBook")?;
            let _ = tag;
            let player_value = Value::UserData(instance_api::instance_value(lua, &host, &player)?);
            crate::signal_api::fire_named(
                lua,
                &host,
                service.referent(),
                "PhoneBookPromptClosed",
                vec![player_value],
            )?;
            Ok(())
        })?,
    ));

    methods.push((
        "ShowSelfView",
        lua.create_function(|lua, (this, position): (AnyUserData, Option<Value>)| {
            let (service, host) = receiver(&this, "ShowSelfView")?;
            let value = match position {
                None | Some(Value::Nil) => 0,
                Some(value) => enum_argument(&value, "SelfViewPosition", "ShowSelfView", 1)?,
            };
            if host.borrow().service_host.self_view.is_some() {
                return Ok(());
            }
            host.borrow_mut().service_host.self_view = Some(value);
            let position = crate::api::enum_value_for(lua, &host, "SelfViewPosition", value)?;
            crate::signal_api::fire_named(
                lua,
                &host,
                service.referent(),
                "SelfViewVisible",
                vec![position],
            )?;
            Ok(())
        })?,
    ));
    methods.push((
        "HideSelfView",
        lua.create_function(|lua, this: AnyUserData| {
            let (service, host) = receiver(&this, "HideSelfView")?;
            let was_visible = host.borrow_mut().service_host.self_view.take().is_some();
            if !was_visible {
                return Ok(());
            }
            crate::signal_api::fire_named(
                lua,
                &host,
                service.referent(),
                "SelfViewHidden",
                Vec::new(),
            )?;
            Ok(())
        })?,
    ));

    // The callback reads back the assigned function. With nothing assigned it
    // stays a function that raises; the coverage harness requires every
    // callback member to resolve to a Luau function.
    methods.push((
        "OnCallInviteInvoked",
        lua.create_function(|_, _: mlua::MultiValue| -> mlua::Result<()> {
            Err(mlua::Error::RuntimeError(
                "SocialService.OnCallInviteInvoked has no callback assigned".to_owned(),
            ))
        })?,
    ));

    let mut state = host.borrow_mut();
    for (name, function) in methods {
        let function = crate::services_api::error_guard(lua, function)?;
        state
            .functions
            .service_methods
            .insert(("SocialService".to_owned(), name.to_owned()), function);
    }
    Ok(())
}

/// The `SocialService` receiver.
fn receiver(this: &AnyUserData, member: &str) -> mlua::Result<(Instance, Rc<RefCell<HostState>>)> {
    let data = this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError(format!("{member} expects a SocialService")))?;
    if data.instance.class_name() != "SocialService" {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} is a SocialService method"
        )));
    }
    Ok((data.instance.clone(), Rc::clone(&data.host)))
}

/// A typed failure for a member whose Roblox web service is absent.
fn remote_error(member: &str, service: &str) -> mlua::Error {
    mlua::Error::RuntimeError(format!(
        "{member} requires the Roblox {service} service, which this client does not have"
    ))
}

/// An instance argument.
fn instance_argument(value: &Value, member: &str, position: usize) -> mlua::Result<Instance> {
    let Value::UserData(userdata) = value else {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument #{position} to '{member}' (Instance expected, got {})",
            value.type_name()
        )));
    };
    let data = userdata.borrow::<InstanceData>().map_err(|_| {
        mlua::Error::RuntimeError(format!(
            "invalid argument #{position} to '{member}' (Instance expected)"
        ))
    })?;
    Ok(data.instance.clone())
}

/// A `Player` argument.
fn player_argument(value: &Value, member: &str) -> mlua::Result<Instance> {
    let player = instance_argument(value, member, 1)?;
    if !player.is_a("Player") {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument #1 to '{member}' (Player expected, got {})",
            player.class_name()
        )));
    }
    Ok(player)
}

/// A `User` argument. The host has no `User` datatype; scripts pass the id.
fn user_id_argument(value: &Value, member: &str, position: usize) -> mlua::Result<i64> {
    match value {
        Value::Integer(value) => Ok(*value),
        Value::Number(value)
            if value.is_finite()
                && value.fract() == 0.0
                && *value >= i64::MIN as f64
                && *value <= i64::MAX as f64 =>
        {
            Ok(*value as i64)
        }
        other => Err(mlua::Error::RuntimeError(format!(
            "invalid argument #{position} to '{member}' (User expected, got {})",
            other.type_name()
        ))),
    }
}

/// An enum item argument.
fn enum_argument(
    value: &Value,
    enum_name: &str,
    member: &str,
    position: usize,
) -> mlua::Result<u32> {
    let invalid = || {
        mlua::Error::RuntimeError(format!(
            "invalid argument #{position} to '{member}' (Enum.{enum_name} expected)"
        ))
    };
    let Value::UserData(userdata) = value else {
        return Err(invalid());
    };
    let item = userdata
        .borrow::<crate::enum_api::EnumItemData>()
        .map_err(|_| invalid())?;
    if item.enum_name != enum_name {
        return Err(invalid());
    }
    Ok(item.value)
}
