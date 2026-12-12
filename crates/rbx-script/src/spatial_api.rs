//! Spatial and assembly members of `PVInstance`, `Model`, `BasePart` and
//! `Workspace`.
//!
//! `PVInstance:GetPivot`/`PivotTo`, the `Model` bounding-box and scaling
//! family, and `BasePart:GetRootPart`/`GetVelocityAtPosition` are computed
//! here. The parts of a model are the `BasePart` descendants of its tree
//! (Terrain excluded), exactly the parts the physics mirror simulates.
//!
//! Members that need simulation state — touching parts, rigid connections,
//! assembly velocity, network ownership and the awake-part count — are
//! delegated to the context's [`crate::world::WorldQueries`] provider, so a
//! context without one raises [`crate::WorldQueryError::NoProvider`] like the
//! other world queries.
//!
//! The network-ownership API is server-only. Every getter and setter raises
//! `Network Ownership API can only be called from the Server` from a client
//! or plugin context, and the setters refuse a part in an anchored assembly
//! with the documented `Anchored` message.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, Table, Value};
use rbx_dom::Instance;
use rbx_math::{CFrame, Vector3};
use rbx_variant::{Ref, Variant};

use crate::datatypes;
use crate::error::ScriptError;
use crate::host::{self, HostState, ScriptContextKind, flush};
use crate::instance_api;
use crate::world::{OverlapQuery, QueryFilter, WorldQueries, WorldQueryError};
use crate::world_api;

/// The members inherited from `PVInstance`.
const PV_METHODS: [&str; 2] = ["GetPivot", "PivotTo"];

/// The `Model`-only members.
const MODEL_METHODS: [&str; 21] = [
    "AddPersistentPlayer",
    "BreakJoints",
    "GetBoundingBox",
    "GetExtentsSize",
    "GetModelCFrame",
    "GetModelSize",
    "GetPersistentPlayers",
    "GetPrimaryPartCFrame",
    "GetScale",
    "MakeJoints",
    "MoveTo",
    "RemovePersistentPlayer",
    "ResetOrientationToIdentity",
    "ScaleTo",
    "SetIdentityOrientation",
    "SetPrimaryPartCFrame",
    "TranslateBy",
    "breakJoints",
    "makeJoints",
    "move",
    "moveTo",
];

/// The `BasePart`-only members answered here.
const BASE_METHODS: [&str; 28] = [
    "AngularAccelerationToTorque",
    "BindToCollisionSummaries",
    "BreakJoints",
    "CanCollideWith",
    "CanSetNetworkOwnership",
    "GetClosestPointOnSurface",
    "GetConnectedParts",
    "GetJoints",
    "GetNetworkOwner",
    "GetNetworkOwnershipAuto",
    "GetNoCollisionConstraints",
    "GetRenderCFrame",
    "GetRootPart",
    "GetTouchingParts",
    "GetVelocityAtPosition",
    "IntersectAsync",
    "IsGrounded",
    "MakeJoints",
    "Resize",
    "SetNetworkOwner",
    "SetNetworkOwnershipAuto",
    "SubtractAsync",
    "TorqueToAngularAcceleration",
    "UnionAsync",
    "breakJoints",
    "getMass",
    "makeJoints",
    "resize",
];

/// The `Workspace`-only joint members.
const WORKSPACE_METHODS: [&str; 2] = ["JoinToOutsiders", "UnjoinFromOutsiders"];

/// The maximum number of upward correction passes `MoveTo` performs before it
/// gives up on finding clear space.
const MOVE_TO_PASSES: usize = 64;

/// The gap left between a moved model and an obstruction.
const MOVE_TO_CLEARANCE: f32 = 0.001;

/// Creates the spatial member functions and stores them for member lookup.
pub(crate) fn install(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let mut methods: HashMap<&'static str, Function> = HashMap::new();

    methods.insert(
        "GetPivot",
        lua.create_function(|lua, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            let cframe = match pivot_kind(&host, &instance) {
                Some(false) => part_pivot(&host, &instance),
                Some(true) => model_pivot(&host, &instance),
                None => return Err(not_a_member(&instance, "GetPivot")),
            };
            datatypes::create_userdata(lua, cframe)
        })?,
    );

    methods.insert(
        "PivotTo",
        lua.create_function(|_, (this, target): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            let target = world_api::cframe_value(&target, "PivotTo")?;
            match pivot_kind(&host, &instance) {
                Some(false) => part_pivot_to(&host, &instance, target),
                Some(true) => model_pivot_to(&host, &instance, target),
                None => Err(not_a_member(&instance, "PivotTo")),
            }
        })?,
    );

    methods.insert(
        "GetBoundingBox",
        lua.create_function(|lua, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            let (cframe, size) = model_bounds(&host, &instance);
            Ok((
                datatypes::create_userdata(lua, cframe)?,
                datatypes::create_userdata(lua, size)?,
            ))
        })?,
    );

    methods.insert(
        "GetExtentsSize",
        lua.create_function(|lua, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            let (_, size) = model_bounds(&host, &instance);
            datatypes::create_userdata(lua, size)
        })?,
    );

    methods.insert(
        "GetScale",
        lua.create_function(|_, this: AnyUserData| {
            let (instance, _) = instance_self(&this)?;
            Ok(model_scale(&instance))
        })?,
    );

    methods.insert(
        "ScaleTo",
        lua.create_function(|_, (this, scale): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            let scale = datatypes::number(&scale).map_err(|error| {
                mlua::Error::RuntimeError(format!("ScaleTo expects a number: {error}"))
            })?;
            scale_model(&host, &instance, scale)
        })?,
    );

    methods.insert(
        "MoveTo",
        lua.create_function(|_, (this, position): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            let position = world_api::vector(&position, "MoveTo")?;
            move_model_to(&host, &instance, position)
        })?,
    );

    methods.insert(
        "TranslateBy",
        lua.create_function(|_, (this, delta): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            let delta = world_api::vector(&delta, "TranslateBy")?;
            translate_model(&host, &instance, delta)
        })?,
    );

    methods.insert(
        "GetTouchingParts",
        lua.create_function(|lua, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            let provider = require_provider(&host)?;
            let parts = provider
                .borrow_mut()
                .touching_parts(instance.referent())
                .map_err(world_error)?;
            world_api::parts_value(lua, &host, parts)
        })?,
    );

    methods.insert(
        "GetConnectedParts",
        lua.create_function(|lua, (this, recursive): (AnyUserData, Option<bool>)| {
            let (instance, host) = instance_self(&this)?;
            let provider = require_provider(&host)?;
            let parts = provider
                .borrow_mut()
                .connected_parts(instance.referent(), recursive.unwrap_or(false))
                .map_err(world_error)?;
            world_api::parts_value(lua, &host, parts)
        })?,
    );

    methods.insert(
        "GetVelocityAtPosition",
        lua.create_function(|lua, (this, position): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            let position = world_api::vector(&position, "GetVelocityAtPosition")?;
            let provider = require_provider(&host)?;
            let velocity = provider
                .borrow_mut()
                .velocity_at_position(instance.referent(), position)
                .unwrap_or(Vector3::ZERO);
            datatypes::create_userdata(lua, velocity)
        })?,
    );

    methods.insert(
        "GetRootPart",
        lua.create_function(|lua, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            let provider = require_provider(&host)?;
            let root = provider
                .borrow_mut()
                .assembly_root_part(instance.referent());
            let value = match root.and_then(|referent| host.borrow().instance(referent)) {
                Some(root) => Value::UserData(instance_api::instance_value(lua, &host, &root)?),
                None => Value::Nil,
            };
            Ok(value)
        })?,
    );

    methods.insert(
        "CanSetNetworkOwnership",
        lua.create_function(|_, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_server(&host)?;
            let provider = require_provider(&host)?;
            let check = provider
                .borrow_mut()
                .can_set_network_ownership(instance.referent());
            Ok((check.settable, check.reason))
        })?,
    );

    methods.insert(
        "GetNetworkOwner",
        lua.create_function(|lua, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_server(&host)?;
            let provider = require_provider(&host)?;
            let owner = provider.borrow_mut().network_owner(instance.referent());
            let value = match owner.and_then(|referent| host.borrow().instance(referent)) {
                Some(owner) => Value::UserData(instance_api::instance_value(lua, &host, &owner)?),
                None => Value::Nil,
            };
            Ok(value)
        })?,
    );

    methods.insert(
        "GetNetworkOwnershipAuto",
        lua.create_function(|_, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_server(&host)?;
            let provider = require_provider(&host)?;
            Ok(provider
                .borrow_mut()
                .network_ownership_auto(instance.referent()))
        })?,
    );

    methods.insert(
        "SetNetworkOwner",
        lua.create_function(|_, (this, owner): (AnyUserData, Option<Value>)| {
            let (instance, host) = instance_self(&this)?;
            require_server(&host)?;
            let owner = match owner {
                None | Some(Value::Nil) => None,
                Some(value) => Some(player_ref(&host, &value, "SetNetworkOwner")?),
            };
            let provider = require_provider(&host)?;
            provider
                .borrow_mut()
                .set_network_owner(instance.referent(), owner)
                .map_err(world_error)
        })?,
    );

    methods.insert(
        "SetNetworkOwnershipAuto",
        lua.create_function(|_, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_server(&host)?;
            let provider = require_provider(&host)?;
            provider
                .borrow_mut()
                .set_network_ownership_auto(instance.referent())
                .map_err(world_error)
        })?,
    );

    methods.insert(
        "GetNumAwakeParts",
        lua.create_function(|_, this: AnyUserData| {
            let (_, host) = instance_self(&this)?;
            let provider = require_provider(&host)?;
            Ok(provider.borrow_mut().awake_part_count() as i64)
        })?,
    );

    // Deprecated `Model` transform aliases. The public documentation keeps
    // them for compatibility: `GetModelCFrame` reads the model pivot,
    // `GetModelSize` the bounding-box size, `move`/`moveTo` are `MoveTo`
    // variants, and the two orientation setters are documented no-ops.
    methods.insert(
        "GetModelCFrame",
        lua.create_function(|lua, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_model(&host, &instance, "GetModelCFrame")?;
            datatypes::create_userdata(lua, model_pivot(&host, &instance))
        })?,
    );
    methods.insert(
        "GetModelSize",
        lua.create_function(|lua, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_model(&host, &instance, "GetModelSize")?;
            let (_, size) = model_bounds(&host, &instance);
            datatypes::create_userdata(lua, size)
        })?,
    );
    methods.insert(
        "GetPrimaryPartCFrame",
        lua.create_function(|lua, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_model(&host, &instance, "GetPrimaryPartCFrame")?;
            let primary = primary_part(&host, &instance)
                .ok_or_else(|| primary_missing("GetPrimaryPartCFrame"))?;
            datatypes::create_userdata(lua, part_cframe(&host, &primary))
        })?,
    );
    methods.insert(
        "SetPrimaryPartCFrame",
        lua.create_function(|_, (this, target): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            require_model(&host, &instance, "SetPrimaryPartCFrame")?;
            let target = world_api::cframe_value(&target, "SetPrimaryPartCFrame")?;
            set_primary_part_cframe(&host, &instance, target)
        })?,
    );
    methods.insert(
        "ResetOrientationToIdentity",
        lua.create_function(|_, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_model(&host, &instance, "ResetOrientationToIdentity")?;
            Ok(())
        })?,
    );
    methods.insert(
        "SetIdentityOrientation",
        lua.create_function(|_, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_model(&host, &instance, "SetIdentityOrientation")?;
            Ok(())
        })?,
    );
    methods.insert(
        "move",
        lua.create_function(|_, (this, position): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            require_model(&host, &instance, "move")?;
            let position = world_api::vector(&position, "move")?;
            move_model_to(&host, &instance, position)
        })?,
    );
    methods.insert(
        "moveTo",
        lua.create_function(|_, (this, position): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            require_model(&host, &instance, "moveTo")?;
            let position = world_api::vector(&position, "moveTo")?;
            move_model_to(&host, &instance, position)
        })?,
    );

    methods.insert(
        "GetPersistentPlayers",
        lua.create_function(|lua, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_model(&host, &instance, "GetPersistentPlayers")?;
            let players = host
                .borrow()
                .persistent_players
                .get(&instance.referent())
                .cloned()
                .unwrap_or_default();
            let table: Table = lua.create_table()?;
            let mut index = 0;
            for referent in players {
                let Some(player) = host.borrow().instance(referent) else {
                    continue;
                };
                index += 1;
                table.raw_set(
                    index,
                    Value::UserData(instance_api::instance_value(lua, &host, &player)?),
                )?;
            }
            Ok(table)
        })?,
    );
    methods.insert(
        "AddPersistentPlayer",
        lua.create_function(|_, (this, player): (AnyUserData, Option<Value>)| {
            let (instance, host) = instance_self(&this)?;
            require_model(&host, &instance, "AddPersistentPlayer")?;
            let Some(player) = player.filter(|value| !matches!(value, Value::Nil)) else {
                return Ok(());
            };
            let referent = player_ref(&host, &player, "AddPersistentPlayer")?;
            let mut state = host.borrow_mut();
            let players = state
                .persistent_players
                .entry(instance.referent())
                .or_default();
            if !players.contains(&referent) {
                players.push(referent);
            }
            Ok(())
        })?,
    );
    methods.insert(
        "RemovePersistentPlayer",
        lua.create_function(|_, (this, player): (AnyUserData, Option<Value>)| {
            let (instance, host) = instance_self(&this)?;
            require_model(&host, &instance, "RemovePersistentPlayer")?;
            let Some(player) = player.filter(|value| !matches!(value, Value::Nil)) else {
                return Ok(());
            };
            let referent = player_ref(&host, &player, "RemovePersistentPlayer")?;
            if let Some(players) = host
                .borrow_mut()
                .persistent_players
                .get_mut(&instance.referent())
            {
                players.retain(|entry| *entry != referent);
            }
            Ok(())
        })?,
    );

    // Deprecated surface-joint and part members.
    for name in ["MakeJoints", "makeJoints"] {
        methods.insert(
            name,
            lua.create_function(|lua, this: AnyUserData| {
                let (instance, host) = instance_self(&this)?;
                make_joints(lua, &host, &instance, JointCreationMode::All)
            })?,
        );
    }
    for name in ["BreakJoints", "breakJoints"] {
        methods.insert(
            name,
            lua.create_function(|lua, this: AnyUserData| {
                let (instance, host) = instance_self(&this)?;
                break_joints(lua, &host, &instance)
            })?,
        );
    }
    methods.insert(
        "JoinToOutsiders",
        lua.create_function(
            |lua, (this, objects, mode): (AnyUserData, Value, Option<Value>)| {
                let (instance, host) = instance_self(&this)?;
                require_workspace(&host, &instance, "JoinToOutsiders")?;
                let parts = instances_argument(&host, &objects, "JoinToOutsiders")?;
                let mode = joint_creation_mode(mode.as_ref())?;
                if mode == JointCreationMode::None {
                    return Ok(());
                }
                join_listed_to_outsiders(lua, &host, &parts, mode)
            },
        )?,
    );
    methods.insert(
        "UnjoinFromOutsiders",
        lua.create_function(|lua, (this, objects): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            require_workspace(&host, &instance, "UnjoinFromOutsiders")?;
            let parts = instances_argument(&host, &objects, "UnjoinFromOutsiders")?;
            unjoin_listed_from_outsiders(lua, &host, &parts)
        })?,
    );

    methods.insert(
        "getMass",
        lua.create_function(|_, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_base_part(&host, &instance, "getMass")?;
            let provider = require_provider(&host)?;
            provider
                .borrow_mut()
                .part_mass(instance.referent())
                .ok_or_else(|| {
                    mlua::Error::from(ScriptError::WorldQuery(WorldQueryError::InvalidArgument(
                        format!("{} is not in the physics world", instance.get_full_name()),
                    )))
                })
        })?,
    );
    methods.insert(
        "GetRenderCFrame",
        lua.create_function(|lua, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_base_part(&host, &instance, "GetRenderCFrame")?;
            datatypes::create_userdata(lua, part_cframe(&host, &instance))
        })?,
    );
    for name in ["Resize", "resize"] {
        methods.insert(
            name,
            lua.create_function(
                move |_, (this, normal, delta): (AnyUserData, Value, Value)| {
                    let (instance, host) = instance_self(&this)?;
                    require_base_part(&host, &instance, name)?;
                    let normal = enum_argument(&host, &normal, "NormalId", name)?;
                    let delta = number_argument(&delta, name)?;
                    resize_part(&host, &instance, normal, delta)
                },
            )?,
        );
    }
    methods.insert(
        "GetClosestPointOnSurface",
        lua.create_function(|lua, (this, position): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            require_base_part(&host, &instance, "GetClosestPointOnSurface")?;
            let position = world_api::vector(&position, "GetClosestPointOnSurface")?;
            let closest = closest_point_on_surface(&host, &instance, position);
            datatypes::create_userdata(lua, closest)
        })?,
    );
    methods.insert(
        "CanCollideWith",
        lua.create_function(|_, (this, other): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            require_base_part(&host, &instance, "CanCollideWith")?;
            let other_referent = world_api::instance_ref(&other, "CanCollideWith")?;
            let other_instance = host.borrow().instance(other_referent).ok_or_else(|| {
                mlua::Error::RuntimeError("CanCollideWith expects a BasePart".to_owned())
            })?;
            require_base_part(&host, &other_instance, "CanCollideWith")?;
            let provider = require_provider(&host)?;
            Ok(provider
                .borrow_mut()
                .can_collide_with(instance.referent(), other_referent))
        })?,
    );
    methods.insert(
        "GetJoints",
        lua.create_function(|lua, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_base_part(&host, &instance, "GetJoints")?;
            let provider = require_provider(&host)?;
            let joints = provider
                .borrow_mut()
                .joints_of(instance.referent())
                .map_err(world_error)?;
            world_api::parts_value(lua, &host, joints)
        })?,
    );
    methods.insert(
        "GetNoCollisionConstraints",
        lua.create_function(|lua, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_base_part(&host, &instance, "GetNoCollisionConstraints")?;
            let provider = require_provider(&host)?;
            let constraints = provider
                .borrow_mut()
                .no_collision_constraints_of(instance.referent())
                .map_err(world_error)?;
            world_api::parts_value(lua, &host, constraints)
        })?,
    );
    methods.insert(
        "IsGrounded",
        lua.create_function(|_, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_base_part(&host, &instance, "IsGrounded")?;
            let provider = require_provider(&host)?;
            Ok(provider.borrow_mut().is_grounded(instance.referent()))
        })?,
    );
    methods.insert(
        "AngularAccelerationToTorque",
        lua.create_function(
            |lua, (this, acceleration, velocity): (AnyUserData, Value, Option<Value>)| {
                let (instance, host) = instance_self(&this)?;
                require_base_part(&host, &instance, "AngularAccelerationToTorque")?;
                let acceleration = world_api::vector(&acceleration, "AngularAccelerationToTorque")?;
                let velocity = match velocity {
                    None | Some(Value::Nil) => Vector3::ZERO,
                    Some(velocity) => world_api::vector(&velocity, "AngularAccelerationToTorque")?,
                };
                let provider = require_provider(&host)?;
                let torque = provider.borrow_mut().angular_acceleration_to_torque(
                    instance.referent(),
                    acceleration,
                    velocity,
                );
                let value =
                    torque.unwrap_or(Vector3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY));
                datatypes::create_userdata(lua, value)
            },
        )?,
    );
    methods.insert(
        "TorqueToAngularAcceleration",
        lua.create_function(
            |lua, (this, torque, velocity): (AnyUserData, Value, Option<Value>)| {
                let (instance, host) = instance_self(&this)?;
                require_base_part(&host, &instance, "TorqueToAngularAcceleration")?;
                let torque = world_api::vector(&torque, "TorqueToAngularAcceleration")?;
                let velocity = match velocity {
                    None | Some(Value::Nil) => Vector3::ZERO,
                    Some(velocity) => world_api::vector(&velocity, "TorqueToAngularAcceleration")?,
                };
                let provider = require_provider(&host)?;
                let acceleration = provider
                    .borrow_mut()
                    .torque_to_angular_acceleration(instance.referent(), torque, velocity)
                    .unwrap_or(Vector3::ZERO);
                datatypes::create_userdata(lua, acceleration)
            },
        )?,
    );
    methods.insert(
        "BindToCollisionSummaries",
        lua.create_function(|_, (this, callback): (AnyUserData, Value)| -> mlua::Result<()> {
            let (instance, host) = instance_self(&this)?;
            require_base_part(&host, &instance, "BindToCollisionSummaries")?;
            if !matches!(callback, Value::Function(_)) {
                return Err(mlua::Error::RuntimeError(
                    "BindToCollisionSummaries expects a function".to_owned(),
                ));
            }
            if !in_workspace(&host, &instance) {
                return Err(mlua::Error::RuntimeError(
                    "BindToCollisionSummaries requires the part to be a descendant of Workspace"
                        .to_owned(),
                ));
            }
            // The solver exposes touch transitions only, not the per-frame
            // contact patches this callback describes (`docs/spec/physics.md`
            // 3.12 records the gap).
            Err(mlua::Error::RuntimeError(
                "BindToCollisionSummaries is not supported: this engine does not produce contact summaries"
                    .to_owned(),
            ))
        })?,
    );
    for name in ["UnionAsync", "SubtractAsync", "IntersectAsync"] {
        methods.insert(
            name,
            lua.create_function(
                move |_,
                      (this, parts, _collision_fidelity, _render_fidelity): (
                    AnyUserData,
                    Value,
                    Option<Value>,
                    Option<Value>,
                )|
                      -> mlua::Result<()> {
                    let (instance, host) = instance_self(&this)?;
                    require_base_part(&host, &instance, name)?;
                    // The documented preconditions are checked before the
                    // capability gap is reported.
                    let parts = instances_argument(&host, &parts, name)?;
                    if instance.class_name() == "Terrain"
                        || parts.iter().any(|part| part.class_name() == "Terrain")
                    {
                        return Err(mlua::Error::RuntimeError(format!(
                            "{name} only supports Parts, not Terrain"
                        )));
                    }
                    Err(mlua::Error::RuntimeError(format!(
                        "{name} is not supported: CSG operations are not available in this engine"
                    )))
                },
            )?,
        );
    }

    let mut state = host.borrow_mut();
    for (name, function) in methods {
        state.functions.spatial_methods.insert(name, function);
    }
    Ok(())
}

/// The spatial member for `class` and `key`, when the class exposes it.
pub(crate) fn member_function(
    host: &Rc<RefCell<HostState>>,
    class: &str,
    key: &str,
) -> Option<Function> {
    let metadata = host.borrow().metadata.clone();
    let pv = PV_METHODS.contains(&key) && host::is_a(metadata.as_ref(), class, "PVInstance");
    let model = MODEL_METHODS.contains(&key) && host::is_a(metadata.as_ref(), class, "Model");
    let part = BASE_METHODS.contains(&key) && host::is_a(metadata.as_ref(), class, "BasePart");
    let workspace = (key == "GetNumAwakeParts" || WORKSPACE_METHODS.contains(&key))
        && host::is_a(metadata.as_ref(), class, "Workspace");
    let allowed = pv || model || part || workspace;
    if !allowed {
        return None;
    }
    host.borrow().functions.spatial_methods.get(key).cloned()
}

/// Whether `instance` is a `BasePart` (false) or a `Model` (true) for pivot
/// purposes.
fn pivot_kind(host: &Rc<RefCell<HostState>>, instance: &Instance) -> Option<bool> {
    let class = instance.class_name();
    let metadata = host.borrow().metadata.clone();
    if host::is_a(metadata.as_ref(), class, "Model") {
        Some(true)
    } else if host::is_a(metadata.as_ref(), class, "BasePart") {
        Some(false)
    } else {
        None
    }
}

/// A stored value, or the class declaration's default.
fn property(host: &Rc<RefCell<HostState>>, instance: &Instance, name: &str) -> Option<Variant> {
    instance.get_property(name).or_else(|| {
        let class = instance.class_name();
        host.borrow().metadata.default_property(class, name)
    })
}

/// A stored `CFrame` property, without consulting the declaration default.
fn stored_cframe(instance: &Instance, name: &str) -> Option<CFrame> {
    match instance.get_property(name) {
        Some(Variant::CFrame(cframe)) => Some(cframe),
        _ => None,
    }
}

/// A part's `CFrame`.
fn part_cframe(host: &Rc<RefCell<HostState>>, part: &Instance) -> CFrame {
    match property(host, part, "CFrame") {
        Some(Variant::CFrame(cframe)) => cframe,
        _ => CFrame::IDENTITY,
    }
}

/// A part's `Size`.
fn part_size(host: &Rc<RefCell<HostState>>, part: &Instance) -> Vector3 {
    match property(host, part, "Size") {
        Some(Variant::Vector3(size)) => size,
        _ => Vector3::ZERO,
    }
}

/// A part's `PivotOffset`.
fn part_pivot_offset(host: &Rc<RefCell<HostState>>, part: &Instance) -> CFrame {
    match property(host, part, "PivotOffset") {
        Some(Variant::CFrame(cframe)) => cframe,
        _ => CFrame::IDENTITY,
    }
}

/// A part's pivot: `CFrame * PivotOffset`.
fn part_pivot(host: &Rc<RefCell<HostState>>, part: &Instance) -> CFrame {
    part_cframe(host, part) * part_pivot_offset(host, part)
}

/// Every `BasePart` descendant of `model`, in tree order.
fn model_parts(host: &Rc<RefCell<HostState>>, model: &Instance) -> Vec<Instance> {
    let metadata = host.borrow().metadata.clone();
    model
        .descendants()
        .into_iter()
        .filter(|descendant| {
            let class = descendant.class_name();
            class != "Terrain" && host::is_a(metadata.as_ref(), class, "BasePart")
        })
        .collect()
}

/// The stored `PrimaryPart`, when it resolves to a `BasePart`.
fn primary_part(host: &Rc<RefCell<HostState>>, model: &Instance) -> Option<Instance> {
    let Some(Variant::Ref(Some(referent))) = model.get_property("PrimaryPart") else {
        return None;
    };
    let part = host.borrow().instance(referent)?;
    let class = part.class_name();
    let metadata = host.borrow().metadata.clone();
    host::is_a(metadata.as_ref(), class, "BasePart").then_some(part)
}

/// The model's pivot.
///
/// The primary part's pivot wins; otherwise an explicitly stored
/// `WorldPivot`; otherwise the centre of the model's world bounding box with
/// identity orientation, which is the documented behaviour of a model whose
/// `WorldPivot` has never been set.
fn model_pivot(host: &Rc<RefCell<HostState>>, model: &Instance) -> CFrame {
    if let Some(primary) = primary_part(host, model) {
        return part_pivot(host, &primary);
    }
    if world_pivot_explicit(host, model)
        && let Some(world_pivot) = stored_cframe(model, "WorldPivot")
    {
        return world_pivot;
    }
    auto_pivot(host, model)
}

/// Whether a model's `WorldPivot` has been set since the session began.
///
/// `WorldPivot` is materialised with an identity default on creation, so the
/// stored value alone cannot distinguish "never set" from "set to identity".
/// A model that has never been set tracks the centre of its bounding box.
fn world_pivot_explicit(host: &Rc<RefCell<HostState>>, model: &Instance) -> bool {
    host.borrow()
        .explicit_world_pivots
        .contains(&model.referent())
}

/// Stores a model's `WorldPivot` and marks the pivot explicit.
fn set_world_pivot(
    host: &Rc<RefCell<HostState>>,
    model: &Instance,
    cframe: CFrame,
) -> mlua::Result<()> {
    model
        .set_property("WorldPivot", Variant::CFrame(cframe))
        .map_err(|error| mlua::Error::RuntimeError(format!("could not set WorldPivot: {error}")))?;
    host.borrow_mut()
        .explicit_world_pivots
        .insert(model.referent());
    Ok(())
}

/// Marks a model's `WorldPivot` explicit after an ordinary property write.
pub(crate) fn notify_property_written(
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    name: &str,
) {
    if name != "WorldPivot" {
        return;
    }
    let class = instance.class_name();
    let metadata = host.borrow().metadata.clone();
    if host::is_a(metadata.as_ref(), class, "Model") {
        host.borrow_mut()
            .explicit_world_pivots
            .insert(instance.referent());
    }
}

/// Reads `Model.WorldPivot` as the live pivot when it has never been set.
pub(crate) fn special_property(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    key: &str,
) -> Result<Option<Value>, ScriptError> {
    if key != "WorldPivot" {
        return Ok(None);
    }
    let class = instance.class_name();
    let metadata = host.borrow().metadata.clone();
    if !host::is_a(metadata.as_ref(), class, "Model") {
        return Ok(None);
    }
    if primary_part(host, instance).is_none() && !world_pivot_explicit(host, instance) {
        let pivot = auto_pivot(host, instance);
        return Ok(Some(Value::UserData(datatypes::create_userdata(
            lua, pivot,
        )?)));
    }
    Ok(None)
}

/// The centre of the model's axis-aligned world bounding box.
fn auto_pivot(host: &Rc<RefCell<HostState>>, model: &Instance) -> CFrame {
    let parts = model_parts(host, model);
    match world_aabb(host, &parts) {
        Some((minimum, maximum)) => CFrame::from_position((minimum + maximum) * 0.5),
        None => CFrame::IDENTITY,
    }
}

/// The eight corners of `part` in world space.
fn part_corners(host: &Rc<RefCell<HostState>>, part: &Instance) -> [Vector3; 8] {
    let cframe = part_cframe(host, part);
    let half = part_size(host, part) * 0.5;
    let mut corners = [Vector3::ZERO; 8];
    let mut index = 0;
    for x in [-1.0_f32, 1.0] {
        for y in [-1.0_f32, 1.0] {
            for z in [-1.0_f32, 1.0] {
                corners[index] = cframe * Vector3::new(half.x * x, half.y * y, half.z * z);
                index += 1;
            }
        }
    }
    corners
}

/// The axis-aligned world bounds of a set of parts.
fn world_aabb(host: &Rc<RefCell<HostState>>, parts: &[Instance]) -> Option<(Vector3, Vector3)> {
    let mut minimum: Option<Vector3> = None;
    let mut maximum: Option<Vector3> = None;
    for part in parts {
        for corner in part_corners(host, part) {
            minimum = Some(minimum.map_or(corner, |current| current.min(corner)));
            maximum = Some(maximum.map_or(corner, |current| current.max(corner)));
        }
    }
    Some((minimum?, maximum?))
}

/// The oriented bounding box of a model, in the model pivot's frame.
fn model_bounds(host: &Rc<RefCell<HostState>>, model: &Instance) -> (CFrame, Vector3) {
    let parts = model_parts(host, model);
    if parts.is_empty() {
        return (CFrame::IDENTITY, Vector3::ZERO);
    }
    let pivot = model_pivot(host, model);
    let inverse = pivot.inverse();
    let mut minimum: Option<Vector3> = None;
    let mut maximum: Option<Vector3> = None;
    for part in &parts {
        let cframe = part_cframe(host, part);
        let half = part_size(host, part) * 0.5;
        for x in [-1.0_f32, 1.0] {
            for y in [-1.0_f32, 1.0] {
                for z in [-1.0_f32, 1.0] {
                    let local =
                        inverse * (cframe * Vector3::new(half.x * x, half.y * y, half.z * z));
                    minimum = Some(minimum.map_or(local, |current| current.min(local)));
                    maximum = Some(maximum.map_or(local, |current| current.max(local)));
                }
            }
        }
    }
    let Some((minimum, maximum)) = minimum.zip(maximum) else {
        return (CFrame::IDENTITY, Vector3::ZERO);
    };
    let center = (minimum + maximum) * 0.5;
    (pivot * CFrame::from_position(center), maximum - minimum)
}

/// The canonical scale factor, defaulting to `1`.
///
/// `Scale` and `ScaleFactor` are `NotScriptable`, so their stored values are
/// read through the load-mode accessor.
fn model_scale(model: &Instance) -> f32 {
    for name in ["Scale", "ScaleFactor"] {
        if let Some(Variant::Float32(scale)) = model.get_property_for_load(name) {
            return scale;
        }
    }
    1.0
}

/// Writes a part's `CFrame`.
fn set_part_cframe(part: &Instance, cframe: CFrame) -> mlua::Result<()> {
    part.set_property("CFrame", Variant::CFrame(cframe))
        .map_err(|error| {
            mlua::Error::RuntimeError(format!("could not move {}: {error}", part.get_full_name()))
        })
}

/// Writes a part's `Size`.
fn set_part_size(part: &Instance, size: Vector3) -> mlua::Result<()> {
    part.set_property("Size", Variant::Vector3(size))
        .map_err(|error| {
            mlua::Error::RuntimeError(format!(
                "could not resize {}: {error}",
                part.get_full_name()
            ))
        })
}

/// Moves every part by a world-space delta.
fn translate_parts(
    host: &Rc<RefCell<HostState>>,
    parts: &[Instance],
    delta: Vector3,
) -> mlua::Result<()> {
    for part in parts {
        set_part_cframe(part, part_cframe(host, part) + delta)?;
    }
    Ok(())
}

/// `BasePart:PivotTo`.
fn part_pivot_to(
    host: &Rc<RefCell<HostState>>,
    part: &Instance,
    target: CFrame,
) -> mlua::Result<()> {
    let delta = target * part_pivot(host, part).inverse();
    let mut parts = vec![part.clone()];
    // A CFrame write moves the whole assembly; move every connected part
    // through the same delta so the tree matches that rule even before the
    // physics mirror reconciles.
    if let Some(provider) = provider(host)
        && let Ok(connected) = provider.borrow_mut().connected_parts(part.referent(), true)
    {
        for referent in connected {
            if let Some(connected) = host.borrow().instance(referent) {
                parts.push(connected);
            }
        }
    }
    for part in &parts {
        set_part_cframe(part, delta * part_cframe(host, part))?;
    }
    Ok(())
}

/// `Model:PivotTo`.
fn model_pivot_to(
    host: &Rc<RefCell<HostState>>,
    model: &Instance,
    target: CFrame,
) -> mlua::Result<()> {
    let delta = target * model_pivot(host, model).inverse();
    let parts = model_parts(host, model);
    for part in &parts {
        set_part_cframe(part, delta * part_cframe(host, part))?;
    }
    move_stored_pivots(host, model, delta)?;
    if primary_part(host, model).is_none() {
        set_world_pivot(host, model, target)?;
    }
    Ok(())
}

/// Transforms the stored `WorldPivot` of a model and its nested models.
fn move_stored_pivots(
    host: &Rc<RefCell<HostState>>,
    model: &Instance,
    delta: CFrame,
) -> mlua::Result<()> {
    let metadata = host.borrow().metadata.clone();
    let mut models = vec![model.clone()];
    models.extend(
        model
            .descendants()
            .into_iter()
            .filter(|descendant| host::is_a(metadata.as_ref(), descendant.class_name(), "Model")),
    );
    for nested in models {
        if !world_pivot_explicit(host, &nested) {
            continue;
        }
        let Some(world_pivot) = stored_cframe(&nested, "WorldPivot") else {
            continue;
        };
        nested
            .set_property("WorldPivot", Variant::CFrame(delta * world_pivot))
            .map_err(|error| {
                mlua::Error::RuntimeError(format!("could not set WorldPivot: {error}"))
            })?;
    }
    Ok(())
}

/// `Model:MoveTo`: place the reference part at `position` with identity
/// rotation and lift the model above any obstruction.
fn move_model_to(
    host: &Rc<RefCell<HostState>>,
    model: &Instance,
    position: Vector3,
) -> mlua::Result<()> {
    let parts = model_parts(host, model);
    let primary = primary_part(host, model);
    let reference = primary.clone().or_else(|| parts.first().cloned());
    let Some(reference) = reference else {
        if primary.is_none() {
            set_world_pivot(host, model, CFrame::from_position(position))?;
        }
        return Ok(());
    };
    let delta = CFrame::from_position(position) * part_pivot(host, &reference).inverse();
    for part in &parts {
        set_part_cframe(part, delta * part_cframe(host, part))?;
    }
    // `lift_above_obstructions` moves the parts itself so each pass can
    // re-query from the corrected pose; it returns the total lift for the
    // stored pivots.
    let shift = lift_above_obstructions(host, model, &parts)?;
    let total = CFrame::from_position(shift) * delta;
    move_stored_pivots(host, model, total)?;
    if primary.is_none() && !world_pivot_explicit(host, model) {
        // `MoveTo` ends the automatic pivot behaviour: pin the pivot where
        // the moved contents now are.
        let pivot = auto_pivot(host, model);
        set_world_pivot(host, model, pivot)?;
    }
    Ok(())
}

/// Lifts a moved model until its world box no longer overlaps any part
/// outside it. Returns the total upward shift.
fn lift_above_obstructions(
    host: &Rc<RefCell<HostState>>,
    model: &Instance,
    parts: &[Instance],
) -> mlua::Result<Vector3> {
    if parts.is_empty() {
        return Ok(Vector3::ZERO);
    }
    let Some(provider) = provider(host) else {
        return Ok(Vector3::ZERO);
    };
    let query = OverlapQuery {
        filter: QueryFilter {
            exclude: vec![model.referent()],
            ..QueryFilter::default()
        },
        max_parts: 0,
        tolerance: 0.0,
    };
    let mut shift = Vector3::ZERO;
    for _ in 0..MOVE_TO_PASSES {
        let Some((minimum, maximum)) = world_aabb(host, parts) else {
            break;
        };
        let size = maximum - minimum;
        if size == Vector3::ZERO {
            break;
        }
        let center = (minimum + maximum) * 0.5;
        let hits = provider
            .borrow_mut()
            .part_bounds_in_box(CFrame::from_position(center), size, &query)
            .map_err(world_error)?;
        if hits.is_empty() {
            break;
        }
        let mut top = minimum.y;
        for referent in hits {
            let Some(hit) = host.borrow().instance(referent) else {
                continue;
            };
            if let Some((_, hit_maximum)) = world_aabb(host, std::slice::from_ref(&hit)) {
                top = top.max(hit_maximum.y);
            }
        }
        let lift = top - minimum.y + MOVE_TO_CLEARANCE;
        if !lift.is_finite() || lift <= 0.0 {
            break;
        }
        let step = Vector3::new(0.0, lift, 0.0);
        translate_parts(host, parts, step)?;
        shift = shift + step;
    }
    Ok(shift)
}

/// `Model:TranslateBy`: shifts every part by a world-space delta.
fn translate_model(
    host: &Rc<RefCell<HostState>>,
    model: &Instance,
    delta: Vector3,
) -> mlua::Result<()> {
    let parts = model_parts(host, model);
    for part in &parts {
        set_part_cframe(part, part_cframe(host, part) + delta)?;
    }
    move_stored_pivots(host, model, CFrame::from_position(delta))
}

/// `Model:ScaleTo`: scales every part about the model pivot.
fn scale_model(host: &Rc<RefCell<HostState>>, model: &Instance, scale: f32) -> mlua::Result<()> {
    if !scale.is_finite() || scale <= 0.0 {
        return Err(mlua::Error::RuntimeError(
            "ScaleTo requires a positive scale factor".to_owned(),
        ));
    }
    let current = model_scale(model);
    let factor = if current.is_finite() && current > 0.0 {
        scale / current
    } else {
        1.0
    };
    let pivot = model_pivot(host, model);
    let inverse = pivot.inverse();
    for part in model_parts(host, model) {
        let local = inverse * part_cframe(host, &part);
        let scaled = CFrame::from_position(local.position() * factor) * local.rotation();
        set_part_cframe(&part, pivot * scaled)?;
        set_part_size(&part, part_size(host, &part) * factor)?;
    }
    let metadata = host.borrow().metadata.clone();
    let mut models = vec![model.clone()];
    models.extend(
        model
            .descendants()
            .into_iter()
            .filter(|descendant| host::is_a(metadata.as_ref(), descendant.class_name(), "Model")),
    );
    for nested in models {
        if !world_pivot_explicit(host, &nested) {
            continue;
        }
        let Some(world_pivot) = stored_cframe(&nested, "WorldPivot") else {
            continue;
        };
        let local = inverse * world_pivot;
        let scaled = CFrame::from_position(local.position() * factor) * local.rotation();
        nested
            .set_property("WorldPivot", Variant::CFrame(pivot * scaled))
            .map_err(|error| {
                mlua::Error::RuntimeError(format!("could not set WorldPivot: {error}"))
            })?;
    }
    // `Scale` and `ScaleFactor` are `NotScriptable`; the internal write goes
    // through the load path, which is the only way to store them.
    for property_name in ["Scale", "ScaleFactor"] {
        model
            .load_property(property_name, Variant::Float32(scale))
            .map_err(|error| {
                mlua::Error::RuntimeError(format!("could not set {property_name}: {error}"))
            })?;
    }
    Ok(())
}

/// The context's world provider.
fn provider(host: &Rc<RefCell<HostState>>) -> Option<Rc<RefCell<dyn WorldQueries>>> {
    host.borrow().world.clone()
}

/// The context's world provider, or the typed missing-provider error.
fn require_provider(host: &Rc<RefCell<HostState>>) -> mlua::Result<Rc<RefCell<dyn WorldQueries>>> {
    provider(host)
        .ok_or_else(|| mlua::Error::from(ScriptError::WorldQuery(WorldQueryError::NoProvider)))
}

/// Rejects a client or plugin caller of the network-ownership API.
fn require_server(host: &Rc<RefCell<HostState>>) -> mlua::Result<()> {
    if host.borrow().kind == ScriptContextKind::Server {
        Ok(())
    } else {
        Err(mlua::Error::RuntimeError(
            "Network Ownership API can only be called from the Server".to_owned(),
        ))
    }
}

/// Converts a provider failure into the script error a caller observes.
fn world_error(error: WorldQueryError) -> mlua::Error {
    mlua::Error::from(ScriptError::WorldQuery(error))
}

/// The standard error for a member looked up on the wrong class.
fn not_a_member(instance: &Instance, member: &str) -> mlua::Error {
    mlua::Error::RuntimeError(format!(
        "{member} is not a valid member of {}",
        instance.class_name()
    ))
}

/// The instance and host behind a `this` userdata.
fn instance_self(this: &AnyUserData) -> mlua::Result<(Instance, Rc<RefCell<HostState>>)> {
    let data = this
        .borrow::<instance_api::InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError("expected an Instance".to_owned()))?;
    Ok((data.instance.clone(), Rc::clone(&data.host)))
}

/// Converts an argument to a `Player` reference.
fn player_ref(host: &Rc<RefCell<HostState>>, value: &Value, member: &str) -> mlua::Result<Ref> {
    let referent = world_api::instance_ref(value, member)?;
    let Some(player) = host.borrow().instance(referent) else {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} expects a Player"
        )));
    };
    let class = player.class_name();
    let metadata = host.borrow().metadata.clone();
    if host::is_a(metadata.as_ref(), class, "Player") {
        Ok(referent)
    } else {
        Err(mlua::Error::RuntimeError(format!(
            "{member} expects a Player"
        )))
    }
}

/// The joint families the deprecated surface API can create.
#[derive(Clone, Copy, PartialEq, Eq)]
enum JointCreationMode {
    /// Create surface joints.
    All,
    /// Create surface joints (the only family this engine models).
    Surface,
    /// Create nothing.
    None,
}

/// The standard "no PrimaryPart" error.
fn primary_missing(member: &str) -> mlua::Error {
    mlua::Error::RuntimeError(format!("{member} requires the model to have a PrimaryPart"))
}

/// The `Model` member guard.
fn require_model(
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    member: &str,
) -> mlua::Result<()> {
    let metadata = host.borrow().metadata.clone();
    if host::is_a(metadata.as_ref(), instance.class_name(), "Model") {
        Ok(())
    } else {
        Err(not_a_member(instance, member))
    }
}

/// The `BasePart` member guard.
fn require_base_part(
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    member: &str,
) -> mlua::Result<()> {
    let metadata = host.borrow().metadata.clone();
    if host::is_a(metadata.as_ref(), instance.class_name(), "BasePart") {
        Ok(())
    } else {
        Err(not_a_member(instance, member))
    }
}

/// The `Workspace` member guard.
fn require_workspace(
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    member: &str,
) -> mlua::Result<()> {
    let metadata = host.borrow().metadata.clone();
    if host::is_a(metadata.as_ref(), instance.class_name(), "Workspace") {
        Ok(())
    } else {
        Err(not_a_member(instance, member))
    }
}

/// `Model:SetPrimaryPartCFrame(cframe)`: move every part so the primary part
/// lands on `cframe`, keeping the others' offsets and orientations.
fn set_primary_part_cframe(
    host: &Rc<RefCell<HostState>>,
    model: &Instance,
    target: CFrame,
) -> mlua::Result<()> {
    let primary =
        primary_part(host, model).ok_or_else(|| primary_missing("SetPrimaryPartCFrame"))?;
    let delta = target * part_cframe(host, &primary).inverse();
    for part in model_parts(host, model) {
        set_part_cframe(&part, delta * part_cframe(host, &part))?;
    }
    move_stored_pivots(host, model, delta)
}

/// The parts a deprecated joint operation covers.
fn scope_parts(host: &Rc<RefCell<HostState>>, root: &Instance) -> Vec<Instance> {
    let metadata = host.borrow().metadata.clone();
    if host::is_a(metadata.as_ref(), root.class_name(), "Model") {
        model_parts(host, root)
    } else if root.class_name() != "Terrain"
        && host::is_a(metadata.as_ref(), root.class_name(), "BasePart")
    {
        vec![root.clone()]
    } else {
        Vec::new()
    }
}

/// The nearest `WorldRoot` ancestor of `instance`, including itself.
fn world_root_of(host: &Rc<RefCell<HostState>>, instance: &Instance) -> Option<Instance> {
    let metadata = host.borrow().metadata.clone();
    let mut current = Some(instance.clone());
    while let Some(node) = current {
        if host::is_a(metadata.as_ref(), node.class_name(), "WorldRoot") {
            return Some(node);
        }
        current = node.parent();
    }
    None
}

/// Whether `instance` descends from a `Workspace`.
fn in_workspace(_host: &Rc<RefCell<HostState>>, instance: &Instance) -> bool {
    let mut current = Some(instance.clone());
    while let Some(node) = current {
        if node.class_name() == "Workspace" {
            return true;
        }
        current = node.parent();
    }
    false
}

/// Whether a class is a `JointInstance` or a `WeldConstraint`.
fn is_joint_instance(host: &Rc<RefCell<HostState>>, instance: &Instance) -> bool {
    let metadata = host.borrow().metadata.clone();
    let class = instance.class_name();
    class == "WeldConstraint" || host::is_a(metadata.as_ref(), class, "JointInstance")
}

/// The pair of part referents a joint instance links.
fn joint_pair(joint: &Instance) -> Option<(Ref, Ref)> {
    let first = match joint.get_property("Part0") {
        Some(Variant::Ref(Some(referent))) => referent,
        _ => return None,
    };
    let second = match joint.get_property("Part1") {
        Some(Variant::Ref(Some(referent))) => referent,
        _ => return None,
    };
    (first != second).then_some(if first < second {
        (first, second)
    } else {
        (second, first)
    })
}

/// The joint pairs that already exist under `root`.
fn existing_joint_pairs(host: &Rc<RefCell<HostState>>, root: &Instance) -> BTreeSet<(Ref, Ref)> {
    let mut pairs = BTreeSet::new();
    for node in root.descendants() {
        if !is_joint_instance(host, &node) {
            continue;
        }
        if let Some(pair) = joint_pair(&node) {
            pairs.insert(pair);
        }
    }
    pairs
}

/// The surface values of a part in `Right, Top, Back, Left, Bottom, Front`
/// order.
fn part_surfaces(host: &Rc<RefCell<HostState>>, part: &Instance) -> [u32; 6] {
    let names = [
        "RightSurface",
        "TopSurface",
        "BackSurface",
        "LeftSurface",
        "BottomSurface",
        "FrontSurface",
    ];
    let mut surfaces = [0_u32; 6];
    for (index, name) in names.iter().enumerate() {
        surfaces[index] = match property(host, part, name) {
            Some(Variant::Enum(value)) => value.0,
            _ => 0,
        };
    }
    surfaces
}

/// The joint class two facing surfaces create, from the documented surface
/// rules of `Model:MakeJoints`.
fn surface_joint(first: u32, second: u32) -> Option<&'static str> {
    const SMOOTH: u32 = 0;
    const GLUE: u32 = 1;
    const WELD: u32 = 2;
    const STUDS: u32 = 3;
    const INLET: u32 = 4;
    const UNIVERSAL: u32 = 5;
    const HINGE: u32 = 6;
    const MOTOR: u32 = 7;
    const STEPPING_MOTOR: u32 = 8;
    const SMOOTH_NO_OUTLINES: u32 = 10;
    let first = if first == SMOOTH_NO_OUTLINES {
        SMOOTH
    } else {
        first
    };
    let second = if second == SMOOTH_NO_OUTLINES {
        SMOOTH
    } else {
        second
    };
    if first == SMOOTH && second == SMOOTH {
        return None;
    }
    if first == GLUE || second == GLUE {
        return Some("Glue");
    }
    if first == WELD || second == WELD {
        return Some("Weld");
    }
    let studs = |surface: u32| surface == STUDS || surface == INLET || surface == UNIVERSAL;
    if studs(first) && studs(second) {
        return Some("Snap");
    }
    if first == HINGE || second == HINGE {
        return Some("Rotate");
    }
    if first == MOTOR || second == MOTOR || first == STEPPING_MOTOR || second == STEPPING_MOTOR {
        return Some("RotateV");
    }
    None
}

/// The two facing surface indices of a touching pair.
fn facing_faces(
    host: &Rc<RefCell<HostState>>,
    first: &Instance,
    second: &Instance,
) -> Option<(usize, usize)> {
    let first_cframe = part_cframe(host, first);
    let second_cframe = part_cframe(host, second);
    let local = first_cframe.point_to_object_space(second_cframe.position());
    let (axis, positive) = {
        let (mut axis, mut best) = (0_usize, local.x.abs());
        if local.y.abs() > best {
            axis = 1;
            best = local.y.abs();
        }
        if local.z.abs() > best {
            axis = 2;
        }
        let component = match axis {
            0 => local.x,
            1 => local.y,
            _ => local.z,
        };
        if best <= 1.0e-6 {
            return None;
        }
        (axis, component > 0.0)
    };
    let face = match (axis, positive) {
        (0, true) => 0,
        (0, false) => 3,
        (1, true) => 1,
        (1, false) => 4,
        (2, true) => 2,
        _ => 5,
    };
    Some((face, (face + 3) % 6))
}

/// The parent a created joint instance goes under.
fn joint_parent(host: &Rc<RefCell<HostState>>, part: &Instance) -> Instance {
    let metadata = host.borrow().metadata.clone();
    let mut current = part.parent();
    while let Some(node) = current {
        if host::is_a(metadata.as_ref(), node.class_name(), "Model") {
            return node;
        }
        current = node.parent();
    }
    if let Some(parent) = part.parent() {
        return parent;
    }
    if let Some(root) = world_root_of(host, part) {
        return root;
    }
    host.borrow().data_model.clone()
}

/// Creates one surface joint between two parts, keeping both poses.
fn create_joint(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    kind: &str,
    first: &Instance,
    second: &Instance,
) -> mlua::Result<()> {
    let dom = Rc::clone(&host.borrow().dom);
    let parent = joint_parent(host, first);
    let joint = dom
        .new_instance_with_parent(kind, Some(&parent))
        .map_err(|error| {
            mlua::Error::RuntimeError(format!("could not create a {kind} joint: {error}"))
        })?;
    let offset = part_cframe(host, first).inverse() * part_cframe(host, second);
    joint
        .set_property("Part0", Variant::Ref(Some(first.referent())))
        .map_err(|error| mlua::Error::RuntimeError(format!("could not set Part0: {error}")))?;
    joint
        .set_property("Part1", Variant::Ref(Some(second.referent())))
        .map_err(|error| mlua::Error::RuntimeError(format!("could not set Part1: {error}")))?;
    joint
        .set_property("C0", Variant::CFrame(offset))
        .map_err(|error| mlua::Error::RuntimeError(format!("could not set C0: {error}")))?;
    joint
        .set_property("C1", Variant::CFrame(CFrame::IDENTITY))
        .map_err(|error| mlua::Error::RuntimeError(format!("could not set C1: {error}")))?;
    flush(lua, host)?;
    Ok(())
}

/// Creates the surface joints between `parts` and the parts they touch.
///
/// `outsiders_only` skips pairs where both endpoints are listed, which is the
/// documented `Workspace:JoinToOutsiders` rule.
fn create_surface_joints(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    parts: &[Instance],
    outsiders_only: bool,
) -> mlua::Result<()> {
    if parts.is_empty() {
        return Ok(());
    }
    let Some(provider) = provider(host) else {
        return Ok(());
    };
    let listed: HashSet<Ref> = parts.iter().map(Instance::referent).collect();
    let mut pairs: BTreeSet<(Ref, Ref)> = BTreeSet::new();
    for part in parts {
        let touching = provider
            .borrow_mut()
            .touching_parts(part.referent())
            .map_err(world_error)?;
        for other in touching {
            if other == part.referent() {
                continue;
            }
            if outsiders_only && listed.contains(&other) {
                continue;
            }
            let pair = if part.referent() < other {
                (part.referent(), other)
            } else {
                (other, part.referent())
            };
            pairs.insert(pair);
        }
    }
    if pairs.is_empty() {
        return Ok(());
    }
    let world = world_root_of(host, &parts[0]);
    let existing = world
        .as_ref()
        .map(|root| existing_joint_pairs(host, root))
        .unwrap_or_default();
    for (first, second) in pairs {
        if existing.contains(&(first, second)) {
            continue;
        }
        let Some(first) = host.borrow().instance(first) else {
            continue;
        };
        let Some(second) = host.borrow().instance(second) else {
            continue;
        };
        if first.class_name() == "Terrain" || second.class_name() == "Terrain" {
            continue;
        }
        let metadata = host.borrow().metadata.clone();
        if !host::is_a(metadata.as_ref(), second.class_name(), "BasePart") {
            continue;
        }
        let Some((first_face, second_face)) = facing_faces(host, &first, &second) else {
            continue;
        };
        let surfaces = part_surfaces(host, &first);
        let other_surfaces = part_surfaces(host, &second);
        let Some(kind) = surface_joint(surfaces[first_face], other_surfaces[second_face]) else {
            continue;
        };
        create_joint(lua, host, kind, &first, &second)?;
    }
    Ok(())
}

/// `Model:MakeJoints`, `BasePart:MakeJoints` and the lowercase aliases.
fn make_joints(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    mode: JointCreationMode,
) -> mlua::Result<()> {
    if mode == JointCreationMode::None {
        return Ok(());
    }
    let parts = scope_parts(host, instance);
    create_surface_joints(lua, host, &parts, false)
}

/// Destroys the joints connected to the operation's parts.
///
/// With `crossing_only`, a joint is kept when both endpoints are listed,
/// which is the documented `Workspace:UnjoinFromOutsiders` rule.
fn destroy_joints(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    parts: &[Instance],
    crossing_only: bool,
) -> mlua::Result<()> {
    if parts.is_empty() {
        return Ok(());
    }
    let listed: HashSet<Ref> = parts.iter().map(Instance::referent).collect();
    let Some(world) = world_root_of(host, &parts[0]) else {
        return Ok(());
    };
    let mut doomed = Vec::new();
    for node in world.descendants() {
        if !is_joint_instance(host, &node) {
            continue;
        }
        let Some((first, second)) = joint_pair(&node) else {
            continue;
        };
        let first_listed = listed.contains(&first);
        let second_listed = listed.contains(&second);
        let remove = if crossing_only {
            first_listed != second_listed
        } else {
            first_listed || second_listed
        };
        if remove {
            doomed.push(node);
        }
    }
    for joint in doomed {
        joint.destroy().map_err(|error| {
            mlua::Error::RuntimeError(format!("could not break a joint: {error}"))
        })?;
    }
    flush(lua, host)?;
    Ok(())
}

/// `Model:BreakJoints`, `BasePart:BreakJoints` and the lowercase aliases.
fn break_joints(lua: &Lua, host: &Rc<RefCell<HostState>>, instance: &Instance) -> mlua::Result<()> {
    let parts = scope_parts(host, instance);
    destroy_joints(lua, host, &parts, false)
}

/// `Workspace:JoinToOutsiders(objects, mode)`.
fn join_listed_to_outsiders(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    parts: &[Instance],
    mode: JointCreationMode,
) -> mlua::Result<()> {
    if mode == JointCreationMode::None {
        return Ok(());
    }
    create_surface_joints(lua, host, parts, true)
}

/// `Workspace:UnjoinFromOutsiders(objects)`.
fn unjoin_listed_from_outsiders(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    parts: &[Instance],
) -> mlua::Result<()> {
    destroy_joints(lua, host, parts, true)
}

/// The numeric value of an enum item or non-negative number argument.
fn enum_value_of(value: &Value) -> Option<u32> {
    match value {
        Value::UserData(userdata) if userdata.is::<crate::enum_api::EnumItemData>() => userdata
            .borrow::<crate::enum_api::EnumItemData>()
            .ok()
            .map(|item| item.value),
        Value::Integer(value) => Some((*value).max(0) as u32),
        Value::Number(value) if value.is_finite() && *value >= 0.0 => Some(*value as u32),
        _ => None,
    }
}

/// A validated enumeration argument.
fn enum_argument(
    host: &Rc<RefCell<HostState>>,
    value: &Value,
    enumeration: &str,
    member: &str,
) -> mlua::Result<u32> {
    let number = match value {
        Value::UserData(userdata) if userdata.is::<crate::enum_api::EnumItemData>() => {
            let item = userdata.borrow::<crate::enum_api::EnumItemData>()?;
            if item.enum_name != enumeration {
                return Err(mlua::Error::RuntimeError(format!(
                    "{member} expects an Enum.{enumeration}, got Enum.{}",
                    item.enum_name
                )));
            }
            item.value
        }
        other => enum_value_of(other).ok_or_else(|| {
            mlua::Error::RuntimeError(format!("{member} expects an Enum.{enumeration}"))
        })?,
    };
    let known = host
        .borrow()
        .metadata
        .enum_items(enumeration)
        .is_some_and(|items| items.iter().any(|(_, item)| *item == number));
    if known {
        Ok(number)
    } else {
        Err(mlua::Error::RuntimeError(format!(
            "{member} received an unknown {enumeration} value {number}"
        )))
    }
}

/// The validated `Enum.JointCreationMode` argument; `All` is the default.
fn joint_creation_mode(value: Option<&Value>) -> mlua::Result<JointCreationMode> {
    let Some(value) = value else {
        return Ok(JointCreationMode::All);
    };
    if matches!(value, Value::Nil) {
        return Ok(JointCreationMode::All);
    }
    match enum_value_of(value) {
        Some(0) => Ok(JointCreationMode::All),
        Some(1) => Ok(JointCreationMode::Surface),
        Some(2) => Ok(JointCreationMode::None),
        Some(other) => Err(mlua::Error::RuntimeError(format!(
            "JoinToOutsiders received an unknown JointCreationMode value {other}"
        ))),
        None => Err(mlua::Error::RuntimeError(
            "JoinToOutsiders expects an Enum.JointCreationMode".to_owned(),
        )),
    }
}

/// A numeric argument.
fn number_argument(value: &Value, member: &str) -> mlua::Result<f32> {
    datatypes::number(value)
        .map_err(|error| mlua::Error::RuntimeError(format!("{member} expects a number: {error}")))
}

/// An array of instances as a typed argument.
fn instances_argument(
    host: &Rc<RefCell<HostState>>,
    value: &Value,
    member: &str,
) -> mlua::Result<Vec<Instance>> {
    let Value::Table(table) = value else {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} expects an instance array"
        )));
    };
    let mut instances = Vec::new();
    for entry in table.clone().sequence_values::<Value>() {
        let referent = world_api::instance_ref(&entry?, member)?;
        let Some(instance) = host.borrow().instance(referent) else {
            return Err(mlua::Error::RuntimeError(format!(
                "{member} expects instances that are in the tree"
            )));
        };
        instances.push(instance);
    }
    Ok(instances)
}

/// `BasePart:Resize(normalId, deltaAmount)`: grow or shrink one face.
fn resize_part(
    host: &Rc<RefCell<HostState>>,
    part: &Instance,
    normal: u32,
    delta: f32,
) -> mlua::Result<bool> {
    let (axis, sign) = match normal {
        0 => (0_usize, 1.0_f32),
        1 => (1, 1.0),
        2 => (2, 1.0),
        3 => (0, -1.0),
        4 => (1, -1.0),
        5 => (2, -1.0),
        other => {
            return Err(mlua::Error::RuntimeError(format!(
                "Resize received an unknown NormalId value {other}"
            )));
        }
    };
    if !delta.is_finite() {
        return Ok(false);
    }
    let cframe = part_cframe(host, part);
    let size = part_size(host, part);
    let mut components = [size.x, size.y, size.z];
    let grown = components[axis] + delta;
    if !grown.is_finite() || grown <= 0.0 {
        return Ok(false);
    }
    components[axis] = grown;
    let local_axis = match axis {
        0 => Vector3::new(1.0, 0.0, 0.0),
        1 => Vector3::new(0.0, 1.0, 0.0),
        _ => Vector3::new(0.0, 0.0, 1.0),
    };
    let normal_direction = cframe.vector_to_world_space(local_axis * sign);
    let moved = CFrame::from_position(cframe.position() + normal_direction * (delta * 0.5))
        * cframe.rotation();
    set_part_size(
        part,
        Vector3::new(components[0], components[1], components[2]),
    )?;
    set_part_cframe(part, moved)?;
    Ok(true)
}

/// `BasePart:GetClosestPointOnSurface(position)`.
///
/// The tight shape is the part's `Shape`: a ball is a sphere, a cylinder is
/// capped, and every other shape is treated as its oriented box, matching the
/// collision model. A position inside the shape is returned unchanged.
fn closest_point_on_surface(
    host: &Rc<RefCell<HostState>>,
    part: &Instance,
    position: Vector3,
) -> Vector3 {
    let cframe = part_cframe(host, part);
    let size = part_size(host, part);
    let local = cframe.point_to_object_space(position);
    let half = size * 0.5;
    let shape = match property(host, part, "Shape") {
        Some(Variant::Enum(value)) => value.0,
        _ => 1,
    };
    let clamped = match shape {
        0 => {
            // Ball: the tight sphere uses the smallest half-axis.
            let radius = half.x.abs().min(half.y.abs()).min(half.z.abs());
            let magnitude = local.magnitude();
            if magnitude <= radius || magnitude <= f32::EPSILON {
                return position;
            }
            local * (radius / magnitude)
        }
        2 => {
            // Cylinder: radius on X/Z, height on Y.
            let radius = half.x.abs().min(half.z.abs());
            let radial = Vector3::new(local.x, 0.0, local.z);
            let radial_length = radial.magnitude();
            let inside = radial_length <= radius && local.y.abs() <= half.y.abs();
            if inside {
                return position;
            }
            let radial = if radial_length > radius && radial_length > f32::EPSILON {
                radial * (radius / radial_length)
            } else {
                radial
            };
            let y = if local.y > half.y {
                half.y
            } else if local.y < -half.y {
                -half.y
            } else {
                local.y
            };
            Vector3::new(radial.x, y, radial.z)
        }
        _ => {
            let inside = local.x.abs() <= half.x.abs()
                && local.y.abs() <= half.y.abs()
                && local.z.abs() <= half.z.abs();
            if inside {
                return position;
            }
            Vector3::new(
                local.x.clamp(-half.x.abs(), half.x.abs()),
                local.y.clamp(-half.y.abs(), half.y.abs()),
                local.z.clamp(-half.z.abs(), half.z.abs()),
            )
        }
    };
    cframe.point_to_world_space(clamped)
}
