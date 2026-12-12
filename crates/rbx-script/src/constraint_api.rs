//! `Attachment`, `Bone`, `Constraint` and `IKControl` members.
//!
//! The attachment members describe an attachment's orientation through its
//! two axes: `Axis` is the X axis of the attachment's `CFrame` and
//! `SecondaryAxis` its Y axis, kept orthogonal by re-projecting the secondary
//! axis whenever the primary one is written. `SetAxis`/`SetSecondaryAxis` and
//! the `Get*` spellings are the deprecated function forms of the same
//! properties, so they read and write the same derived values.
//!
//! `Bone` adds the animated offset: `Transform` is the animation delta and
//! `TransformedCFrame`/`TransformedWorldCFrame` combine it with the bone's
//! rest `CFrame`. The inherited `WorldCFrame` deliberately ignores `Transform`,
//! as the public reference states.
//!
//! `Constraint:GetDebugAppliedForce`/`GetDebugAppliedTorque` read the impulse
//! the physics solver recorded for the constraint's latest worldstep through
//! the [`WorldQueries`] provider. `IKControl` resolves its chain through the
//! same provider and runs a real inverse-kinematics solve; the solved pose is
//! kept here so the node and target getters report it.
//!
//! Smoothing uses the host's simulation clock, so it is deterministic: the
//! same sequence of simulation deltas produces the same smoothed targets.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, Value};
use rbx_dom::Instance;
use rbx_math::{CFrame, Vector3};
use rbx_variant::{Ref, Variant};

use crate::datatypes;
use crate::error::ScriptError;
use crate::host::{self, HostState};
use crate::instance_api::{self, InstanceData};
use crate::world::{
    ConstraintBody, IkChain, IkGoal, IkKind, IkPose, WorldQueries, WorldQueryError,
};

/// The `Constraint` members answered here.
const CONSTRAINT_METHODS: [&str; 2] = ["GetDebugAppliedForce", "GetDebugAppliedTorque"];

/// The `Attachment` members answered here.
const ATTACHMENT_METHODS: [&str; 5] = [
    "GetAxis",
    "GetConstraints",
    "GetSecondaryAxis",
    "SetAxis",
    "SetSecondaryAxis",
];

/// The `IKControl` members answered here.
const IK_METHODS: [&str; 7] = [
    "GetChainCount",
    "GetChainLength",
    "GetNodeLocalCFrame",
    "GetNodeWorldCFrame",
    "GetRawFinalTarget",
    "GetSmoothedFinalTarget",
    "Solve",
];

/// The derived `Attachment` and `Bone` properties answered here.
const DERIVED_PROPERTIES: [&str; 9] = [
    "Axis",
    "Position",
    "SecondaryAxis",
    "TransformedCFrame",
    "TransformedWorldCFrame",
    "WorldAxis",
    "WorldCFrame",
    "WorldPosition",
    "WorldSecondaryAxis",
];

/// The pose one `IKControl` most recently produced.
#[derive(Debug, Clone)]
struct SolvedControl {
    chain: IkChain,
    pose: IkPose,
}

/// The smoothing state of one `IKControl` target.
#[derive(Debug, Clone, Copy)]
struct SmoothedTarget {
    value: CFrame,
    /// The host simulation time the value was sampled at, in seconds.
    time: f64,
}

/// The inverse-kinematics state the host owns.
#[derive(Debug, Default)]
pub(crate) struct ConstraintState {
    /// The most recent solved pose per `IKControl`.
    solved: BTreeMap<Ref, SolvedControl>,
    /// The smoothed final target per `IKControl`.
    targets: BTreeMap<Ref, SmoothedTarget>,
}

impl ConstraintState {
    /// Drops the state of a destroyed instance.
    pub(crate) fn forget(&mut self, referent: Ref) {
        self.solved.remove(&referent);
        self.targets.remove(&referent);
    }
}

/// Creates the constraint, attachment and inverse-kinematics functions.
pub(crate) fn install(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let mut functions: Vec<(&'static str, Function)> = Vec::new();
    functions.push((
        "GetDebugAppliedForce",
        lua.create_function(|lua, (this, body): (AnyUserData, Option<Value>)| {
            constraint_force(lua, &this, body, false)
        })?,
    ));
    functions.push((
        "GetDebugAppliedTorque",
        lua.create_function(|lua, (this, body): (AnyUserData, Option<Value>)| {
            constraint_force(lua, &this, body, true)
        })?,
    ));
    functions.push((
        "GetAxis",
        lua.create_function(|lua, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_attachment(&host, &instance, "GetAxis")?;
            let axis = attachment_cframe(&instance).right_vector();
            Ok(Value::UserData(datatypes::create_userdata(lua, axis)?))
        })?,
    ));
    functions.push((
        "GetSecondaryAxis",
        lua.create_function(|lua, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_attachment(&host, &instance, "GetSecondaryAxis")?;
            let axis = attachment_cframe(&instance).up_vector();
            Ok(Value::UserData(datatypes::create_userdata(lua, axis)?))
        })?,
    ));
    functions.push((
        "SetAxis",
        lua.create_function(|lua, (this, axis): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            require_attachment(&host, &instance, "SetAxis")?;
            let axis = unit_argument(&axis, "SetAxis", 1).map_err(mlua::Error::from)?;
            set_axis(lua, &host, &instance, axis).map_err(mlua::Error::from)
        })?,
    ));
    functions.push((
        "SetSecondaryAxis",
        lua.create_function(|lua, (this, axis): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            require_attachment(&host, &instance, "SetSecondaryAxis")?;
            let axis = unit_argument(&axis, "SetSecondaryAxis", 1).map_err(mlua::Error::from)?;
            set_secondary_axis(lua, &host, &instance, axis).map_err(mlua::Error::from)
        })?,
    ));
    functions.push((
        "GetConstraints",
        lua.create_function(|lua, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_attachment(&host, &instance, "GetConstraints")?;
            let referent = instance.referent();
            let data_model = host.borrow().data_model.clone();
            let table = lua.create_table()?;
            let mut index = 1;
            for candidate in data_model.descendants() {
                let class = candidate.class_name();
                if !metadata_is_a(&host, class, "Constraint") {
                    continue;
                }
                if !constraint_links_attachment(&candidate, referent) {
                    continue;
                }
                table.set(index, instance_api::instance_value(lua, &host, &candidate)?)?;
                index += 1;
            }
            Ok(Value::Table(table))
        })?,
    ));
    functions.push((
        "Solve",
        lua.create_function(|_, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_ik_control(&host, &instance, "Solve")?;
            solve_control(&host, &instance);
            Ok(())
        })?,
    ));
    functions.push((
        "GetChainCount",
        lua.create_function(|_, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_ik_control(&host, &instance, "GetChainCount")?;
            Ok(match ik_chain(&host, &instance) {
                Some(chain) => chain.nodes.len().saturating_sub(1) as i64,
                None => 0,
            })
        })?,
    ));
    functions.push((
        "GetChainLength",
        lua.create_function(|_, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_ik_control(&host, &instance, "GetChainLength")?;
            Ok(chain_length(&host, &instance))
        })?,
    ));
    functions.push((
        "GetNodeWorldCFrame",
        lua.create_function(|lua, (this, index): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            require_ik_control(&host, &instance, "GetNodeWorldCFrame")?;
            let index = node_index(&index, "GetNodeWorldCFrame")?;
            let (_, world) = solved_or_current(&host, &instance);
            let value = world.get(index).copied().unwrap_or(CFrame::IDENTITY);
            Ok(Value::UserData(datatypes::create_userdata(lua, value)?))
        })?,
    ));
    functions.push((
        "GetNodeLocalCFrame",
        lua.create_function(|lua, (this, index): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            require_ik_control(&host, &instance, "GetNodeLocalCFrame")?;
            let index = node_index(&index, "GetNodeLocalCFrame")?;
            let (parent, world) = solved_or_current(&host, &instance);
            let value = match world.get(index) {
                Some(node) if index == 0 => parent.inverse() * *node,
                Some(node) => world[index - 1].inverse() * *node,
                None => CFrame::IDENTITY,
            };
            Ok(Value::UserData(datatypes::create_userdata(lua, value)?))
        })?,
    ));
    functions.push((
        "GetRawFinalTarget",
        lua.create_function(|lua, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_ik_control(&host, &instance, "GetRawFinalTarget")?;
            let value = raw_target(&host, &instance).unwrap_or(CFrame::IDENTITY);
            Ok(Value::UserData(datatypes::create_userdata(lua, value)?))
        })?,
    ));
    functions.push((
        "GetSmoothedFinalTarget",
        lua.create_function(|lua, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_ik_control(&host, &instance, "GetSmoothedFinalTarget")?;
            let value = smoothed_target(&host, &instance).unwrap_or(CFrame::IDENTITY);
            Ok(Value::UserData(datatypes::create_userdata(lua, value)?))
        })?,
    ));
    let mut state = host.borrow_mut();
    for (name, function) in functions {
        state.functions.constraint_methods.insert(name, function);
    }
    Ok(())
}

/// The member function for `class` and `key` when this module owns it.
pub(crate) fn member_function(
    host: &Rc<RefCell<HostState>>,
    class: &str,
    key: &str,
) -> Option<Function> {
    let state = host.borrow();
    let metadata = state.metadata.clone();
    let owned = if host::is_a(metadata.as_ref(), class, "Attachment") {
        ATTACHMENT_METHODS.contains(&key)
    } else if host::is_a(metadata.as_ref(), class, "Constraint") {
        CONSTRAINT_METHODS.contains(&key)
    } else {
        class == "IKControl" && IK_METHODS.contains(&key)
    };
    if !owned {
        return None;
    }
    state.functions.constraint_methods.get(key).cloned()
}

/// Reads one of the `Attachment`/`Bone` properties this module derives.
pub(crate) fn property(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    key: &str,
) -> Result<Option<Value>, ScriptError> {
    let class = instance.class_name();
    if !DERIVED_PROPERTIES.contains(&key) || !attachment_class(host, class) {
        return Ok(None);
    }
    let local = attachment_cframe(instance);
    let world = attachment_world_frame(host, instance);
    let bone = metadata_is_a(host, class, "Bone");
    let value = match key {
        "Axis" => Some(Variant::Vector3(local.right_vector())),
        "SecondaryAxis" => Some(Variant::Vector3(local.up_vector())),
        "Position" => Some(Variant::Vector3(local.position())),
        "WorldCFrame" => Some(Variant::CFrame(world)),
        "WorldAxis" => Some(Variant::Vector3(world.right_vector())),
        "WorldSecondaryAxis" => Some(Variant::Vector3(world.up_vector())),
        "WorldPosition" => Some(Variant::Vector3(world.position())),
        "TransformedCFrame" if bone => Some(Variant::CFrame(local * bone_transform(instance))),
        "TransformedWorldCFrame" if bone => Some(Variant::CFrame(world * bone_transform(instance))),
        _ => None,
    };
    match value {
        Some(value) => Ok(Some(crate::api::property_value(
            lua, host, class, key, &value,
        )?)),
        None => Ok(None),
    }
}

/// Writes one of the `Attachment`/`Bone` properties this module derives.
///
/// The derived properties are views of the attachment's `CFrame`, so a write
/// rebuilds that frame and stores it through the ordinary property path. This
/// keeps observers, the physics mirror and the reflected property rules in one
/// place.
pub(crate) fn write_property(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    name: &str,
    value: &Value,
    from_script: bool,
) -> Result<bool, ScriptError> {
    let class = instance.class_name();
    if !DERIVED_PROPERTIES.contains(&name) || !attachment_class(host, class) {
        return Ok(false);
    }
    let local = attachment_cframe(instance);
    let parent = attachment_parent_world(host, instance);
    let bone = metadata_is_a(host, class, "Bone");
    let next = match name {
        "Axis" => {
            let axis = unit_argument(value, "Axis", 1)?;
            let up = project_axis(local.up_vector(), axis);
            Some(CFrame::from_matrix(local.position(), axis, up))
        }
        "SecondaryAxis" => {
            let axis = unit_argument(value, "SecondaryAxis", 1)?;
            let up = project_axis(axis, local.right_vector());
            Some(CFrame::from_matrix(
                local.position(),
                local.right_vector(),
                up,
            ))
        }
        "Position" => {
            let position = vector_argument(value, "Position", 1)?;
            Some(CFrame::from_position(position) * local.rotation())
        }
        "WorldCFrame" => {
            let frame = cframe_argument(value, "WorldCFrame", 1)?;
            Some(parent.inverse() * frame)
        }
        "WorldPosition" => {
            let position = vector_argument(value, "WorldPosition", 1)?;
            let local_position = parent.point_to_object_space(position);
            Some(CFrame::from_position(local_position) * local.rotation())
        }
        "WorldAxis" => {
            let axis = unit_argument(value, "WorldAxis", 1)?;
            let axis = parent.vector_to_object_space(axis);
            let up = project_axis(local.up_vector(), axis);
            Some(CFrame::from_matrix(local.position(), axis, up))
        }
        "WorldSecondaryAxis" => {
            let axis = unit_argument(value, "WorldSecondaryAxis", 1)?;
            let axis = parent.vector_to_object_space(axis);
            let up = project_axis(axis, local.right_vector());
            Some(CFrame::from_matrix(
                local.position(),
                local.right_vector(),
                up,
            ))
        }
        "TransformedCFrame" if bone => {
            let frame = cframe_argument(value, "TransformedCFrame", 1)?;
            Some(local.inverse() * frame)
        }
        "TransformedWorldCFrame" if bone => {
            let frame = cframe_argument(value, "TransformedWorldCFrame", 1)?;
            let rest = attachment_world_frame(host, instance);
            Some(rest.inverse() * frame)
        }
        _ => None,
    };
    let Some(cframe) = next else {
        return Ok(false);
    };
    let property = if name.starts_with("Transformed") {
        "Transform"
    } else {
        "CFrame"
    };
    instance_api::write_property(
        lua,
        host,
        instance,
        property,
        Value::UserData(datatypes::create_userdata(lua, cframe)?),
        from_script,
    )?;
    Ok(true)
}

/// Whether a `Constraint` links `referent` through either attachment.
fn constraint_links_attachment(constraint: &Instance, referent: Ref) -> bool {
    ["Attachment0", "Attachment1"].iter().any(|property| {
        matches!(
            constraint.get_property(property),
            Some(Variant::Ref(Some(linked))) if linked == referent
        )
    })
}

/// Whether `class` is an `Attachment` or descends from one.
fn attachment_class(host: &Rc<RefCell<HostState>>, class: &str) -> bool {
    metadata_is_a(host, class, "Attachment")
}

/// The attachment's local `CFrame` property.
fn attachment_cframe(instance: &Instance) -> CFrame {
    match instance.get_property("CFrame") {
        Some(Variant::CFrame(cframe)) => cframe,
        _ => CFrame::IDENTITY,
    }
}

/// A bone's animated offset.
fn bone_transform(instance: &Instance) -> CFrame {
    match instance.get_property("Transform") {
        Some(Variant::CFrame(cframe)) => cframe,
        _ => CFrame::IDENTITY,
    }
}

/// The ancestor frames an attachment's world frame is composed from, nearest
/// first, including the argument itself.
fn attachment_ancestor_frames(host: &Rc<RefCell<HostState>>, instance: &Instance) -> Vec<CFrame> {
    let mut frames = vec![attachment_cframe(instance)];
    let mut current = instance.parent();
    let mut depth = 0;
    while let Some(candidate) = current {
        let class = candidate.class_name();
        if metadata_is_a(host, class, "BasePart") {
            frames.push(match candidate.get_property("CFrame") {
                Some(Variant::CFrame(cframe)) => cframe,
                _ => CFrame::IDENTITY,
            });
        } else if metadata_is_a(host, class, "Attachment") {
            frames.push(attachment_cframe(&candidate));
        }
        current = candidate.parent();
        depth += 1;
        if depth >= 64 {
            break;
        }
    }
    frames
}

/// The world frame of an attachment or bone, ignoring a bone's `Transform`.
///
/// An attachment's frame is its parent's frame times its own; the parent is
/// the nearest ancestor that is a `BasePart`, `Bone` or `Attachment`. A frame
/// with no such ancestor is already in world space.
fn attachment_world_frame(host: &Rc<RefCell<HostState>>, instance: &Instance) -> CFrame {
    attachment_ancestor_frames(host, instance)
        .into_iter()
        .rev()
        .fold(CFrame::IDENTITY, |world, frame| world * frame)
}

/// The world frame of the attachment's parent, or the identity when it has
/// none.
fn attachment_parent_world(host: &Rc<RefCell<HostState>>, instance: &Instance) -> CFrame {
    let mut frames = attachment_ancestor_frames(host, instance);
    frames.remove(0);
    frames
        .into_iter()
        .rev()
        .fold(CFrame::IDENTITY, |world, frame| world * frame)
}

/// Reads the constraint force or torque member.
fn constraint_force(
    lua: &Lua,
    this: &AnyUserData,
    body: Option<Value>,
    torque: bool,
) -> mlua::Result<Value> {
    let (instance, host) = instance_self(this)?;
    let member = if torque {
        "GetDebugAppliedTorque"
    } else {
        "GetDebugAppliedForce"
    };
    if !metadata_is_a(&host, instance.class_name(), "Constraint") {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} is a Constraint method"
        )));
    }
    let value = match body_index(body.as_ref(), member)? {
        None => Vector3::ZERO,
        Some(second) => {
            let body = if second {
                ConstraintBody::Attachment1
            } else {
                ConstraintBody::Attachment0
            };
            let referent = instance.referent();
            let provider = provider(&host).map_err(mlua::Error::from)?;
            let mut world = provider.borrow_mut();
            if torque {
                world.constraint_torque(referent, body)
            } else {
                world.constraint_force(referent, body)
            }
        }
    };
    Ok(Value::UserData(datatypes::create_userdata(lua, value)?))
}

/// Maps a `bodyId` argument to a linked assembly.
///
/// The default and `0` select `Attachment0`'s assembly, `1` selects
/// `Attachment1`'s. Any other id names no linked assembly and reports zero.
fn body_index(value: Option<&Value>, member: &str) -> mlua::Result<Option<bool>> {
    let value = match value {
        None | Some(Value::Nil) => return Ok(Some(false)),
        Some(value) => value,
    };
    let index = match value {
        Value::Integer(index) => *index,
        Value::Number(index) if index.fract() == 0.0 => *index as i64,
        other => {
            return Err(mlua::Error::RuntimeError(format!(
                "invalid argument #1 to '{member}' (number expected, got {})",
                other.type_name()
            )));
        }
    };
    Ok(match index {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    })
}

/// Solves every enabled `IKControl` once for this frame.
///
/// The engine applies an `IKControl` to the rig it animates every frame. This
/// pass runs after the frame's animations have posed the chain and before the
/// physics step, so the solve sees the pose the frame presents. A disabled
/// control is not resolved, matching the public reference.
pub(crate) fn advance_ik(host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let controls = {
        let world = host.borrow().world.clone();
        let Some(world) = world else {
            return Ok(());
        };
        world.borrow_mut().ik_controls()
    };
    for referent in controls {
        let instance = host.borrow().instance(referent);
        let Some(instance) = instance else {
            continue;
        };
        if !bool_property(&instance, "Enabled").unwrap_or(true) {
            continue;
        }
        solve_control(host, &instance);
    }
    Ok(())
}

/// Runs `IKControl:Solve` and stores the produced pose.
fn solve_control(host: &Rc<RefCell<HostState>>, instance: &Instance) {
    let referent = instance.referent();
    let Some(chain) = ik_chain(host, instance) else {
        host.borrow_mut().constraints.solved.remove(&referent);
        return;
    };
    let Some(target) = smoothed_target(host, instance) else {
        host.borrow_mut().constraints.solved.remove(&referent);
        return;
    };
    let goal = IkGoal {
        target,
        kind: ik_kind(instance),
        pole: ik_pole(host, instance),
        weight: weight(instance),
    };
    let Ok(provider) = provider(host) else {
        return;
    };
    let pose = provider.borrow_mut().solve_ik(&chain, &goal);
    host.borrow_mut()
        .constraints
        .solved
        .insert(referent, SolvedControl { chain, pose });
}

/// The 1-based node index argument, converted to a zero-based offset.
fn node_index(value: &Value, member: &str) -> mlua::Result<usize> {
    let index = match value {
        Value::Integer(index) => *index,
        Value::Number(index) if index.fract() == 0.0 => *index as i64,
        other => {
            return Err(mlua::Error::RuntimeError(format!(
                "invalid argument #1 to '{member}' (number expected, got {})",
                other.type_name()
            )));
        }
    };
    if index < 1 {
        // An out-of-range index reports the identity frame rather than raising.
        return Ok(usize::MAX);
    }
    Ok((index - 1) as usize)
}

/// The current chain resolution.
fn ik_chain(host: &Rc<RefCell<HostState>>, instance: &Instance) -> Option<IkChain> {
    let provider = provider(host).ok()?;
    let referent = instance.referent();
    provider.borrow_mut().ik_chain(referent)
}

/// The chain length as the sum of the world distances between its nodes.
fn chain_length(host: &Rc<RefCell<HostState>>, instance: &Instance) -> f64 {
    let Some(chain) = ik_chain(host, instance) else {
        return 0.0;
    };
    chain
        .nodes
        .windows(2)
        .map(|pair| (pair[1].position() - pair[0].position()).magnitude())
        .sum::<f32>()
        .into()
}

/// The parent frame and node frames of the most recently solved pose, or of
/// the current chain when the control has not solved yet.
fn solved_or_current(host: &Rc<RefCell<HostState>>, instance: &Instance) -> (CFrame, Vec<CFrame>) {
    let referent = instance.referent();
    if let Some(solved) = host.borrow().constraints.solved.get(&referent) {
        return (solved.chain.parent, solved.pose.nodes.clone());
    }
    match ik_chain(host, instance) {
        Some(chain) => (chain.parent, chain.nodes),
        None => (CFrame::IDENTITY, Vec::new()),
    }
}

/// The world frame of an instance through the provider.
fn instance_world(host: &Rc<RefCell<HostState>>, referent: Option<Ref>) -> Option<CFrame> {
    let referent = referent?;
    let provider = provider(host).ok()?;
    provider.borrow_mut().world_frame(referent)
}

/// The target frame the solver reaches for, before smoothing.
///
/// The goal is the `Target` instance's world frame times the control's
/// `Offset`. `Weight` blends between the end effector's current frame and
/// that goal, so `0` leaves the effector where it is and `1` aims at the goal.
/// The `EndEffectorOffset` is applied to the effector instead: it moves the
/// pivot the solve drives and selects the look axis of a `LookAt` solve.
fn raw_target(host: &Rc<RefCell<HostState>>, instance: &Instance) -> Option<CFrame> {
    let target = instance_world(host, referent_property(instance, "Target"))?;
    let goal = target * cframe_property(instance, "Offset");
    let current = end_effector_world(host, instance)?;
    Some(current.lerp(goal, weight(instance)))
}

/// The end effector's current world frame, including the control's
/// `EndEffectorOffset`.
fn end_effector_world(host: &Rc<RefCell<HostState>>, instance: &Instance) -> Option<CFrame> {
    let end = instance_world(host, referent_property(instance, "EndEffector"))?;
    Some(end * cframe_property(instance, "EndEffectorOffset"))
}

/// The smoothed target, advanced to the host's current simulation time.
fn smoothed_target(host: &Rc<RefCell<HostState>>, instance: &Instance) -> Option<CFrame> {
    let raw = raw_target(host, instance)?;
    let referent = instance.referent();
    let smooth_time = number_property(instance, "SmoothTime")
        .unwrap_or(0.05)
        .max(0.0);
    let now = host.borrow().sim_time;
    let mut state = host.borrow_mut();
    let value = match state.constraints.targets.get(&referent).copied() {
        Some(previous) if smooth_time > 0.0 => {
            let delta = (now - previous.time).max(0.0) as f32;
            let alpha = (1.0 - (-delta / smooth_time).exp()).clamp(0.0, 1.0);
            previous.value.lerp(raw, alpha)
        }
        _ => raw,
    };
    state
        .constraints
        .targets
        .insert(referent, SmoothedTarget { value, time: now });
    Some(value)
}

/// The control's `Type` mapped to a solve rule.
fn ik_kind(instance: &Instance) -> IkKind {
    match enum_property(instance, "Type") {
        Some(1) => IkKind::Position,
        Some(2) => IkKind::Rotation,
        Some(3) => IkKind::LookAt,
        _ => IkKind::Transform,
    }
}

/// The control's `Weight`, clamped to `[0, 1]`.
fn weight(instance: &Instance) -> f32 {
    number_property(instance, "Weight")
        .unwrap_or(1.0)
        .clamp(0.0, 1.0)
}

/// The pole instance's world position.
fn ik_pole(host: &Rc<RefCell<HostState>>, instance: &Instance) -> Option<Vector3> {
    instance_world(host, referent_property(instance, "Pole")).map(CFrame::position)
}

/// Reads a `Ref` property.
fn referent_property(instance: &Instance, property: &str) -> Option<Ref> {
    match instance.get_property(property) {
        Some(Variant::Ref(referent)) => referent,
        _ => None,
    }
}

/// Reads a `CFrame` property, defaulting to the identity.
fn cframe_property(instance: &Instance, property: &str) -> CFrame {
    match instance.get_property(property) {
        Some(Variant::CFrame(cframe)) => cframe,
        _ => CFrame::IDENTITY,
    }
}

/// Reads a numeric property.
fn number_property(instance: &Instance, property: &str) -> Option<f32> {
    match instance.get_property(property) {
        Some(Variant::Float32(value)) => Some(value),
        Some(Variant::Float64(value)) => Some(value as f32),
        Some(Variant::Int32(value)) => Some(value as f32),
        Some(Variant::Int64(value)) => Some(value as f32),
        _ => None,
    }
}

/// Reads a boolean property.
fn bool_property(instance: &Instance, property: &str) -> Option<bool> {
    match instance.get_property(property) {
        Some(Variant::Bool(value)) => Some(value),
        _ => None,
    }
}

/// Reads an enumeration property's numeric value.
fn enum_property(instance: &Instance, property: &str) -> Option<u32> {
    match instance.get_property(property) {
        Some(Variant::Enum(value)) => Some(value.0),
        Some(Variant::Int32(value)) => Some(value as u32),
        _ => None,
    }
}

/// Reads a `Vector3` argument.
fn vector_argument(
    value: &Value,
    member: &'static str,
    position: usize,
) -> Result<Vector3, ScriptError> {
    datatypes::userdata::<Vector3>(value, "Vector3").map_err(|_| ScriptError::InvalidArgument {
        member,
        position,
        expected: "Vector3",
    })
}

/// Reads a `CFrame` argument.
fn cframe_argument(
    value: &Value,
    member: &'static str,
    position: usize,
) -> Result<CFrame, ScriptError> {
    datatypes::userdata::<CFrame>(value, "CFrame").map_err(|_| ScriptError::InvalidArgument {
        member,
        position,
        expected: "CFrame",
    })
}

/// Reads a non-zero unit-vector argument.
fn unit_argument(
    value: &Value,
    member: &'static str,
    position: usize,
) -> Result<Vector3, ScriptError> {
    let vector = vector_argument(value, member, position)?;
    let magnitude = vector.magnitude();
    if magnitude <= 1e-9 || !magnitude.is_finite() {
        return Err(ScriptError::InvalidArgument {
            member,
            position,
            expected: "a non-zero Vector3",
        });
    }
    Ok(vector / magnitude)
}

/// `candidate` projected onto the plane perpendicular to the unit `axis`.
///
/// A candidate parallel to the axis has no projection; the fallback picks the
/// world axis least aligned with `axis`, so the result is always a frame.
fn project_axis(candidate: Vector3, axis: Vector3) -> Vector3 {
    let projected = candidate - axis * candidate.dot(axis);
    if projected.magnitude() > 1e-6 {
        return projected.unit();
    }
    let reference = if axis.y.abs() < 0.9 {
        Vector3::Y_AXIS
    } else {
        Vector3::X_AXIS
    };
    let fallback = axis.cross(reference);
    if fallback.magnitude() > 1e-6 {
        fallback.unit()
    } else {
        Vector3::Z_AXIS
    }
}

/// Writes the `Axis` property and re-projects `SecondaryAxis`.
fn set_axis(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    axis: Vector3,
) -> Result<(), ScriptError> {
    let current = attachment_cframe(instance);
    let up = project_axis(current.up_vector(), axis);
    let frame = CFrame::from_matrix(current.position(), axis, up);
    instance_api::write_property(
        lua,
        host,
        instance,
        "CFrame",
        Value::UserData(datatypes::create_userdata(lua, frame)?),
        true,
    )
}

/// Writes the `SecondaryAxis` property in the plane perpendicular to `Axis`.
fn set_secondary_axis(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    axis: Vector3,
) -> Result<(), ScriptError> {
    let current = attachment_cframe(instance);
    let up = project_axis(axis, current.right_vector());
    let frame = CFrame::from_matrix(current.position(), current.right_vector(), up);
    instance_api::write_property(
        lua,
        host,
        instance,
        "CFrame",
        Value::UserData(datatypes::create_userdata(lua, frame)?),
        true,
    )
}

/// Requires an `Attachment` receiver.
fn require_attachment(
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    member: &str,
) -> mlua::Result<()> {
    if metadata_is_a(host, instance.class_name(), "Attachment") {
        Ok(())
    } else {
        Err(mlua::Error::RuntimeError(format!(
            "{member} is an Attachment method"
        )))
    }
}

/// Requires an `IKControl` receiver.
fn require_ik_control(
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    member: &str,
) -> mlua::Result<()> {
    if metadata_is_a(host, instance.class_name(), "IKControl") {
        Ok(())
    } else {
        Err(mlua::Error::RuntimeError(format!(
            "{member} is an IKControl method"
        )))
    }
}

/// Whether `class` is `base` or descends from it.
fn metadata_is_a(host: &Rc<RefCell<HostState>>, class: &str, base: &str) -> bool {
    let metadata = host.borrow().metadata.clone();
    host::is_a(metadata.as_ref(), class, base)
}

/// The context's world provider, or the typed missing-provider error.
fn provider(host: &Rc<RefCell<HostState>>) -> Result<Rc<RefCell<dyn WorldQueries>>, ScriptError> {
    host.borrow()
        .world
        .clone()
        .ok_or(ScriptError::WorldQuery(WorldQueryError::NoProvider))
}

/// The instance and host behind a member receiver.
fn instance_self(this: &AnyUserData) -> mlua::Result<(Instance, Rc<RefCell<HostState>>)> {
    let data = this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError("expected an Instance".to_owned()))?;
    Ok((data.instance.clone(), Rc::clone(&data.host)))
}
