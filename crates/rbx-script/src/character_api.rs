//! Host wiring for the [`crate::CharacterService`] boundary.
//!
//! This module exposes `Humanoid` methods and the `Player` character loader to
//! Luau, converts their arguments into the plain values the service takes,
//! and turns engine-raised [`SignalEmission`] values back into script
//! signals. It owns no character state.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, Value};
use rbx_math::Vector3;
use rbx_variant::Ref;

use crate::character::{CharacterError, CharacterService, PropertyWrite};
use crate::convert::{lua_to_variant, variant_to_lua};
use crate::enum_api;
use crate::error::ScriptError;
use crate::host::{HostState, flush, is_a};
use crate::instance_api::{self, InstanceData};
use crate::signal_api;
use crate::world::{EventArg, SignalEmission, SignalTarget};

/// The `Humanoid` methods answered by the character service.
const HUMANOID_METHODS: [&str; 10] = [
    "ChangeState",
    "GetMoveVelocity",
    "GetRelativeVelocityAtFloor",
    "GetState",
    "GetStateEnabled",
    "Move",
    "MoveTo",
    "SetStateEnabled",
    "TakeDamage",
    "takeDamage",
];

/// Creates the character method functions and stores them for member lookup.
pub(crate) fn install(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let mut methods: HashMap<&'static str, Function> = HashMap::new();
    methods.insert(
        "ChangeState",
        lua.create_function(|lua, (this, state): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            let state = enum_number(&state)?;
            call_service(lua, &host, move |service| {
                service.humanoid_change_state(instance.referent(), state)
            })?;
            Ok(())
        })?,
    );
    methods.insert(
        "SetStateEnabled",
        lua.create_function(|lua, (this, state, enabled): (AnyUserData, Value, bool)| {
            let (instance, host) = instance_self(&this)?;
            let state = enum_number(&state)?;
            call_service(lua, &host, move |service| {
                service.humanoid_set_state_enabled(instance.referent(), state, enabled)
            })?;
            Ok(())
        })?,
    );
    methods.insert(
        "GetState",
        lua.create_function(|lua, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            let Some(service) = service(&host) else {
                return Err(mlua::Error::from(ScriptError::from(
                    CharacterError::NoService,
                )));
            };
            let state = service.borrow_mut().humanoid_get_state(instance.referent());
            state_value(lua, &host, state)
        })?,
    );
    methods.insert(
        "GetStateEnabled",
        lua.create_function(|_, (this, state): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            let state = enum_number(&state)?;
            let Some(service) = service(&host) else {
                return Err(mlua::Error::from(ScriptError::from(
                    CharacterError::NoService,
                )));
            };
            let enabled = service
                .borrow_mut()
                .humanoid_get_state_enabled(instance.referent(), state);
            Ok(enabled)
        })?,
    );
    methods.insert(
        "Move",
        lua.create_function(
            |lua, (this, direction, relative_to_camera): (AnyUserData, Value, Option<bool>)| {
                let (instance, host) = instance_self(&this)?;
                let direction = vector(&host, &direction, "Move", 1)?;
                let humanoid = if instance.is_a("Humanoid") {
                    instance.referent()
                } else {
                    // `Player:Move` drives the Humanoid of the player's
                    // current character. The default control module binds it
                    // as its move function.
                    let character = match instance.get_property("Character") {
                        Some(rbx_variant::Variant::Ref(Some(referent))) => {
                            host.borrow().instance(referent)
                        }
                        _ => None,
                    }
                    .ok_or_else(|| {
                        mlua::Error::RuntimeError(
                            "Player.Move: the player has no character".to_owned(),
                        )
                    })?;
                    let humanoid =
                        character
                            .find_first_child_of_class("Humanoid")
                            .ok_or_else(|| {
                                mlua::Error::RuntimeError(
                                    "Player.Move: the character has no Humanoid".to_owned(),
                                )
                            })?;
                    humanoid.referent()
                };
                call_service(lua, &host, move |service| {
                    service.humanoid_move(humanoid, direction, relative_to_camera.unwrap_or(false))
                })?;
                Ok(())
            },
        )?,
    );
    methods.insert(
        "MoveTo",
        lua.create_function(
            |lua, (this, location, part): (AnyUserData, Value, Option<Value>)| {
                let (instance, host) = instance_self(&this)?;
                let location = vector(&host, &location, "MoveTo", 1)?;
                let part = match part {
                    Some(Value::Nil) | None => None,
                    Some(value) => Some(instance_ref(&value, "MoveTo", 2)?),
                };
                call_service(lua, &host, move |service| {
                    service.humanoid_move_to(instance.referent(), location, part)
                })?;
                Ok(())
            },
        )?,
    );
    methods.insert(
        "TakeDamage",
        lua.create_function(|lua, (this, amount): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            let amount = amount_number(&amount, "TakeDamage", 1)?;
            call_service(lua, &host, move |service| {
                service.humanoid_take_damage(instance.referent(), amount)
            })?;
            Ok(())
        })?,
    );
    methods.insert(
        "takeDamage",
        lua.create_function(|lua, (this, amount): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            let amount = amount_number(&amount, "takeDamage", 1)?;
            call_service(lua, &host, move |service| {
                service.humanoid_take_damage(instance.referent(), amount)
            })?;
            Ok(())
        })?,
    );
    methods.insert(
        "GetMoveVelocity",
        lua.create_function(|lua, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            let Some(service) = service(&host) else {
                return Err(mlua::Error::from(ScriptError::from(
                    CharacterError::NoService,
                )));
            };
            let velocity = service
                .borrow_mut()
                .humanoid_get_move_velocity(instance.referent());
            crate::datatypes::create_userdata(lua, Vector3::new(velocity.x, velocity.y, velocity.z))
                .map(Value::UserData)
        })?,
    );
    methods.insert(
        "GetRelativeVelocityAtFloor",
        lua.create_function(|lua, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            let Some(service) = service(&host) else {
                return Err(mlua::Error::from(ScriptError::from(
                    CharacterError::NoService,
                )));
            };
            let velocity = service
                .borrow_mut()
                .humanoid_get_relative_velocity_at_floor(instance.referent());
            crate::datatypes::create_userdata(lua, Vector3::new(velocity.x, velocity.y, velocity.z))
                .map(Value::UserData)
        })?,
    );
    let load = lua.create_function(|lua, this: AnyUserData| {
        let (instance, host) = instance_self(&this)?;
        call_service(lua, &host, move |service| {
            service.player_load_character(instance.referent())
        })?;
        Ok(())
    })?;
    methods.insert("LoadCharacter", load.clone());
    methods.insert("LoadCharacterAsync", load);
    host.borrow_mut().functions.character_methods = methods;
    Ok(())
}

/// The character method for `instance` and `key`, when the class exposes it.
pub(crate) fn member_function(
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    key: &str,
) -> Option<Function> {
    let class = instance.class_name();
    let metadata = host.borrow().metadata.clone();
    let humanoid = is_a(metadata.as_ref(), class, "Humanoid") || class == "Humanoid";
    let player = is_a(metadata.as_ref(), class, "Player") || class == "Player";
    let allowed = (humanoid && HUMANOID_METHODS.contains(&key))
        || (player && matches!(key, "LoadCharacter" | "LoadCharacterAsync" | "Move"));
    if !allowed {
        return None;
    }
    host.borrow().functions.character_methods.get(key).cloned()
}

/// Applies a delegated `Humanoid` or `Player` property write.
///
/// Returns whether the character service handled the member; `false` lets the
/// ordinary stored-property path continue.
pub(crate) fn write_member(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    name: &str,
    value: &Value,
) -> Result<bool, ScriptError> {
    let class = instance.class_name();
    let metadata = host.borrow().metadata.clone();
    let humanoid = is_a(metadata.as_ref(), class, "Humanoid") || class == "Humanoid";
    let player = is_a(metadata.as_ref(), class, "Player") || class == "Player";
    if !humanoid && !player {
        return Ok(false);
    }
    let Some(service) = service(host) else {
        return Ok(false);
    };
    let expected = metadata.property_type(class, name);
    // `Humanoid.Jump` treats a nil assignment as false. The default control
    // module computes `GetIsJumping() or (touchJumpController and ...)`, which
    // is nil on a desktop with no touch jump button.
    let variant = if matches!(value, Value::Nil) && humanoid && name == "Jump" {
        rbx_variant::Variant::Bool(false)
    } else {
        lua_to_variant(lua, host, value, expected)?
    };
    let referent = instance.referent();
    let outcome = {
        let mut service = service.borrow_mut();
        if humanoid {
            service.write_humanoid_property(referent, name, &variant)
        } else {
            service.write_player_property(referent, name, &variant)
        }
    }
    .map_err(ScriptError::from)?;
    let Some(outcome) = outcome else {
        return Ok(false);
    };
    match outcome.action {
        PropertyWrite::Store(value) => instance.set_property(name, value)?,
        PropertyWrite::Ignore | PropertyWrite::Handled => {}
    }
    flush(lua, host)?;
    fire_emissions(lua, host, &outcome.signals)?;
    Ok(true)
}

/// Notifies the character service that a `BasePart` property was written.
pub(crate) fn notify_part_written(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    part: Ref,
    property: &str,
) -> Result<(), ScriptError> {
    let Some(service) = service(host) else {
        return Ok(());
    };
    let emissions = {
        let mut service = service.borrow_mut();
        service.base_part_property_written(part, property)
    }
    .map_err(ScriptError::from)?;
    fire_emissions(lua, host, &emissions)
}

/// Fires every engine-raised signal, in order.
pub(crate) fn fire_emissions(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    emissions: &[SignalEmission],
) -> Result<(), ScriptError> {
    for emission in emissions {
        match &emission.target {
            SignalTarget::Named(name) => {
                let mut args = Vec::with_capacity(emission.args.len());
                for arg in &emission.args {
                    args.push(event_arg_value(lua, host, arg)?);
                }
                signal_api::fire_named(lua, host, emission.instance, name, args)?;
            }
            SignalTarget::Changed { property } => {
                let Some(instance) = host.borrow().instance(emission.instance) else {
                    continue;
                };
                let name = Value::String(lua.create_string(property)?);
                signal_api::fire_dom_signal(lua, host, instance.changed_signal(), vec![name])?;
                signal_api::fire_dom_signal(
                    lua,
                    host,
                    instance.get_property_changed_signal(property),
                    Vec::new(),
                )?;
            }
        }
    }
    Ok(())
}

fn event_arg_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    arg: &EventArg,
) -> Result<Value, ScriptError> {
    match arg {
        EventArg::Value(value) => variant_to_lua(lua, host, value),
        EventArg::Enum { enumeration, value } => {
            let metadata = host.borrow().metadata.clone();
            let Some(item) = metadata.enum_items(enumeration).and_then(|items| {
                items
                    .into_iter()
                    .find(|(_, item)| item == value)
                    .map(|(name, _)| name)
            }) else {
                return Ok(Value::Integer(i64::from(*value)));
            };
            let item = enum_api::item_value(lua, host, enumeration, &item)?;
            Ok(Value::UserData(item))
        }
        EventArg::Instance(referent) => match referent {
            Some(referent) => match host.borrow().instance(*referent) {
                Some(instance) => Ok(Value::UserData(instance_api::instance_value(
                    lua, host, &instance,
                )?)),
                None => Ok(Value::Nil),
            },
            None => Ok(Value::Nil),
        },
    }
}

fn call_service(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    call: impl FnOnce(&mut dyn CharacterService) -> Result<Vec<SignalEmission>, CharacterError>,
) -> mlua::Result<()> {
    let Some(service) = service(host) else {
        return Err(mlua::Error::from(ScriptError::from(
            CharacterError::NoService,
        )));
    };
    let result = {
        let mut service = service.borrow_mut();
        call(&mut *service)
    };
    let emissions = result.map_err(|error| mlua::Error::from(ScriptError::from(error)))?;
    fire_emissions(lua, host, &emissions).map_err(mlua::Error::from)
}

fn service(host: &Rc<RefCell<HostState>>) -> Option<Rc<RefCell<dyn CharacterService>>> {
    host.borrow().character.clone()
}

fn instance_self(this: &AnyUserData) -> mlua::Result<(rbx_dom::Instance, Rc<RefCell<HostState>>)> {
    let data = this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError("expected an Instance".to_owned()))?;
    Ok((data.instance.clone(), Rc::clone(&data.host)))
}

fn state_value(lua: &Lua, host: &Rc<RefCell<HostState>>, value: u32) -> mlua::Result<Value> {
    let metadata = host.borrow().metadata.clone();
    let Some(name) = metadata.enum_items("HumanoidStateType").and_then(|items| {
        items
            .into_iter()
            .find(|(_, item)| *item == value)
            .map(|(name, _)| name)
    }) else {
        return Err(mlua::Error::RuntimeError(format!(
            "unknown HumanoidStateType value {value}"
        )));
    };
    let item =
        enum_api::item_value(lua, host, "HumanoidStateType", &name).map_err(mlua::Error::from)?;
    Ok(Value::UserData(item))
}

fn enum_number(value: &Value) -> mlua::Result<u32> {
    match value {
        Value::UserData(userdata) if userdata.is::<enum_api::EnumItemData>() => userdata
            .borrow::<enum_api::EnumItemData>()
            .map(|item| item.value)
            .map_err(|error| mlua::Error::RuntimeError(error.to_string())),
        Value::Integer(value) => u32::try_from(*value)
            .map_err(|_| mlua::Error::RuntimeError("invalid enum value".to_owned())),
        Value::Number(value) if value.is_finite() && *value >= 0.0 => Ok(*value as u32),
        other => Err(mlua::Error::RuntimeError(format!(
            "expected an EnumItem, got {}",
            other.type_name()
        ))),
    }
}

fn vector(
    host: &Rc<RefCell<HostState>>,
    value: &Value,
    member: &str,
    position: usize,
) -> mlua::Result<Vector3> {
    let _ = host;
    crate::datatypes::userdata::<Vector3>(value, "Vector3").map_err(|error| {
        mlua::Error::RuntimeError(format!(
            "invalid argument #{position} to '{member}' ({error})"
        ))
    })
}

fn amount_number(value: &Value, member: &str, position: usize) -> mlua::Result<f32> {
    match value {
        Value::Integer(value) => Ok(*value as f32),
        Value::Number(value) if value.is_finite() => Ok(*value as f32),
        other => Err(mlua::Error::RuntimeError(format!(
            "invalid argument #{position} to '{member}' (number expected, got {})",
            other.type_name()
        ))),
    }
}

fn instance_ref(value: &Value, member: &str, position: usize) -> mlua::Result<Ref> {
    match value {
        Value::UserData(userdata) if userdata.is::<InstanceData>() => {
            let instance = userdata
                .borrow::<InstanceData>()
                .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
            Ok(instance.instance.referent())
        }
        other => Err(mlua::Error::RuntimeError(format!(
            "invalid argument #{position} to '{member}' (Instance expected, got {})",
            other.type_name()
        ))),
    }
}
