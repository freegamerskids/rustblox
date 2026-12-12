//! `AnimationTrack` binding.

use std::cell::RefCell;
use std::rc::Rc;

use crate::anim_api;
use crate::enum_api::EnumItemData;
use crate::host::HostState;
use mlua::{
    AnyUserData, Lua, MetaMethod, UserData, UserDataFields, UserDataMethods, Value, Variadic,
};

/// One `AnimationTrack` created by `Animator:LoadAnimation`.
pub(crate) struct TrackData {
    pub(crate) handle: u64,
    pub(crate) host: Rc<RefCell<HostState>>,
}

impl UserData for TrackData {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field("__type", "AnimationTrack");
        fields.add_field_method_get("Animation", |lua, this| {
            let info = anim_api::track_info(&this.host, this.handle)?;
            let instance = {
                let host = this.host.borrow();
                host.instance(info.animation)
            };
            match instance {
                Some(instance) => Ok(Value::UserData(crate::instance_api::instance_value(
                    lua, &this.host, &instance,
                )?)),
                None => Ok(Value::Nil),
            }
        });
        fields.add_field_method_get("IsPlaying", |_, this| {
            Ok(anim_api::track_info(&this.host, this.handle)?.is_playing)
        });
        fields.add_field_method_get("Length", |_, this| {
            Ok(anim_api::track_info(&this.host, this.handle)?.length)
        });
        fields.add_field_method_get("Looped", |_, this| {
            Ok(anim_api::track_info(&this.host, this.handle)?.looped)
        });
        fields.add_field_method_set("Looped", |_, this, value: Value| {
            let Value::Boolean(looped) = value else {
                return Err(mlua::Error::RuntimeError(
                    "AnimationTrack.Looped expects a boolean".to_owned(),
                ));
            };
            anim_api::set_track_looped(&this.host, this.handle, looped)
        });
        fields.add_field_method_get("Priority", |lua, this| {
            let info = anim_api::track_info(&this.host, this.handle)?;
            anim_api::enum_item_for_value(lua, &this.host, "AnimationPriority", info.priority)
        });
        fields.add_field_method_set("Priority", |_, this, value: Value| {
            let priority = enum_item(&value, "AnimationPriority")?;
            anim_api::set_track_priority(&this.host, this.handle, priority)
        });
        fields.add_field_method_get("Speed", |_, this| {
            Ok(anim_api::track_info(&this.host, this.handle)?.speed)
        });
        fields.add_field_method_get("TimePosition", |_, this| {
            Ok(anim_api::track_info(&this.host, this.handle)?.time_position)
        });
        fields.add_field_method_set("TimePosition", |_, this, value: Value| {
            let time = number(&value, "TimePosition")?;
            anim_api::set_track_time(&this.host, this.handle, time)
        });
        fields.add_field_method_get("WeightCurrent", |_, this| {
            Ok(anim_api::track_info(&this.host, this.handle)?.weight_current)
        });
        fields.add_field_method_get("WeightTarget", |_, this| {
            Ok(anim_api::track_info(&this.host, this.handle)?.weight_target)
        });
        fields.add_field_method_get("Stopped", |lua, this| {
            anim_api::track_signal(lua, &this.host, this.handle, "Stopped")
        });
        fields.add_field_method_get("Ended", |lua, this| {
            anim_api::track_signal(lua, &this.host, this.handle, "Ended")
        });
        fields.add_field_method_get("DidLoop", |lua, this| {
            anim_api::track_signal(lua, &this.host, this.handle, "DidLoop")
        });
        fields.add_field_method_get("KeyframeReached", |lua, this| {
            anim_api::track_signal(lua, &this.host, this.handle, "KeyframeReached")
        });
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("Play", |lua, this, args: Variadic<Value>| {
            let fade_time = optional_number(&args, 0, 0.1, "Play")?;
            let weight = optional_number(&args, 1, 1.0, "Play")? as f32;
            let speed = optional_number(&args, 2, 1.0, "Play")? as f32;
            anim_api::play_track(lua, &this.host, this.handle, fade_time, weight, speed)
        });
        methods.add_method("Stop", |lua, this, args: Variadic<Value>| {
            let fade_time = optional_number(&args, 0, 0.1, "Stop")?;
            anim_api::stop_track(lua, &this.host, this.handle, fade_time)
        });
        methods.add_method("Destroy", |lua, this, _: ()| {
            anim_api::stop_track(lua, &this.host, this.handle, 0.0)
        });
        methods.add_method("AdjustSpeed", |_, this, args: Variadic<Value>| {
            let speed = optional_number(&args, 0, 1.0, "AdjustSpeed")? as f32;
            anim_api::adjust_track_speed(&this.host, this.handle, speed)
        });
        methods.add_method("AdjustWeight", |_, this, args: Variadic<Value>| {
            let weight = optional_number(&args, 0, 1.0, "AdjustWeight")? as f32;
            let fade_time = optional_number(&args, 1, 0.1, "AdjustWeight")?;
            anim_api::adjust_track_weight(&this.host, this.handle, weight, fade_time)
        });
        methods.add_method("GetMarkerReachedSignal", |lua, this, name: String| {
            anim_api::track_signal(lua, &this.host, this.handle, &format!("marker:{name}"))
        });
        methods.add_method("GetTimeOfKeyframe", |_, this, name: String| {
            anim_api::track_marker_time(&this.host, this.handle, &name)
        });
        // Animation-graph parameters and targets. The values are host state
        // keyed by track handle; nothing in this host builds an animation
        // graph, so `GetParameterDefaults` reads the attributes of an
        // `AnimationGraphDefinition` child when a place supplies one.
        methods.add_method(
            "SetParameter",
            |lua, this, (key, value): (String, Value)| {
                let converted = crate::convert::lua_to_variant(lua, &this.host, &value, None)
                    .map_err(mlua::Error::from)?;
                let converted = match converted {
                    rbx_variant::Variant::Float32(value) if !value.is_finite() => {
                        rbx_variant::Variant::Float32(0.0)
                    }
                    rbx_variant::Variant::Float64(value) if !value.is_finite() => {
                        rbx_variant::Variant::Float64(0.0)
                    }
                    value => value,
                };
                this.host
                    .borrow_mut()
                    .track_parameters
                    .entry(this.handle)
                    .or_default()
                    .insert(key, converted);
                Ok(())
            },
        );
        methods.add_method("GetParameter", |lua, this, key: String| {
            let value = this
                .host
                .borrow()
                .track_parameters
                .get(&this.handle)
                .and_then(|parameters| parameters.get(&key).cloned());
            match value {
                Some(value) => crate::convert::variant_to_lua(lua, &this.host, &value)
                    .map_err(mlua::Error::from),
                None => Ok(Value::Nil),
            }
        });
        methods.add_method("GetParameterDefaults", |lua, this, ()| {
            let table = lua.create_table()?;
            let animation = anim_api::track_info(&this.host, this.handle)
                .ok()
                .and_then(|info| this.host.borrow().instance(info.animation));
            let Some(animation) = animation else {
                return Ok(table);
            };
            for child in animation.descendants() {
                if child.class_name() != "AnimationGraphDefinition" {
                    continue;
                }
                if let Some(rbx_variant::Variant::Attributes(attributes)) =
                    child.get_property("Attributes")
                {
                    for (name, value) in attributes {
                        table.set(
                            name,
                            crate::convert::variant_to_lua(lua, &this.host, &value)
                                .map_err(mlua::Error::from)?,
                        )?;
                    }
                }
            }
            Ok(table)
        });
        methods.add_method("SetTargetInstance", |_, this, (name, target): (String, Value)| {
            let referent = match target {
                Value::Nil => None,
                Value::UserData(userdata) => Some(
                    userdata
                        .borrow::<crate::instance_api::InstanceData>()
                        .map_err(|_| {
                            mlua::Error::RuntimeError(
                                "invalid argument #2 to 'SetTargetInstance' (Instance expected)"
                                    .to_owned(),
                            )
                        })?
                        .instance
                        .referent(),
                ),
                other => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "invalid argument #2 to 'SetTargetInstance' (Instance expected, got {})",
                        other.type_name()
                    )));
                }
            };
            this.host
                .borrow_mut()
                .track_targets
                .insert((this.handle, name), referent);
            Ok(())
        });
        methods.add_method("GetTargetInstance", |lua, this, name: String| {
            let referent = this
                .host
                .borrow()
                .track_targets
                .get(&(this.handle, name))
                .copied()
                .flatten();
            let target = referent.and_then(|referent| this.host.borrow().instance(referent));
            match target {
                Some(target) => Ok(Value::UserData(crate::instance_api::instance_value(
                    lua, &this.host, &target,
                )?)),
                None => Ok(Value::Nil),
            }
        });
        methods.add_method("GetTargetNames", |lua, this, ()| {
            let names: Vec<String> = this
                .host
                .borrow()
                .track_targets
                .keys()
                .filter(|(handle, _)| *handle == this.handle)
                .map(|(_, name)| name.clone())
                .collect();
            let table = lua.create_table()?;
            for (index, name) in names.iter().enumerate() {
                table.raw_set(index + 1, lua.create_string(name)?)?;
            }
            Ok(Value::Table(table))
        });
        methods.add_method("GetInternalDebugData", |lua, this, ()| {
            let info = anim_api::track_info(&this.host, this.handle)?;
            let table = lua.create_table()?;
            table.set("Length", info.length)?;
            table.set("TimePosition", info.time_position)?;
            table.set("Speed", info.speed)?;
            table.set("WeightCurrent", info.weight_current)?;
            table.set("WeightTarget", info.weight_target)?;
            table.set("IsPlaying", info.is_playing)?;
            let _ = lua;
            Ok(table)
        });
        methods.add_meta_method(MetaMethod::ToString, |_, this, ()| {
            let info = anim_api::track_info(&this.host, this.handle)?;
            Ok(format!(
                "AnimationTrack(Length:{}, TimePosition:{})",
                info.length, info.time_position
            ))
        });
    }
}

/// Returns the cached userdata for a track, creating it on first exposure.
pub(crate) fn track_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    handle: u64,
) -> mlua::Result<AnyUserData> {
    let cached = host.borrow().animation_tracks.get(&handle).cloned();
    if let Some(cached) = cached {
        return Ok(cached);
    }
    let value = lua.create_userdata(TrackData {
        handle,
        host: Rc::clone(host),
    })?;
    host.borrow_mut()
        .animation_tracks
        .insert(handle, value.clone());
    Ok(value)
}

fn number(value: &Value, field: &str) -> mlua::Result<f32> {
    match value {
        Value::Number(number) => Ok(*number as f32),
        Value::Integer(integer) => Ok(*integer as f32),
        other => Err(mlua::Error::RuntimeError(format!(
            "AnimationTrack.{field} expects a number, got {}",
            other.type_name()
        ))),
    }
}

fn optional_number(args: &[Value], index: usize, default: f64, member: &str) -> mlua::Result<f64> {
    match args.get(index) {
        None | Some(Value::Nil) => Ok(default),
        Some(Value::Number(number)) => Ok(*number),
        Some(Value::Integer(integer)) => Ok(*integer as f64),
        Some(other) => Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{member}' (number expected, got {})",
            other.type_name()
        ))),
    }
}

fn enum_item(value: &Value, enum_name: &str) -> mlua::Result<u32> {
    let Value::UserData(userdata) = value else {
        return Err(mlua::Error::RuntimeError(format!(
            "an {enum_name} item expected, got {}",
            value.type_name()
        )));
    };
    let item = userdata
        .borrow::<EnumItemData>()
        .map_err(|_| mlua::Error::RuntimeError(format!("an {enum_name} item expected")))?;
    if item.enum_name != enum_name {
        return Err(mlua::Error::RuntimeError(format!(
            "an {enum_name} item expected, got {}",
            item.enum_name
        )));
    }
    Ok(item.value)
}
