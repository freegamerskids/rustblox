//! Runtime-content script classes.
//!
//! This module owns the classes whose behaviour is neither a service nor part
//! of the instance tree core:
//!
//! - the rig-description classes (`HumanoidRigDescription`,
//!   `DigitsRigDescription`, `AnimationRigData`);
//! - the animation containers (`KeyframeSequence`, `Keyframe`, `Pose`),
//!   their providers (`AnimationClipProvider`, `KeyframeSequenceProvider`),
//!   the graph-node definition (`AnimationNodeDefinition`), the legacy
//!   `AnimationController`/`AnimationPlayer` surfaces, and the instance-form
//!   fallback of `AnimationTrack`;
//! - `FeatureSearchParams`, the opaque parameter object of the internal
//!   feature-matching search;
//! - the Studio-only objects (`ScriptDebugger`, `ParticipantHandle`,
//!   `AppHandle`), which answer with a dedicated unavailable error.
//!
//! The documented Creator Hub semantics are used where they exist; the parts
//! the public reference does not describe (the Studio debugger and the internal
//! test handles) raise a clear error instead of pretending to work.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, MultiValue, Table, Value};
use rbx_dom::Instance;
use rbx_math::{CFrame, Vector3};
use rbx_variant::{Ref, Variant};

use crate::enum_api;
use crate::host::HostState;
use crate::instance_api::{self, InstanceData};

/// The documented joint names of `HumanoidRigDescription`, in hierarchy
/// order.
const RIG_JOINT_NAMES: [&str; 22] = [
    "Root",
    "Waist",
    "Spine",
    "Chest",
    "Neck",
    "HeadBase",
    "LeftClavicle",
    "LeftShoulder",
    "LeftElbow",
    "LeftWrist",
    "RightClavicle",
    "RightShoulder",
    "RightElbow",
    "RightWrist",
    "LeftHip",
    "LeftKnee",
    "LeftAnkle",
    "LeftToeBase",
    "RightHip",
    "RightKnee",
    "RightAnkle",
    "RightToeBase",
];

/// The R15 joint names.
const R15_JOINT_NAMES: [&str; 15] = [
    "Root",
    "Waist",
    "Neck",
    "LeftShoulder",
    "LeftElbow",
    "LeftWrist",
    "RightShoulder",
    "RightElbow",
    "RightWrist",
    "LeftHip",
    "LeftKnee",
    "LeftAnkle",
    "RightHip",
    "RightKnee",
    "RightAnkle",
];

/// The R6 joint names.
const R6_JOINT_NAMES: [&str; 6] = [
    "Root",
    "Neck",
    "LeftShoulder",
    "RightShoulder",
    "LeftHip",
    "RightHip",
];

/// The `AnimationTrack` methods of a materialised instance.
const TRACK_INSTANCE_METHODS: [&str; 13] = [
    "AdjustSpeed",
    "AdjustWeight",
    "GetInternalDebugData",
    "GetMarkerReachedSignal",
    "GetParameter",
    "GetParameterDefaults",
    "GetTargetInstance",
    "GetTargetNames",
    "GetTimeOfKeyframe",
    "Play",
    "SetParameter",
    "SetTargetInstance",
    "Stop",
];

/// The `HumanoidRigDescription` methods answered here.
const RIG_METHODS: [&str; 8] = [
    "GetJoint",
    "GetJointFromName",
    "GetJointNames",
    "GetR15JointLabels",
    "GetR15JointNames",
    "GetR6JointNames",
    "SetJoint",
    "SetTposeAdjustment",
];

/// The `DigitsRigDescription` methods answered here.
const DIGITS_METHODS: [&str; 5] = [
    "GetFingerControl",
    "GetFingerTip",
    "SetFingerControl",
    "SetFingerTip",
    "SetJoint",
];

/// The `FeatureSearchParams` methods answered here.
const FEATURE_METHODS: [&str; 8] = [
    "GetChannelWeights",
    "GetCostBiases",
    "GetFilters",
    "GetReturnedFields",
    "SetChannelWeights",
    "SetCostBiases",
    "SetFilters",
    "SetReturnedFields",
];

/// The `ScriptDebugger` methods answered here.
const DEBUGGER_METHODS: [&str; 12] = [
    "AddWatch",
    "GetBreakpoints",
    "GetGlobals",
    "GetLocals",
    "GetStack",
    "GetUpvalues",
    "GetWatchValue",
    "GetWatches",
    "SetBreakpoint",
    "SetGlobal",
    "SetLocal",
    "SetUpvalue",
];

/// The `ParticipantHandle` methods answered here.
const PARTICIPANT_METHODS: [&str; 7] = [
    "Click",
    "InputText",
    "InvokePluginCommand",
    "Launch",
    "Screenshot",
    "Scroll",
    "Shutdown",
];

/// The `AppHandle` methods answered here.
const APP_METHODS: [&str; 4] = ["Call", "Close", "ExecuteLuau", "RunTest"];

/// The `AnimationController` methods answered here.
const CONTROLLER_METHODS: [&str; 2] = ["GetPlayingAnimationTracks", "LoadAnimation"];

/// The `AnimationPlayer` methods answered here.
const PLAYER_METHODS: [&str; 6] = [
    "GetParameter",
    "GetParameterDefaults",
    "Pause",
    "Play",
    "SetParameter",
    "Stop",
];

/// The `AnimationNodeDefinition` methods answered here.
const NODE_METHODS: [&str; 4] = [
    "AddInputPin",
    "GetOrderedInputPinNames",
    "RemoveInputPin",
    "SetOrderedInputPinNames",
];

/// The `AnimationRigData` methods answered here.
const RIG_DATA_METHODS: [&str; 2] = ["Inspect", "LoadFromModel"];

/// The `Keyframe` methods answered here.
const KEYFRAME_METHODS: [&str; 6] = [
    "AddMarker",
    "AddPose",
    "GetMarkers",
    "GetPoses",
    "RemoveMarker",
    "RemovePose",
];

/// The `KeyframeSequence` methods answered here.
const SEQUENCE_METHODS: [&str; 3] = ["AddKeyframe", "GetKeyframes", "RemoveKeyframe"];

/// The `Pose` methods answered here.
const POSE_METHODS: [&str; 3] = ["AddSubPose", "GetSubPoses", "RemoveSubPose"];

/// The `AnimationClipProvider` methods answered here.
const CLIP_PROVIDER_METHODS: [&str; 11] = [
    "AddAnimatedImageClipAsync",
    "GetAnimatedImageClipFramesAsync",
    "GetAnimatedImageClipsAsync",
    "GetAnimatedImageClipsChangedSignal",
    "GetAnimatedImageFrameIndexAtTimeAsync",
    "GetAnimationClipAsync",
    "GetAnimations",
    "GetAnimationsAsync",
    "GetClipEvaluatorAsync",
    "RegisterActiveAnimationClip",
    "RegisterAnimationClip",
];

/// The `KeyframeSequenceProvider` methods answered here.
const SEQUENCE_PROVIDER_METHODS: [&str; 5] = [
    "GetAnimations",
    "GetAnimationsAsync",
    "GetKeyframeSequenceAsync",
    "RegisterActiveKeyframeSequence",
    "RegisterKeyframeSequence",
];

/// The content-class method for `instance` and `key`, when this module owns
/// it.
pub(crate) fn member_function(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    key: &str,
) -> Option<Function> {
    let class = instance.class_name();
    let referent = instance.referent();
    if class == "AnimationTrack" {
        if !TRACK_INSTANCE_METHODS.contains(&key) {
            return None;
        }
        return unavailable(
            lua,
            format!(
                "AnimationTrack:{key} is only available on a track returned by \
                 Animator:LoadAnimation or Humanoid:LoadAnimation"
            ),
        );
    }
    if class == "HumanoidRigDescription" {
        if !RIG_METHODS.contains(&key) {
            return None;
        }
        return rig_method(lua, host, instance, key);
    }
    if class == "DigitsRigDescription" {
        if !DIGITS_METHODS.contains(&key) {
            return None;
        }
        return digits_method(lua, host, instance, key);
    }
    if class == "FeatureSearchParams" {
        if !FEATURE_METHODS.contains(&key) {
            return None;
        }
        return feature_method(lua, host, referent, key);
    }
    if class == "ScriptDebugger" && DEBUGGER_METHODS.contains(&key) {
        return unavailable(
            lua,
            format!(
                "ScriptDebugger:{key} is only available in Studio's script debugger; \
                 this client has no debugger objects"
            ),
        );
    }
    if class == "ParticipantHandle" && PARTICIPANT_METHODS.contains(&key) {
        return unavailable(
            lua,
            format!(
                "ParticipantHandle:{key} is only available in a Studio multi-client \
                 test session"
            ),
        );
    }
    if class == "AppHandle" && APP_METHODS.contains(&key) {
        return unavailable(
            lua,
            format!("AppHandle:{key} is internal to the engine's application test harness"),
        );
    }
    if class == "Tween" || class == "TweenBase" {
        if !matches!(key, "Play" | "Pause" | "Cancel") {
            return None;
        }
        return unavailable(
            lua,
            format!(
                "{class}:{key} is only available on a Tween returned by \
                 TweenService:Create"
            ),
        );
    }
    if class == "BindableFunction" {
        return bindable_function(lua, host, instance, key);
    }
    if class == "HapticEffect" {
        if !matches!(key, "GetWaveformKeys" | "Play" | "SetWaveformKeys" | "Stop") {
            return None;
        }
        return haptic_effect(lua, host, referent, key);
    }
    if class == "HapticService" {
        if !matches!(
            key,
            "GetMotor" | "IsMotorSupported" | "IsVibrationSupported" | "SetMotor"
        ) {
            return None;
        }
        return haptic_service(lua, host, key);
    }
    if class == "VirtualInput" {
        if !matches!(
            key,
            "SendKey"
                | "SendMouseButton"
                | "SendMouseDelta"
                | "SendMousePosition"
                | "SendPointerAction"
                | "SendTextInput"
                | "SendTouch"
        ) {
            return None;
        }
        return unavailable(
            lua,
            format!(
                "VirtualInput:{key} is unavailable: this host exposes no virtual-input \
                 injection port"
            ),
        );
    }
    if class == "InputObject" && key == "IsModifierKeyDown" {
        return unavailable(
            lua,
            "InputObject:IsModifierKeyDown is only available on a live InputObject \
             produced by an input event, not on a materialised instance"
                .to_owned(),
        );
    }
    if class == "AnimationController" {
        if !CONTROLLER_METHODS.contains(&key) {
            return None;
        }
        return controller_method(lua, host, instance, key);
    }
    if class == "AnimationPlayer" {
        if !PLAYER_METHODS.contains(&key) {
            return None;
        }
        return player_method(lua, host, referent, key);
    }
    if class == "AnimationNodeDefinition" {
        if !NODE_METHODS.contains(&key) {
            return None;
        }
        return node_method(lua, host, referent, key);
    }
    if class == "AnimationRigData" {
        if !RIG_DATA_METHODS.contains(&key) {
            return None;
        }
        return rig_data_method(lua, host, key);
    }
    if class == "Keyframe" {
        if !KEYFRAME_METHODS.contains(&key) {
            return None;
        }
        return keyframe_method(lua, host, instance, key);
    }
    if class == "KeyframeSequence" {
        if !SEQUENCE_METHODS.contains(&key) {
            return None;
        }
        return sequence_method(lua, host, instance, key);
    }
    if class == "Pose" {
        if !POSE_METHODS.contains(&key) {
            return None;
        }
        return pose_method(lua, host, instance, key);
    }
    if class == "AnimationClipProvider" && CLIP_PROVIDER_METHODS.contains(&key) {
        return unavailable(
            lua,
            format!(
                "AnimationClipProvider:{key} requires Roblox's animation asset service, \
                 which this client does not emulate; use an Animation with an embedded \
                 KeyframeSequence"
            ),
        );
    }
    if class == "KeyframeSequenceProvider" && SEQUENCE_PROVIDER_METHODS.contains(&key) {
        return unavailable(
            lua,
            format!(
                "KeyframeSequenceProvider:{key} requires Roblox's animation asset service, \
                 which this client does not emulate; use an Animation with an embedded \
                 KeyframeSequence"
            ),
        );
    }
    None
}

/// A dedicated method that always raises `message`.
fn unavailable(lua: &Lua, message: String) -> Option<Function> {
    lua.create_function(move |_, _: MultiValue| {
        Err::<(), _>(mlua::Error::RuntimeError(message.clone()))
    })
    .ok()
}

/// Borrows the instance and host behind a receiver.
fn self_pair(this: &AnyUserData) -> mlua::Result<(Instance, Rc<RefCell<HostState>>)> {
    let data = this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError("expected an Instance".to_owned()))?;
    Ok((data.instance.clone(), Rc::clone(&data.host)))
}

/// Requires an instance argument.
fn expect_instance(value: &Value, member: &str) -> mlua::Result<Instance> {
    match value {
        Value::UserData(userdata) => Ok(userdata
            .borrow::<InstanceData>()
            .map_err(|_| {
                mlua::Error::RuntimeError(format!(
                    "invalid argument to '{member}' (Instance expected)"
                ))
            })?
            .instance
            .clone()),
        other => Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{member}' (Instance expected, got {})",
            other.type_name()
        ))),
    }
}

/// The userdata of an optional instance.
fn optional_instance_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: Option<Instance>,
) -> mlua::Result<Value> {
    match instance {
        Some(instance) => Ok(Value::UserData(instance_api::instance_value(
            lua, host, &instance,
        )?)),
        None => Ok(Value::Nil),
    }
}

/// The direct children of one class, in instance order.
fn children_of_class(instance: &Instance, class: &str) -> Vec<Instance> {
    instance
        .children()
        .into_iter()
        .filter(|child| child.class_name() == class)
        .collect()
}

/// Encodes an array of instances.
fn instance_array(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instances: &[Instance],
) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    for (index, instance) in instances.iter().enumerate() {
        table.raw_set(
            index + 1,
            Value::UserData(instance_api::instance_value(lua, host, instance)?),
        )?;
    }
    Ok(table)
}

/// Encodes an array of strings.
fn string_array(lua: &Lua, values: &[&str]) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    for (index, value) in values.iter().enumerate() {
        table.raw_set(index + 1, lua.create_string(value)?)?;
    }
    Ok(table)
}

/// The name of a `RigLabel` argument.
fn rig_label(host: &Rc<RefCell<HostState>>, value: &Value, member: &str) -> mlua::Result<String> {
    let number = match value {
        Value::UserData(userdata) if userdata.is::<enum_api::EnumItemData>() => userdata
            .borrow::<enum_api::EnumItemData>()
            .map(|item| item.value)
            .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?,
        Value::Integer(number) if *number >= 0 => *number as u32,
        Value::Number(number) if *number >= 0.0 => *number as u32,
        other => {
            return Err(mlua::Error::RuntimeError(format!(
                "invalid argument to '{member}' (RigLabel expected, got {})",
                other.type_name()
            )));
        }
    };
    let items = host
        .borrow()
        .metadata
        .enum_items("RigLabel")
        .unwrap_or_default();
    let Some((name, _)) = items.iter().find(|(_, item)| *item == number) else {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{member}' (RigLabel expected)"
        )));
    };
    if name == "Invalid" {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{member}' (RigLabel.Invalid names no joint)"
        )));
    }
    Ok(name.clone())
}

/// Reads a joint property of a rig-description instance.
fn joint_property(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    name: &str,
) -> mlua::Result<Value> {
    let referent = match instance.get_property(name) {
        Some(Variant::Ref(referent)) => referent,
        _ => None,
    };
    let target = referent.and_then(|referent| host.borrow().instance(referent));
    optional_instance_value(lua, host, target)
}

/// The `HumanoidRigDescription` methods.
fn rig_method(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    key: &str,
) -> Option<Function> {
    let owned = instance.clone();
    let host = Rc::clone(host);
    match key {
        "GetJoint" => lua
            .create_function(move |lua, (this, label): (AnyUserData, Value)| {
                let (instance, host) = self_pair(&this)?;
                let _ = &owned;
                let label = rig_label(&host, &label, "GetJoint")?;
                joint_property(lua, &host, &instance, &label)
            })
            .ok(),
        "GetJointFromName" => lua
            .create_function(move |lua, (this, name): (AnyUserData, String)| {
                let (instance, host) = self_pair(&this)?;
                let name = canonical_joint_name(&name).ok_or_else(|| {
                    mlua::Error::RuntimeError(format!("{name:?} is not a rig joint name"))
                })?;
                joint_property(lua, &host, &instance, name)
            })
            .ok(),
        "GetJointNames" => lua
            .create_function(move |lua, this: AnyUserData| {
                let _ = self_pair(&this)?;
                let _ = &host;
                string_array(lua, &RIG_JOINT_NAMES)
            })
            .ok(),
        "GetR15JointNames" => lua
            .create_function(move |lua, this: AnyUserData| {
                let _ = self_pair(&this)?;
                string_array(lua, &R15_JOINT_NAMES)
            })
            .ok(),
        "GetR6JointNames" => lua
            .create_function(move |lua, this: AnyUserData| {
                let _ = self_pair(&this)?;
                string_array(lua, &R6_JOINT_NAMES)
            })
            .ok(),
        "GetR15JointLabels" => lua
            .create_function(move |lua, this: AnyUserData| {
                let (_, host) = self_pair(&this)?;
                let items = host
                    .borrow()
                    .metadata
                    .enum_items("RigLabel")
                    .unwrap_or_default();
                let table = lua.create_table()?;
                let mut index = 1;
                for name in R15_JOINT_NAMES {
                    if items.iter().any(|(item, _)| item == name) {
                        table.raw_set(
                            index,
                            enum_api::item_value(lua, &host, "RigLabel", name)
                                .map(Value::UserData)
                                .map_err(mlua::Error::from)?,
                        )?;
                        index += 1;
                    }
                }
                Ok(Value::Table(table))
            })
            .ok(),
        "SetJoint" => lua
            .create_function(
                move |_, (this, label, joint): (AnyUserData, Value, Value)| {
                    let (instance, host) = self_pair(&this)?;
                    let label = rig_label(&host, &label, "SetJoint")?;
                    let referent = match &joint {
                        Value::Nil => None,
                        value => Some(expect_instance(value, "SetJoint")?.referent()),
                    };
                    instance
                        .set_property(&label, Variant::Ref(referent))
                        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
                    Ok(())
                },
            )
            .ok(),
        "SetTposeAdjustment" => lua
            .create_function(
                move |_, (this, label, transform): (AnyUserData, Value, Value)| {
                    let (instance, host) = self_pair(&this)?;
                    let label = rig_label(&host, &label, "SetTposeAdjustment")?;
                    let transform = crate::datatypes::userdata::<CFrame>(&transform, "CFrame")
                        .map_err(mlua::Error::from)?;
                    instance
                        .set_property(
                            &format!("{label}TposeAdjustment"),
                            Variant::CFrame(transform),
                        )
                        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
                    Ok(())
                },
            )
            .ok(),
        _ => None,
    }
}

/// The canonical joint name for a case-insensitive name, including the
/// R15 body-part aliases the documentation mentions.
fn canonical_joint_name(name: &str) -> Option<&'static str> {
    let alias = match name.to_ascii_lowercase().as_str() {
        "leftupperleg" => Some("LeftHip"),
        "leftlowerleg" => Some("LeftKnee"),
        "leftfoot" => Some("LeftAnkle"),
        "rightupperleg" => Some("RightHip"),
        "rightlowerleg" => Some("RightKnee"),
        "rightfoot" => Some("RightAnkle"),
        _ => None,
    };
    if alias.is_some() {
        return alias;
    }
    RIG_JOINT_NAMES
        .iter()
        .copied()
        .find(|candidate| candidate.eq_ignore_ascii_case(name))
}

/// The `DigitsRigDescription` methods.
fn digits_method(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    key: &str,
) -> Option<Function> {
    let referent = instance.referent();
    let host = Rc::clone(host);
    match key {
        "SetJoint" => lua
            .create_function(
                move |_, (this, label, joint): (AnyUserData, Value, Value)| {
                    let (instance, host) = self_pair(&this)?;
                    let label = rig_label(&host, &label, "SetJoint")?;
                    let referent = match &joint {
                        Value::Nil => None,
                        value => Some(expect_instance(value, "SetJoint")?.referent()),
                    };
                    instance
                        .set_property(&label, Variant::Ref(referent))
                        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
                    Ok(())
                },
            )
            .ok(),
        "GetFingerControl" => lua
            .create_function(move |lua, (this, index): (AnyUserData, Value)| {
                let (_, host) = self_pair(&this)?;
                let finger = finger_index(&index, "GetFingerControl")?;
                let control = host
                    .borrow()
                    .content_state
                    .digits
                    .get(&(referent, finger))
                    .copied()
                    .unwrap_or(Vector3::ZERO);
                Ok(Value::UserData(crate::datatypes::create_userdata(
                    lua, control,
                )?))
            })
            .ok(),
        "SetFingerControl" => lua
            .create_function(
                move |_, (this, index, control): (AnyUserData, Value, Value)| {
                    let (_, host) = self_pair(&this)?;
                    let finger = finger_index(&index, "SetFingerControl")?;
                    let control = crate::datatypes::userdata::<Vector3>(&control, "Vector3")
                        .map_err(mlua::Error::from)?;
                    let clamped = Vector3::new(
                        control.x.clamp(0.0, 1.0),
                        control.y.clamp(-1.0, 1.0),
                        control.z.clamp(-1.0, 1.0),
                    );
                    host.borrow_mut()
                        .content_state
                        .digits
                        .insert((referent, finger), clamped);
                    Ok(())
                },
            )
            .ok(),
        "GetFingerTip" => lua
            .create_function(move |lua, (this, index): (AnyUserData, Value)| {
                let _ = self_pair(&this)?;
                let _ = finger_index(&index, "GetFingerTip")?;
                // The public reference states this getter currently always
                // reports the zero vector.
                Ok(Value::UserData(crate::datatypes::create_userdata(
                    lua,
                    Vector3::ZERO,
                )?))
            })
            .ok(),
        "SetFingerTip" => lua
            .create_function(
                move |_, (this, index, point): (AnyUserData, Value, Value)| {
                    let (_, host) = self_pair(&this)?;
                    let finger = finger_index(&index, "SetFingerTip")?;
                    let point = crate::datatypes::userdata::<Vector3>(&point, "Vector3")
                        .map_err(mlua::Error::from)?;
                    // The inverse-kinematics solve needs the finger joint chain;
                    // this host records the requested tip and leaves the controls
                    // unchanged, so `GetFingerTip` keeps answering the documented
                    // zero vector.
                    host.borrow_mut()
                        .content_state
                        .finger_tips
                        .insert((referent, finger), point);
                    Ok(())
                },
            )
            .ok(),
        _ => {
            let _ = &host;
            None
        }
    }
}

/// Reads a one-based finger index (1 = thumb … 5 = pinky).
fn finger_index(value: &Value, member: &str) -> mlua::Result<u32> {
    let number = match value {
        Value::Integer(number) => *number,
        Value::Number(number) if number.fract() == 0.0 => *number as i64,
        other => {
            return Err(mlua::Error::RuntimeError(format!(
                "invalid argument to '{member}' (number expected, got {})",
                other.type_name()
            )));
        }
    };
    if !(1..=5).contains(&number) {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{member}' (finger index must be 1..5)"
        )));
    }
    Ok(number as u32)
}

/// The `FeatureSearchParams` methods.
fn feature_method(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    referent: Ref,
    key: &str,
) -> Option<Function> {
    let host = Rc::clone(host);
    let key = key.to_owned();
    let getter = matches!(
        key.as_str(),
        "GetChannelWeights" | "GetCostBiases" | "GetFilters" | "GetReturnedFields"
    );
    let field = match key.as_str() {
        "GetChannelWeights" | "SetChannelWeights" => 0,
        "GetCostBiases" | "SetCostBiases" => 1,
        "GetFilters" | "SetFilters" => 2,
        _ => 3,
    };
    if getter {
        return lua
            .create_function(move |lua, this: AnyUserData| {
                let _ = self_pair(&this)?;
                ensure_feature_state(lua, &host, referent, field)
            })
            .ok();
    }
    lua.create_function(move |lua, (this, value): (AnyUserData, Value)| {
        let _ = self_pair(&this)?;
        let Value::Table(value) = value else {
            return Err(mlua::Error::RuntimeError(format!(
                "invalid argument #1 to '{key}' (table expected)"
            )));
        };
        let mut state = host.borrow_mut();
        let entry = match state.content_state.feature_search.entry(referent) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(crate::content_state::FeatureSearchState {
                    channel_weights: lua.create_table()?,
                    cost_biases: lua.create_table()?,
                    filters: lua.create_table()?,
                    returned_fields: lua.create_table()?,
                })
            }
        };
        let slot = match field {
            0 => &mut entry.channel_weights,
            1 => &mut entry.cost_biases,
            2 => &mut entry.filters,
            _ => &mut entry.returned_fields,
        };
        *slot = value;
        Ok(())
    })
    .ok()
}

/// The stored table of one feature-search field, created empty on demand.
fn ensure_feature_state(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    referent: Ref,
    field: usize,
) -> mlua::Result<Value> {
    let mut state = host.borrow_mut();
    let entry = match state.content_state.feature_search.entry(referent) {
        std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
        std::collections::hash_map::Entry::Vacant(entry) => {
            entry.insert(crate::content_state::FeatureSearchState {
                channel_weights: lua.create_table()?,
                cost_biases: lua.create_table()?,
                filters: lua.create_table()?,
                returned_fields: lua.create_table()?,
            })
        }
    };
    let table = match field {
        0 => entry.channel_weights.clone(),
        1 => entry.cost_biases.clone(),
        2 => entry.filters.clone(),
        _ => entry.returned_fields.clone(),
    };
    Ok(Value::Table(table))
}

/// The `AnimationController` methods forward to a child `Animator`, creating
/// one when missing, exactly like the deprecated `Humanoid` methods.
fn controller_method(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    key: &str,
) -> Option<Function> {
    let host = Rc::clone(host);
    let owned = instance.clone();
    let name: &'static str = if key == "LoadAnimation" {
        "LoadAnimation"
    } else {
        "GetPlayingAnimationTracks"
    };
    lua.create_function(move |lua, (this, animation): (AnyUserData, Value)| {
        let (instance, _) = self_pair(&this)?;
        let animator = match instance.find_first_child_of_class("Animator") {
            Some(animator) => animator,
            None => {
                let dom = host.borrow().dom.clone();
                let animator = dom
                    .new_instance("Animator")
                    .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
                animator
                    .set_parent(Some(&instance))
                    .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
                animator
            }
        };
        let _ = &owned;
        let function = {
            let state = host.borrow();
            state.functions.anim_methods.get(name).cloned()
        };
        let Some(function) = function else {
            return Err(mlua::Error::RuntimeError(format!(
                "AnimationController:{name} is unavailable: the animation surface was not installed"
            )));
        };
        let receiver = instance_api::instance_value(lua, &host, &animator)?;
        if name == "LoadAnimation" {
            function.call::<Value>((Value::UserData(receiver), animation))
        } else {
            function.call::<Value>(Value::UserData(receiver))
        }
    })
    .ok()
}

/// The `AnimationPlayer` methods.
fn player_method(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    referent: Ref,
    key: &str,
) -> Option<Function> {
    let host = Rc::clone(host);
    match key {
        "GetParameter" => lua
            .create_function(move |lua, (this, name): (AnyUserData, String)| {
                let _ = self_pair(&this)?;
                let value = host
                    .borrow()
                    .content_state
                    .animation_player
                    .get(&referent)
                    .and_then(|parameters| parameters.get(&name).cloned());
                match value {
                    Some(value) => crate::convert::variant_to_lua(lua, &host, &value)
                        .map_err(mlua::Error::from),
                    None => Ok(Value::Nil),
                }
            })
            .ok(),
        "GetParameterDefaults" => lua
            .create_function(move |lua, this: AnyUserData| {
                let _ = self_pair(&this)?;
                let _ = &host;
                Ok(Value::Table(lua.create_table()?))
            })
            .ok(),
        "SetParameter" => lua
            .create_function(
                move |lua, (this, name, value): (AnyUserData, String, Value)| {
                    let _ = self_pair(&this)?;
                    let value = crate::convert::lua_to_variant(lua, &host, &value, None)
                        .map_err(mlua::Error::from)?;
                    host.borrow_mut()
                        .content_state
                        .animation_player
                        .entry(referent)
                        .or_default()
                        .insert(name, sanitize_variant(value));
                    Ok(())
                },
            )
            .ok(),
        "Play" | "Pause" | "Stop" => unavailable(
            lua,
            format!(
                "AnimationPlayer:{key} drives an animation graph, which this host does not run; \
                 use an AnimationTrack on an Animator"
            ),
        ),
        _ => None,
    }
}

/// Replaces non-finite numeric parameter values with zero, as the animation
/// graph parameter API documents.
fn sanitize_variant(value: Variant) -> Variant {
    match value {
        Variant::Float32(value) if !value.is_finite() => Variant::Float32(0.0),
        Variant::Float64(value) if !value.is_finite() => Variant::Float64(0.0),
        value => value,
    }
}

/// The `AnimationNodeDefinition` pin list.
fn node_method(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    referent: Ref,
    key: &str,
) -> Option<Function> {
    let host = Rc::clone(host);
    match key {
        "AddInputPin" | "RemoveInputPin" => {
            let remove = key == "RemoveInputPin";
            lua.create_function(move |_, (this, pin): (AnyUserData, String)| {
                let _ = self_pair(&this)?;
                let mut state = host.borrow_mut();
                let pins = state.content_state.node_pins.entry(referent).or_default();
                if remove {
                    pins.retain(|existing| *existing != pin);
                } else if !pins.contains(&pin) {
                    pins.push(pin);
                }
                Ok(())
            })
            .ok()
        }
        "GetOrderedInputPinNames" => lua
            .create_function(move |lua, this: AnyUserData| {
                let _ = self_pair(&this)?;
                let pins = host
                    .borrow()
                    .content_state
                    .node_pins
                    .get(&referent)
                    .cloned()
                    .unwrap_or_default();
                let table = lua.create_table()?;
                for (index, pin) in pins.iter().enumerate() {
                    table.raw_set(index + 1, lua.create_string(pin)?)?;
                }
                Ok(Value::Table(table))
            })
            .ok(),
        "SetOrderedInputPinNames" => lua
            .create_function(move |_, (this, pins): (AnyUserData, Table)| {
                let _ = self_pair(&this)?;
                let mut names = Vec::new();
                for pin in pins.sequence_values::<String>() {
                    names.push(pin?);
                }
                host.borrow_mut()
                    .content_state
                    .node_pins
                    .insert(referent, names);
                Ok(())
            })
            .ok(),
        _ => None,
    }
}

/// The `AnimationRigData` methods.
fn rig_data_method(lua: &Lua, host: &Rc<RefCell<HostState>>, key: &str) -> Option<Function> {
    let host = Rc::clone(host);
    match key {
        "Inspect" => lua
            .create_function(move |lua, this: AnyUserData| {
                let _ = self_pair(&this)?;
                let _ = &host;
                Ok(Value::Table(lua.create_table()?))
            })
            .ok(),
        "LoadFromModel" => lua
            .create_function(move |_, (this, model): (AnyUserData, Value)| {
                let _ = self_pair(&this)?;
                let model = expect_instance(&model, "LoadFromModel")?;
                // The method records the source rig of an animation. Without
                // the reference's undocumented element schema, this host
                // reports success only for a model whose rig it can recognise:
                // a `Model` with at least two named body parts.
                let is_model = model.is_a("Model");
                let parts = model
                    .descendants()
                    .into_iter()
                    .filter(|descendant| descendant.is_a("BasePart"))
                    .count();
                Ok(is_model && parts >= 2)
            })
            .ok(),
        _ => None,
    }
}

/// The `BindableFunction` callback and invocation.
fn bindable_function(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    key: &str,
) -> Option<Function> {
    let referent = instance.referent();
    match key {
        "OnInvoke" => {
            let assigned = host
                .borrow()
                .callback_values
                .get(&(referent, "OnInvoke".to_owned()))
                .cloned();
            if let Some(function) = assigned {
                return Some(function);
            }
            unavailable(
                lua,
                "BindableFunction.OnInvoke has not been assigned a function".to_owned(),
            )
        }
        "Invoke" => {
            let host = Rc::clone(host);
            lua.create_function(move |_, args: MultiValue| {
                let mut values = args.into_vec();
                if values.is_empty() {
                    return Err(mlua::Error::RuntimeError(
                        "Invoke expects a BindableFunction receiver".to_owned(),
                    ));
                }
                let this = match values.remove(0) {
                    Value::UserData(userdata) => userdata,
                    other => {
                        return Err(mlua::Error::RuntimeError(format!(
                            "Invoke expects a BindableFunction receiver, got {}",
                            other.type_name()
                        )));
                    }
                };
                let _ = self_pair(&this)?;
                let callback = host
                    .borrow()
                    .callback_values
                    .get(&(referent, "OnInvoke".to_owned()))
                    .cloned();
                let Some(callback) = callback else {
                    return Err(mlua::Error::RuntimeError(
                        "BindableFunction:Invoke: the OnInvoke callback has not been assigned"
                            .to_owned(),
                    ));
                };
                callback.call::<MultiValue>(MultiValue::from_vec(values))
            })
            .ok()
        }
        _ => None,
    }
}

/// The `HapticEffect` waveform methods.
fn haptic_effect(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    referent: Ref,
    key: &str,
) -> Option<Function> {
    let _ = host;
    match key {
        "GetWaveformKeys" => lua
            .create_function(move |lua, this: AnyUserData| {
                let (instance, host) = self_pair(&this)?;
                if haptic_type(&instance) != 0 {
                    return Err(mlua::Error::RuntimeError(
                        "HapticEffect.Type is not Custom".to_owned(),
                    ));
                }
                let keys = host
                    .borrow()
                    .content_state
                    .haptic_waveforms
                    .get(&referent)
                    .cloned()
                    .unwrap_or_default();
                let table = lua.create_table()?;
                for (index, (time, value, interpolation)) in keys.iter().enumerate() {
                    table.raw_set(
                        index + 1,
                        Value::UserData(crate::curve_api::float_key_value(
                            lua,
                            &host,
                            *time,
                            *value,
                            *interpolation,
                        )?),
                    )?;
                }
                Ok(Value::Table(table))
            })
            .ok(),
        "SetWaveformKeys" => lua
            .create_function(move |_, (this, keys): (AnyUserData, Table)| {
                let (instance, host) = self_pair(&this)?;
                if haptic_type(&instance) != 0 {
                    return Err(mlua::Error::RuntimeError(
                        "HapticEffect.Type is not Custom".to_owned(),
                    ));
                }
                let mut stored: Vec<(f64, f64, u32)> = Vec::new();
                for key in keys.sequence_values::<Value>() {
                    let key = key?;
                    let Some(entry) = crate::curve_api::extract_float_key(&key) else {
                        return Err(mlua::Error::RuntimeError(
                            "SetWaveformKeys expects an array of FloatCurveKey objects".to_owned(),
                        ));
                    };
                    match stored.iter_mut().find(|existing| existing.0 == entry.0) {
                        Some(existing) => *existing = entry,
                        None => stored.push(entry),
                    }
                }
                stored.sort_by(|left, right| {
                    left.0
                        .partial_cmp(&right.0)
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
                host.borrow_mut()
                    .content_state
                    .haptic_waveforms
                    .insert(referent, stored);
                Ok(())
            })
            .ok(),
        // No haptic device backend is installed; a validated play/stop has no
        // observable effect.
        "Play" | "Stop" => lua
            .create_function(move |_, this: AnyUserData| {
                let _ = self_pair(&this)?;
                Ok(())
            })
            .ok(),
        _ => None,
    }
}

/// The `HapticEffect.Type` value, defaulting to `Custom`.
fn haptic_type(instance: &Instance) -> u32 {
    match instance.get_property("Type") {
        Some(Variant::Enum(value)) => value.0,
        _ => 0,
    }
}

/// The `HapticService` capability queries and motor state.
fn haptic_service(lua: &Lua, host: &Rc<RefCell<HostState>>, key: &str) -> Option<Function> {
    let host = Rc::clone(host);
    match key {
        "IsVibrationSupported" => lua
            .create_function(move |_, (this, input_type): (AnyUserData, Value)| {
                let _ = self_pair(&this)?;
                let _ = enum_u32(&input_type, "IsVibrationSupported")?;
                // No haptic output backend is installed, so no device type
                // supports vibration in this client.
                Ok(false)
            })
            .ok(),
        "IsMotorSupported" => lua
            .create_function(
                move |_, (this, input_type, motor): (AnyUserData, Value, Value)| {
                    let _ = self_pair(&this)?;
                    let _ = enum_u32(&input_type, "IsMotorSupported")?;
                    let _ = enum_u32(&motor, "IsMotorSupported")?;
                    Ok(false)
                },
            )
            .ok(),
        "SetMotor" => lua
            .create_function(
                move |_, (this, input_type, motor, values): (AnyUserData, Value, Value, Value)| {
                    let _ = self_pair(&this)?;
                    let input_type = enum_u32(&input_type, "SetMotor")?;
                    let motor = enum_u32(&motor, "SetMotor")?;
                    let intensity = match values {
                        Value::Number(value) => value as f32,
                        Value::Integer(value) => value as f32,
                        other => {
                            return Err(mlua::Error::RuntimeError(format!(
                                "invalid argument #3 to 'SetMotor' (number expected, got {})",
                                other.type_name()
                            )));
                        }
                    };
                    host.borrow_mut()
                        .content_state
                        .haptic_motors
                        .insert((input_type, motor), intensity);
                    Ok(())
                },
            )
            .ok(),
        "GetMotor" => lua
            .create_function(
                move |_, (this, input_type, motor): (AnyUserData, Value, Value)| {
                    let _ = self_pair(&this)?;
                    let input_type = enum_u32(&input_type, "GetMotor")?;
                    let motor = enum_u32(&motor, "GetMotor")?;
                    let intensity = host
                        .borrow()
                        .content_state
                        .haptic_motors
                        .get(&(input_type, motor))
                        .copied();
                    match intensity {
                        Some(value) => Ok(Value::Number(f64::from(value))),
                        None => Ok(Value::Nil),
                    }
                },
            )
            .ok(),
        _ => None,
    }
}

/// Reads an enum item or number argument as its numeric value.
fn enum_u32(value: &Value, member: &str) -> mlua::Result<u32> {
    match value {
        Value::UserData(userdata) if userdata.is::<enum_api::EnumItemData>() => userdata
            .borrow::<enum_api::EnumItemData>()
            .map(|item| item.value)
            .map_err(|error| mlua::Error::RuntimeError(error.to_string())),
        Value::Integer(value) => u32::try_from(*value).map_err(|_| {
            mlua::Error::RuntimeError(format!(
                "invalid argument to '{member}' (enum item expected)"
            ))
        }),
        Value::Number(value) if *value >= 0.0 => Ok(*value as u32),
        other => Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{member}' (enum item expected, got {})",
            other.type_name()
        ))),
    }
}

/// The `KeyframeSequence` parent/unparent methods.
fn sequence_method(
    lua: &Lua,
    _host: &Rc<RefCell<HostState>>,
    _instance: &Instance,
    key: &str,
) -> Option<Function> {
    parent_child_method(lua, key, "Keyframe")
}

/// The `Keyframe` pose and marker parent/unparent methods.
fn keyframe_method(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    _instance: &Instance,
    key: &str,
) -> Option<Function> {
    let _ = host;
    match key {
        "AddPose" | "GetPoses" | "RemovePose" => parent_child_method(lua, key, "Pose"),
        "AddMarker" | "GetMarkers" | "RemoveMarker" => {
            parent_child_method(lua, key, "KeyframeMarker")
        }
        _ => None,
    }
}

/// The `Pose` sub-pose methods.
fn pose_method(
    lua: &Lua,
    _host: &Rc<RefCell<HostState>>,
    _instance: &Instance,
    key: &str,
) -> Option<Function> {
    parent_child_method(lua, key, "Pose")
}

/// One `AddX`/`GetXs`/`RemoveX` triple over direct children of `class`.
///
/// `key` is the reflected method name; the child class is `class`.
fn parent_child_method(lua: &Lua, key: &str, class: &'static str) -> Option<Function> {
    let key = key.to_owned();
    if key.starts_with("Get") {
        return lua
            .create_function(move |lua, this: AnyUserData| {
                let (instance, host) = self_pair(&this)?;
                let children = children_of_class(&instance, class);
                Ok(Value::Table(instance_array(lua, &host, &children)?))
            })
            .ok();
    }
    let adding = key.starts_with("Add");
    lua.create_function(move |_, (this, child): (AnyUserData, Value)| {
        let (instance, _host) = self_pair(&this)?;
        let child = expect_instance(&child, &key)?;
        if adding {
            child
                .set_parent(Some(&instance))
                .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
        } else if child.parent().as_ref().map(Instance::referent) == Some(instance.referent()) {
            child
                .set_parent(None)
                .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
        }
        Ok(())
    })
    .ok()
}
