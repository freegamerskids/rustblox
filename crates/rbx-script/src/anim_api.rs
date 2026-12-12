//! Host wiring for [`crate::anim::AnimProvider`].
//!
//! This module exposes `TweenService` and `Animator` methods, creates the
//! `Tween`/`AnimationTrack` userdata, converts arguments into the provider's
//! plain snapshots, applies deferred property writes and dispatches the
//! resulting signals. It owns no timeline state: every operation is delegated
//! to the provider installed on the context.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, Table, Value};
use rbx_dom::Instance;
use rbx_variant::{Variant, VariantType};

use crate::anim::{
    AnimError, AnimProvider, AnimWrite, AnimationEvent, PlaybackState, TrackHandle, TrackInfo,
    TweenEvent, TweenHandle,
};
use crate::convert::lua_to_variant;
use crate::datatypes::tween::{expect_tween_info, tween_value};
use crate::enum_api::{self, EnumItemData};
use crate::error::ScriptError;
use crate::host::{self, HostState};
use crate::instance_api;

/// Signal domain of `Tween` objects.
pub(crate) const TWEEN_DOMAIN: u16 = 0;
/// Signal domain of `AnimationTrack` objects.
pub(crate) const TRACK_DOMAIN: u16 = 1;

/// The `TweenService` functions answered by the provider.
const TWEEN_METHODS: [&str; 3] = ["Create", "GetValue", "GetValueFromTweenInfo"];

/// The `Animator` functions answered by the provider.
const ANIMATOR_METHODS: [&str; 7] = [
    "ApplyJointVelocities",
    "GetPlayingAnimationTracks",
    "GetPlayingAnimationTracksCoreScript",
    "GetTrackByAnimationId",
    "LoadAnimation",
    "RegisterEvaluationParallelCallback",
    "StepAnimations",
];

/// Creates the tween and animation functions and stores them for member
/// lookup.
pub(crate) fn install(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let mut functions = Vec::new();
    functions.push((
        "Create",
        lua.create_function(
            |lua, (this, target, info, goals): (AnyUserData, Value, Value, Value)| {
                let (_service, host) = instance_self(&this)?;
                let instance = expect_instance(&target, "Create")?;
                let info = expect_tween_info(&info)?;
                let Value::Table(table) = goals else {
                    return Err(mlua::Error::RuntimeError(
                        "invalid argument #3 to 'Create' (table expected)".to_owned(),
                    ));
                };
                let goals = goal_table(lua, &host, &instance, table)?;
                let provider = provider(&host)?;
                let handle = provider
                    .borrow_mut()
                    .create_tween(instance.referent(), &info, &goals)
                    .map_err(to_lua)?;
                Ok(Value::UserData(tween_value(
                    lua,
                    &host,
                    handle.0,
                    instance.referent(),
                    info,
                )?))
            },
        )?,
    ));
    functions.push((
        "GetValue",
        lua.create_function(
            |_, (this, alpha, style, direction): (AnyUserData, Value, Value, Value)| {
                let (_instance, host) = instance_self(&this)?;
                let alpha = number(&alpha, "GetValue")? as f32;
                let style = enum_value(&style, "EasingStyle", "GetValue")?;
                let direction = enum_value(&direction, "EasingDirection", "GetValue")?;
                let provider = provider(&host).map_err(script_to_lua)?;
                let value = provider
                    .borrow_mut()
                    .get_value(alpha, style, direction)
                    .map_err(to_lua)?;
                Ok(value)
            },
        )?,
    ));
    functions.push((
        "GetValueFromTweenInfo",
        lua.create_function(|_, (this, info, alpha): (AnyUserData, Value, Value)| {
            let (_instance, host) = instance_self(&this)?;
            let info = expect_tween_info(&info)?;
            let alpha = number(&alpha, "GetValueFromTweenInfo")? as f32;
            let provider = provider(&host).map_err(script_to_lua)?;
            let value = provider
                .borrow_mut()
                .get_value(alpha, info.easing_style, info.easing_direction)
                .map_err(to_lua)?;
            Ok(value)
        })?,
    ));
    functions.push((
        "LoadAnimation",
        lua.create_function(|lua, (this, animation): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            let metadata = host.borrow().metadata.clone();
            // The legacy `Humanoid:LoadAnimation` is still what the default
            // `Animate` script calls. It forwards to the character's
            // `Animator`, creating one on demand.
            let animator = if host::is_a(metadata.as_ref(), instance.class_name(), "Animator") {
                instance
            } else if host::is_a(metadata.as_ref(), instance.class_name(), "Humanoid") {
                match instance.find_first_child_of_class("Animator") {
                    Some(animator) => animator,
                    None => {
                        let dom = host.borrow().dom.clone();
                        let animator = dom.new_instance("Animator").map_err(|error| {
                            mlua::Error::RuntimeError(format!(
                                "LoadAnimation could not create an Animator: {error}"
                            ))
                        })?;
                        animator.set_parent(Some(&instance)).map_err(|error| {
                            mlua::Error::RuntimeError(format!(
                                "LoadAnimation could not parent the Animator: {error}"
                            ))
                        })?;
                        animator
                    }
                }
            } else {
                return Err(mlua::Error::RuntimeError(format!(
                    "LoadAnimation is not a valid member of {}",
                    instance.class_name()
                )));
            };
            let animation_instance = expect_instance(&animation, "LoadAnimation")?;
            let provider = provider(&host)?;
            let handle = provider
                .borrow_mut()
                .load_animation(animator.referent(), animation_instance.referent())
                .map_err(to_lua)?;
            Ok(Value::UserData(crate::datatypes::animation::track_value(
                lua, &host, handle.0,
            )?))
        })?,
    ));
    functions.push((
        "GetPlayingAnimationTracks",
        lua.create_function(|lua, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_animator(&host, &instance, "GetPlayingAnimationTracks")?;
            playing_tracks_value(lua, &host, &instance)
        })?,
    ));
    functions.push((
        "StepAnimations",
        lua.create_function(|lua, (this, delta): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            require_animator(&host, &instance, "StepAnimations")?;
            let delta = match delta {
                Value::Number(value) => value,
                Value::Integer(value) => value as f64,
                other => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "invalid argument #1 to 'StepAnimations' (number expected, got {})",
                        other.type_name()
                    )));
                }
            };
            advance_animations(lua, &host, delta).map_err(script_to_lua)?;
            apply_animation_transforms(&host).map_err(script_to_lua)?;
            Ok(())
        })?,
    ));
    functions.push((
        "GetTrackByAnimationId",
        lua.create_function(|lua, (this, id): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            require_animator(&host, &instance, "GetTrackByAnimationId")?;
            let id = match id {
                Value::String(text) => text
                    .to_str()
                    .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?
                    .to_string(),
                other => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "invalid argument #1 to 'GetTrackByAnimationId' (ContentId expected, got {})",
                        other.type_name()
                    )));
                }
            };
            let handles = {
                let provider = provider(&host)?;
                provider.borrow_mut().playing_tracks(instance.referent())
            };
            for handle in handles {
                let info = {
                    let provider = provider(&host)?;
                    provider.borrow_mut().track_info(handle)
                };
                let Some(info) = info else { continue };
                let animation = host.borrow().instance(info.animation);
                let Some(animation) = animation else {
                    continue;
                };
                let matches = matches!(
                    animation.get_property("AnimationId"),
                    Some(Variant::ContentId(content)) if content.0 == id
                );
                if matches {
                    return Ok(Value::UserData(
                        crate::datatypes::animation::track_value(lua, &host, handle.0)?,
                    ));
                }
            }
            Ok(Value::Nil)
        })?,
    ));
    functions.push((
        "ApplyJointVelocities",
        lua.create_function(|_, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_animator(&host, &instance, "ApplyJointVelocities")?;
            Err::<(), _>(mlua::Error::RuntimeError(
                "Animator:ApplyJointVelocities requires the physics assembly velocities, \
                 which this host does not compute; drive joints through AnimationTracks"
                    .to_owned(),
            ))
        })?,
    ));
    functions.push((
        "RegisterEvaluationParallelCallback",
        lua.create_function(|_, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_animator(&host, &instance, "RegisterEvaluationParallelCallback")?;
            Err::<(), _>(mlua::Error::RuntimeError(
                "Animator:RegisterEvaluationParallelCallback requires parallel Luau animation \
                 evaluation, which this host does not run"
                    .to_owned(),
            ))
        })?,
    ));
    // The core-facing spelling of the same read; the pinned AvatarMood
    // CoreScript calls it and the reflected name is core-only.
    let playing_tracks = functions
        .iter()
        .find(|(name, _)| *name == "GetPlayingAnimationTracks")
        .map(|(_, function)| function.clone());
    let mut state = host.borrow_mut();
    for (name, function) in functions {
        state.functions.anim_methods.insert(name, function);
    }
    if let Some(function) = playing_tracks {
        state
            .functions
            .anim_methods
            .insert("GetPlayingAnimationTracksCoreScript", function);
    }
    Ok(())
}

/// The tween or animation method for `class` and `key`, when the class
/// exposes it.
pub(crate) fn member_function(
    host: &Rc<RefCell<HostState>>,
    class: &str,
    key: &str,
) -> Option<Function> {
    let state = host.borrow();
    let function = state.functions.anim_methods.get(key)?.clone();
    let metadata = state.metadata.clone();
    drop(state);
    let allowed = if TWEEN_METHODS.contains(&key) {
        host::is_a(metadata.as_ref(), class, "TweenService")
    } else if ANIMATOR_METHODS.contains(&key) {
        host::is_a(metadata.as_ref(), class, "Animator")
            || (key == "LoadAnimation" && host::is_a(metadata.as_ref(), class, "Humanoid"))
    } else {
        false
    };
    allowed.then_some(function)
}

/// The enum item for `enum_name` and `value`.
pub(crate) fn enum_item_for_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    enum_name: &str,
    value: u32,
) -> mlua::Result<Value> {
    let items = {
        let state = host.borrow();
        state.metadata.enum_items(enum_name).unwrap_or_default()
    };
    if let Some((name, _)) = items.iter().find(|(_, item)| *item == value) {
        let item = enum_api::item_value(lua, host, enum_name, name)?;
        return Ok(Value::UserData(item));
    }
    Ok(Value::Integer(i64::from(value)))
}

/// The `PlaybackState` enum item for a tween state.
pub(crate) fn playback_state_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    state: PlaybackState,
) -> mlua::Result<Value> {
    let item = enum_api::item_value(lua, host, "PlaybackState", state.name())?;
    Ok(Value::UserData(item))
}

/// The signal userdata for a `Tween` event.
pub(crate) fn tween_signal(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    handle: u64,
    name: &str,
) -> mlua::Result<AnyUserData> {
    let signal = crate::signal_api::HostSignal::Object {
        domain: TWEEN_DOMAIN,
        id: handle,
        name: name.to_owned(),
    };
    Ok(crate::signal_api::signal_value(lua, host, signal)?)
}

/// The signal userdata for an `AnimationTrack` event.
pub(crate) fn track_signal(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    handle: u64,
    name: &str,
) -> mlua::Result<AnyUserData> {
    let signal = crate::signal_api::HostSignal::Object {
        domain: TRACK_DOMAIN,
        id: handle,
        name: name.to_owned(),
    };
    Ok(crate::signal_api::signal_value(lua, host, signal)?)
}

/// A read-only snapshot of a track.
pub(crate) fn track_info(host: &Rc<RefCell<HostState>>, handle: u64) -> mlua::Result<TrackInfo> {
    let provider = provider(host).map_err(script_to_lua)?;
    provider
        .borrow_mut()
        .track_info(TrackHandle(handle))
        .ok_or_else(|| to_lua(AnimError::UnknownTrack(handle)))
}

/// The current playback state as a `PlaybackState` enum item.
pub(crate) fn tween_state_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    handle: u64,
) -> mlua::Result<Value> {
    let provider = provider(host).map_err(script_to_lua)?;
    let state = provider
        .borrow_mut()
        .tween_state(TweenHandle(handle))
        .ok_or_else(|| to_lua(AnimError::UnknownTween(handle)))?;
    playback_state_value(lua, host, state)
}

/// Plays a tween and fires the completion events of every tween it displaces.
pub(crate) fn play_tween(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    handle: u64,
) -> mlua::Result<()> {
    let events = {
        let provider = provider(host).map_err(script_to_lua)?;
        provider
            .borrow_mut()
            .play_tween(TweenHandle(handle))
            .map_err(to_lua)?
    };
    for event in events {
        fire_tween_event(lua, host, event)?;
    }
    Ok(())
}

/// Pauses a tween.
pub(crate) fn pause_tween(host: &Rc<RefCell<HostState>>, handle: u64) -> mlua::Result<()> {
    let provider = provider(host).map_err(script_to_lua)?;
    provider
        .borrow_mut()
        .pause_tween(TweenHandle(handle))
        .map_err(to_lua)
}

/// Cancels a tween and fires its completion event.
pub(crate) fn cancel_tween(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    handle: u64,
) -> mlua::Result<()> {
    let events = {
        let provider = provider(host).map_err(script_to_lua)?;
        provider
            .borrow_mut()
            .cancel_tween(TweenHandle(handle))
            .map_err(to_lua)?
    };
    for event in events {
        fire_tween_event(lua, host, event)?;
    }
    Ok(())
}

/// Plays or restarts a track and fires `Animator.AnimationPlayed`.
pub(crate) fn play_track(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    handle: u64,
    fade_time: f64,
    weight: f32,
    speed: f32,
) -> mlua::Result<()> {
    let events = {
        let provider = provider(host).map_err(script_to_lua)?;
        provider
            .borrow_mut()
            .play_track(TrackHandle(handle), fade_time, weight, speed)
            .map_err(to_lua)?
    };
    for event in events {
        fire_animation_event(lua, host, event)?;
    }
    Ok(())
}

/// Stops a track and fires `Stopped`/`Ended`.
pub(crate) fn stop_track(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    handle: u64,
    fade_time: f64,
) -> mlua::Result<()> {
    let events = {
        let provider = provider(host).map_err(script_to_lua)?;
        provider
            .borrow_mut()
            .stop_track(TrackHandle(handle), fade_time)
            .map_err(to_lua)?
    };
    for event in events {
        fire_animation_event(lua, host, event)?;
    }
    Ok(())
}

/// Adjusts a track's speed.
pub(crate) fn adjust_track_speed(
    host: &Rc<RefCell<HostState>>,
    handle: u64,
    speed: f32,
) -> mlua::Result<()> {
    let provider = provider(host).map_err(script_to_lua)?;
    provider
        .borrow_mut()
        .adjust_track_speed(TrackHandle(handle), speed)
        .map_err(to_lua)
}

/// Adjusts a track's target weight.
pub(crate) fn adjust_track_weight(
    host: &Rc<RefCell<HostState>>,
    handle: u64,
    weight: f32,
    fade_time: f64,
) -> mlua::Result<()> {
    let provider = provider(host).map_err(script_to_lua)?;
    provider
        .borrow_mut()
        .adjust_track_weight(TrackHandle(handle), weight, fade_time)
        .map_err(to_lua)
}

/// Repositions a track.
pub(crate) fn set_track_time(
    host: &Rc<RefCell<HostState>>,
    handle: u64,
    time: f32,
) -> mlua::Result<()> {
    let provider = provider(host).map_err(script_to_lua)?;
    provider
        .borrow_mut()
        .set_track_time(TrackHandle(handle), time)
        .map_err(to_lua)
}

/// Sets a track's `Looped` property.
pub(crate) fn set_track_looped(
    host: &Rc<RefCell<HostState>>,
    handle: u64,
    looped: bool,
) -> mlua::Result<()> {
    let provider = provider(host).map_err(script_to_lua)?;
    provider
        .borrow_mut()
        .set_track_looped(TrackHandle(handle), looped)
        .map_err(to_lua)
}

/// Sets a track's `Priority` property.
pub(crate) fn set_track_priority(
    host: &Rc<RefCell<HostState>>,
    handle: u64,
    priority: u32,
) -> mlua::Result<()> {
    let provider = provider(host).map_err(script_to_lua)?;
    provider
        .borrow_mut()
        .set_track_priority(TrackHandle(handle), priority)
        .map_err(to_lua)
}

/// The earliest keyframe time with `name`.
pub(crate) fn track_marker_time(
    host: &Rc<RefCell<HostState>>,
    handle: u64,
    name: &str,
) -> mlua::Result<f32> {
    let provider = provider(host).map_err(script_to_lua)?;
    provider
        .borrow_mut()
        .track_marker_time(TrackHandle(handle), name)
        .map_err(to_lua)
}

/// Advances every active tween by `frame_delta` and dispatches its events.
pub(crate) fn advance_tweens(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    frame_delta: f64,
) -> Result<(), ScriptError> {
    let Some(provider) = host.borrow().anim.clone() else {
        return Ok(());
    };
    let advance = provider.borrow_mut().advance_tweens(frame_delta);
    apply_writes(host, &advance.writes)?;
    for event in advance.events {
        fire_tween_event(lua, host, event)?;
    }
    Ok(())
}

/// Advances every active animation track and dispatches its events.
pub(crate) fn advance_animations(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    sim_delta: f64,
) -> Result<(), ScriptError> {
    let Some(provider) = host.borrow().anim.clone() else {
        return Ok(());
    };
    let advance = provider.borrow_mut().advance_animations(sim_delta);
    apply_writes(host, &advance.writes)?;
    for event in advance.events {
        fire_animation_event(lua, host, event)?;
    }
    Ok(())
}

/// Applies the pending `Motor6D` pose transforms after `PreSimulation`.
pub(crate) fn apply_animation_transforms(host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let Some(provider) = host.borrow().anim.clone() else {
        return Ok(());
    };
    let writes = provider.borrow_mut().apply_animation_transforms();
    apply_writes(host, &writes)
}

fn apply_writes(host: &Rc<RefCell<HostState>>, writes: &[AnimWrite]) -> Result<(), ScriptError> {
    for write in writes {
        let instance = { host.borrow().instance(write.target) };
        if let Some(instance) = instance {
            crate::instance_api::write_engine_property(
                host,
                &instance,
                &write.property,
                &write.value,
            )?;
        }
    }
    Ok(())
}

/// Fires `Tween.Completed` and the deprecated `GuiObject:Tween*` callback, if
/// this tween was started by one.
pub(crate) fn fire_tween_event(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    event: TweenEvent,
) -> Result<(), ScriptError> {
    // Remove the legacy record before firing anything, so a callback that
    // starts a replacement tween never sees this one still owning a channel.
    let legacy = crate::gui_api::take_legacy_tween(host, event.tween.0);
    let state = playback_state_value(lua, host, event.state)
        .map_err(|error| ScriptError::Lua(error.to_string()))?;
    let signal = crate::signal_api::HostSignal::Object {
        domain: TWEEN_DOMAIN,
        id: event.tween.0,
        name: "Completed".to_owned(),
    };
    crate::signal_api::fire_signal(lua, host, signal, vec![state])?;
    if let Some(legacy) = legacy {
        crate::gui_api::fire_legacy_tween_callback(lua, host, &legacy, event.state)?;
    }
    Ok(())
}

fn fire_animation_event(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    event: AnimationEvent,
) -> Result<(), ScriptError> {
    match event {
        AnimationEvent::AnimationPlayed { track } => {
            let Some(info) = host
                .borrow()
                .anim
                .clone()
                .and_then(|provider| provider.borrow_mut().track_info(TrackHandle(track.0)))
            else {
                return Ok(());
            };
            let value = crate::datatypes::animation::track_value(lua, host, track.0)
                .map_err(|error| ScriptError::Lua(error.to_string()))?;
            crate::signal_api::fire_named(
                lua,
                host,
                info.animator,
                "AnimationPlayed",
                vec![Value::UserData(value)],
            )
        }
        AnimationEvent::KeyframeReached { track, name } => {
            let signal = object_signal(TRACK_DOMAIN, track.0, "KeyframeReached");
            let name = Value::String(lua.create_string(&name)?);
            crate::signal_api::fire_signal(lua, host, signal, vec![name])
        }
        AnimationEvent::MarkerReached {
            track,
            marker,
            value,
        } => {
            let signal = object_signal(TRACK_DOMAIN, track.0, &format!("marker:{marker}"));
            let value = Value::String(lua.create_string(&value)?);
            crate::signal_api::fire_signal(lua, host, signal, vec![value])
        }
        AnimationEvent::DidLoop { track } => {
            let signal = object_signal(TRACK_DOMAIN, track.0, "DidLoop");
            crate::signal_api::fire_signal(lua, host, signal, Vec::new())
        }
        AnimationEvent::Stopped { track } => {
            let signal = object_signal(TRACK_DOMAIN, track.0, "Stopped");
            crate::signal_api::fire_signal(lua, host, signal, Vec::new())
        }
        AnimationEvent::Ended { track } => {
            let signal = object_signal(TRACK_DOMAIN, track.0, "Ended");
            crate::signal_api::fire_signal(lua, host, signal, Vec::new())
        }
    }
}

fn object_signal(domain: u16, id: u64, name: &str) -> crate::signal_api::HostSignal {
    crate::signal_api::HostSignal::Object {
        domain,
        id,
        name: name.to_owned(),
    }
}

fn goal_table(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    table: Table,
) -> mlua::Result<Vec<(String, Variant)>> {
    let class = instance.class_name();
    let metadata = host.borrow().metadata.clone();
    let mut goals = Vec::new();
    for pair in table.pairs::<Value, Value>() {
        let (key, value) = pair?;
        let Value::String(text) = key else {
            return Err(mlua::Error::RuntimeError(
                "TweenService:Create expects string property names".to_owned(),
            ));
        };
        let key = text.to_str()?.to_string();
        let Some(value_type) = metadata.property_type(class, &key) else {
            return Err(to_lua(AnimError::UnknownProperty {
                class: class.to_owned(),
                property: key,
            }));
        };
        if value_type == VariantType::Enum
            && let Value::UserData(userdata) = &value
            && let Ok(item) = userdata.borrow::<EnumItemData>()
            && let Some(enum_name) = metadata.property_enum(class, &key)
            && item.enum_name != enum_name
        {
            return Err(to_lua(AnimError::TypeMismatch {
                property: key,
                expected: enum_name,
                given: item.enum_name.clone(),
            }));
        }
        let converted = lua_to_variant(lua, host, &value, Some(value_type))
            .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
        goals.push((key, converted));
    }
    goals.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(goals)
}

/// Requires an `Animator` receiver for an animator-only method.
fn require_animator(
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    member: &str,
) -> mlua::Result<()> {
    let metadata = host.borrow().metadata.clone();
    if host::is_a(metadata.as_ref(), instance.class_name(), "Animator") {
        Ok(())
    } else {
        Err(mlua::Error::RuntimeError(format!(
            "{member} is not a valid member of {}",
            instance.class_name()
        )))
    }
}

/// The array of playing `AnimationTrack` objects of an `Animator`.
pub(crate) fn playing_tracks_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    animator: &Instance,
) -> mlua::Result<Value> {
    let handles = {
        let provider = provider(host).map_err(script_to_lua)?;
        provider.borrow_mut().playing_tracks(animator.referent())
    };
    let tracks = lua.create_table()?;
    for (index, handle) in handles.into_iter().enumerate() {
        tracks.set(
            index + 1,
            crate::datatypes::animation::track_value(lua, host, handle.0)?,
        )?;
    }
    Ok(Value::Table(tracks))
}

pub(crate) fn provider(
    host: &Rc<RefCell<HostState>>,
) -> Result<Rc<RefCell<dyn AnimProvider>>, ScriptError> {
    host.borrow()
        .anim
        .clone()
        .ok_or(ScriptError::Lua(AnimError::NoProvider.to_string()))
}

fn instance_self(this: &AnyUserData) -> mlua::Result<(Instance, Rc<RefCell<HostState>>)> {
    let data = this
        .borrow::<instance_api::InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError("expected an Instance".to_owned()))?;
    Ok((data.instance.clone(), Rc::clone(&data.host)))
}

fn expect_instance(value: &Value, member: &str) -> mlua::Result<Instance> {
    match value {
        Value::UserData(userdata) => match userdata.borrow::<instance_api::InstanceData>() {
            Ok(data) => Ok(data.instance.clone()),
            Err(_) => Err(mlua::Error::RuntimeError(format!(
                "invalid argument #1 to '{member}' (Instance expected)"
            ))),
        },
        other => Err(mlua::Error::RuntimeError(format!(
            "invalid argument #1 to '{member}' (Instance expected, got {})",
            other.type_name()
        ))),
    }
}

pub(crate) fn number(value: &Value, member: &str) -> mlua::Result<f64> {
    match value {
        Value::Number(number) => Ok(*number),
        Value::Integer(integer) => Ok(*integer as f64),
        other => Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{member}' (number expected, got {})",
            other.type_name()
        ))),
    }
}

pub(crate) fn enum_value(value: &Value, enum_name: &str, member: &str) -> mlua::Result<u32> {
    let Value::UserData(userdata) = value else {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{member}' ({enum_name} expected, got {})",
            value.type_name()
        )));
    };
    let item = userdata.borrow::<EnumItemData>().map_err(|_| {
        mlua::Error::RuntimeError(format!(
            "invalid argument to '{member}' ({enum_name} expected)"
        ))
    })?;
    if item.enum_name != enum_name {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{member}' ({enum_name} expected, got {})",
            item.enum_name
        )));
    }
    Ok(item.value)
}

fn to_lua(error: AnimError) -> mlua::Error {
    mlua::Error::RuntimeError(error.to_string())
}

fn script_to_lua(error: ScriptError) -> mlua::Error {
    mlua::Error::RuntimeError(error.to_string())
}
