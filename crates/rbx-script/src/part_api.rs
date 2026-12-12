//! `BasePart` joint, surface, geometry and solid-modeling members, plus the
//! `MeshPart`, `PartOperation`, `Seat`, `VehicleSeat` and `SkateboardPlatform`
//! members those classes add.
//!
//! The legacy surface API (`MakeJoints`, `BreakJoints`, `GetJoints`,
//! `GetNoCollisionConstraints`) works on the instance tree: the joints it
//! creates are real `JointInstance` objects parented to `Part0`, so the
//! physics mirror turns them into rigid links on its next reconciliation.
//! Contact, inertia and mass read-backs go through the context's
//! [`crate::world::WorldQueries`] provider and raise
//! [`crate::WorldQueryError::NoProvider`] when the context has none.
//!
//! The solid-modeling operations cannot reach Roblox's server-side CSG
//! service. They return the documented local result shape: an unparented
//! `UnionOperation` or `IntersectOperation` with the calling part's appearance
//! and physical properties, the documented default name, and a bounding box
//! covering the inputs. No CSG geometry is synthesised; the operation part is
//! represented by that box, and the original parts stay intact.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, Table, Value};
use rbx_dom::Instance;
use rbx_math::{CFrame, Vector3};
use rbx_variant::{EnumValue, Ref, Variant};

use crate::datatypes;
use crate::enum_api::EnumItemData;
use crate::error::{IntoLuaResult, ScriptError};
use crate::host::{self, HostState, flush};
use crate::instance_api::{self, InstanceData};
use crate::signal_api::ConnectionData;
use crate::world::{CollisionSummary, WorldQueries, WorldQueryError};
use crate::world_api;

/// The members every `BasePart` answers here.
const BASE_METHODS: [&str; 18] = [
    "AngularAccelerationToTorque",
    "BindToCollisionSummaries",
    "BreakJoints",
    "breakJoints",
    "CanCollideWith",
    "GetClosestPointOnSurface",
    "GetJoints",
    "GetNoCollisionConstraints",
    "GetRenderCFrame",
    "IntersectAsync",
    "IsGrounded",
    "MakeJoints",
    "makeJoints",
    "Resize",
    "resize",
    "SubtractAsync",
    "TorqueToAngularAcceleration",
    "UnionAsync",
];

/// The `MeshPart` members answered here.
const MESH_METHODS: [&str; 2] = ["ApplyMesh", "GetSurfaceSlotsAsync"];

/// The surface property of each `Enum.NormalId`, in the enum's order.
const SURFACE_PROPERTIES: [&str; 6] = [
    "RightSurface",
    "TopSurface",
    "BackSurface",
    "LeftSurface",
    "BottomSurface",
    "FrontSurface",
];

/// The local outward normal of each `Enum.NormalId`, in the enum's order.
const FACE_NORMALS: [Vector3; 6] = [
    Vector3::new(1.0, 0.0, 0.0),
    Vector3::new(0.0, 1.0, 0.0),
    Vector3::new(0.0, 0.0, 1.0),
    Vector3::new(-1.0, 0.0, 0.0),
    Vector3::new(0.0, -1.0, 0.0),
    Vector3::new(0.0, 0.0, -1.0),
];

/// The two tangents of each face, in the enum's order.
const FACE_TANGENTS: [(usize, usize); 6] = [(1, 2), (0, 2), (0, 1), (1, 2), (0, 2), (0, 1)];

/// How far apart two faces may be and still count as touching, in studs.
const FACE_TOLERANCE: f32 = 1e-3;

/// The smallest size an operation part may report, matching the engine's
/// minimum part size.
const MIN_OPERATION_SIZE: f32 = 0.05;

/// The properties a solid-modeling operation copies from the calling part.
const CSG_COPIED_PROPERTIES: [&str; 9] = [
    "Color",
    "Material",
    "MaterialVariant",
    "Reflectance",
    "Transparency",
    "CanCollide",
    "Anchored",
    "CustomPhysicalProperties",
    "CastShadow",
];

/// The `MeshPart` properties `ApplyMesh` copies from its source.
const APPLY_MESH_PROPERTIES: [&str; 6] = [
    "MeshContent",
    "TextureContent",
    "RenderFidelity",
    "CollisionFidelity",
    "FluidFidelity",
    "MeshSize",
];

/// One face of a box in world space.
struct FaceFrame {
    /// Centre of the face.
    center: Vector3,
    /// Outward unit normal.
    normal: Vector3,
    /// First in-plane unit tangent.
    tangent0: Vector3,
    /// Second in-plane unit tangent.
    tangent1: Vector3,
    /// Half extent along `tangent0`.
    half0: f32,
    /// Half extent along `tangent1`.
    half1: f32,
}

/// Creates the member functions and stores them for member lookup.
pub(crate) fn install(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let mut methods: HashMap<&'static str, Function> = HashMap::new();

    methods.insert(
        "GetJoints",
        lua.create_function(|lua, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            let joints = connected_joints(&host, &instance);
            instances_value(lua, &host, joints)
        })?,
    );

    methods.insert(
        "GetNoCollisionConstraints",
        lua.create_function(|lua, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            let constraints = connected_no_collision_constraints(&host, &instance);
            instances_value(lua, &host, constraints)
        })?,
    );

    let make_joints = lua.create_function(|lua, (this, parts): (AnyUserData, Option<Table>)| {
        let (instance, host) = instance_self(&this)?;
        let candidates = match parts {
            Some(table) => Some(table_instances(&table, "MakeJoints")?),
            None => None,
        };
        make_joints(lua, &host, &instance, candidates.as_deref())
    })?;
    methods.insert("MakeJoints", make_joints.clone());
    methods.insert("makeJoints", make_joints);

    let break_joints = lua.create_function(|lua, this: AnyUserData| {
        let (instance, host) = instance_self(&this)?;
        break_joints(lua, &host, &instance)
    })?;
    methods.insert("BreakJoints", break_joints.clone());
    methods.insert("breakJoints", break_joints);

    methods.insert(
        "CanCollideWith",
        lua.create_function(|_, (this, other): (AnyUserData, AnyUserData)| {
            let (instance, host) = instance_self(&this)?;
            let (other, _) = instance_self(&other)?;
            if !other.is_a("BasePart") {
                return Err(mlua::Error::RuntimeError(
                    "CanCollideWith expects a BasePart".to_owned(),
                ));
            }
            let provider = require_provider(&host)?;
            provider
                .borrow_mut()
                .can_collide_with(instance.referent(), other.referent())
                .map_err(world_error)
        })?,
    );

    methods.insert(
        "GetClosestPointOnSurface",
        lua.create_function(|lua, (this, position): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            let position = world_api::vector(&position, "GetClosestPointOnSurface")?;
            let provider = require_provider(&host)?;
            let point = provider
                .borrow_mut()
                .closest_point_on_surface(instance.referent(), position)
                .ok_or_else(|| part_not_in_world(&instance))?;
            datatypes::create_userdata(lua, point)
        })?,
    );

    methods.insert(
        "GetRenderCFrame",
        lua.create_function(|lua, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            let cframe = part_cframe(&host, &instance);
            datatypes::create_userdata(lua, cframe)
        })?,
    );

    methods.insert(
        "IsGrounded",
        lua.create_function(|_, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            let provider = require_provider(&host)?;
            Ok(provider
                .borrow_mut()
                .assembly_anchored(instance.referent())
                .unwrap_or(false))
        })?,
    );

    methods.insert(
        "AngularAccelerationToTorque",
        lua.create_function(
            |lua, (this, acceleration, velocity): (AnyUserData, Value, Option<Value>)| {
                let (instance, host) = instance_self(&this)?;
                let acceleration = world_api::vector(&acceleration, "AngularAccelerationToTorque")?;
                let velocity = match velocity {
                    Some(value) => world_api::vector(&value, "AngularAccelerationToTorque")?,
                    None => Vector3::ZERO,
                };
                if !in_workspace(&host, &instance) {
                    return datatypes::create_userdata(
                        lua,
                        Vector3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY),
                    );
                }
                let provider = require_provider(&host)?;
                let referent = instance.referent();
                let (anchored, inertia) = {
                    let mut provider = provider.borrow_mut();
                    (
                        provider.assembly_anchored(referent),
                        provider.assembly_inertia(referent),
                    )
                };
                let Some(inertia) = inertia else {
                    return Err(part_not_in_world(&instance));
                };
                if anchored.unwrap_or(false) {
                    return datatypes::create_userdata(
                        lua,
                        Vector3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY),
                    );
                }
                let torque = inertia_mul(inertia, acceleration)
                    + velocity.cross(inertia_mul(inertia, velocity));
                datatypes::create_userdata(lua, torque)
            },
        )?,
    );

    methods.insert(
        "TorqueToAngularAcceleration",
        lua.create_function(
            |lua, (this, torque, velocity): (AnyUserData, Value, Option<Value>)| {
                let (instance, host) = instance_self(&this)?;
                let torque = world_api::vector(&torque, "TorqueToAngularAcceleration")?;
                let velocity = match velocity {
                    Some(value) => world_api::vector(&value, "TorqueToAngularAcceleration")?,
                    None => Vector3::ZERO,
                };
                if !in_workspace(&host, &instance) {
                    return datatypes::create_userdata(lua, Vector3::ZERO);
                }
                let provider = require_provider(&host)?;
                let referent = instance.referent();
                let (anchored, inertia) = {
                    let mut provider = provider.borrow_mut();
                    (
                        provider.assembly_anchored(referent),
                        provider.assembly_inertia(referent),
                    )
                };
                let Some(inertia) = inertia else {
                    return Err(part_not_in_world(&instance));
                };
                if anchored.unwrap_or(false) {
                    return datatypes::create_userdata(lua, Vector3::ZERO);
                }
                let Some(inverse) = inertia_inverse(inertia) else {
                    return datatypes::create_userdata(lua, Vector3::ZERO);
                };
                let angular = inertia_mul(
                    inverse,
                    torque - velocity.cross(inertia_mul(inertia, velocity)),
                );
                datatypes::create_userdata(lua, angular)
            },
        )?,
    );

    methods.insert(
        "BindToCollisionSummaries",
        lua.create_function(|lua, (this, callback): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            let callback = match callback {
                Value::Function(function) => function,
                other => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "BindToCollisionSummaries expects a function, got {}",
                        other.type_name()
                    )));
                }
            };
            if !in_workspace(&host, &instance) {
                return Err(mlua::Error::RuntimeError(format!(
                    "BindToCollisionSummaries requires {} to be a descendant of Workspace",
                    instance.get_full_name()
                )));
            }
            let id = {
                let mut state = host.borrow_mut();
                let id = state.next_connection;
                state.next_connection += 1;
                let script = state.current_script();
                state.collision_subscriptions.insert(
                    id,
                    host::CollisionSummarySubscription {
                        part: instance.referent(),
                        callback,
                        script,
                    },
                );
                id
            };
            Ok(Value::UserData(lua.create_userdata(ConnectionData {
                id,
                host: Rc::clone(&host),
            })?))
        })?,
    );

    methods.insert(
        "Resize",
        lua.create_function(|lua, (this, normal, amount): (AnyUserData, Value, Value)| {
            let (instance, host) = instance_self(&this)?;
            let normal = enum_number(&normal, "Resize")?;
            let amount = integer(&amount, "Resize")?;
            let resized = resize_part(&host, &instance, normal, amount)?;
            flush(lua, &host)?;
            Ok(resized)
        })?,
    );
    methods.insert(
        "resize",
        lua.create_function(|lua, (this, normal, amount): (AnyUserData, Value, Value)| {
            let (instance, host) = instance_self(&this)?;
            let normal = enum_number(&normal, "resize")?;
            let amount = integer(&amount, "resize")?;
            let resized = resize_part(&host, &instance, normal, amount)?;
            flush(lua, &host)?;
            Ok(resized)
        })?,
    );

    methods.insert(
        "UnionAsync",
        lua.create_function(
            |lua,
             (this, parts, collision, render): (
                AnyUserData,
                Value,
                Option<Value>,
                Option<Value>,
            )| {
                let (instance, host) = instance_self(&this)?;
                csg_operation(
                    lua,
                    &host,
                    &instance,
                    &parts,
                    collision,
                    render,
                    CsgKind::Union,
                )
            },
        )?,
    );
    methods.insert(
        "SubtractAsync",
        lua.create_function(
            |lua,
             (this, parts, collision, render): (
                AnyUserData,
                Value,
                Option<Value>,
                Option<Value>,
            )| {
                let (instance, host) = instance_self(&this)?;
                csg_operation(
                    lua,
                    &host,
                    &instance,
                    &parts,
                    collision,
                    render,
                    CsgKind::Subtract,
                )
            },
        )?,
    );
    methods.insert(
        "IntersectAsync",
        lua.create_function(
            |lua,
             (this, parts, collision, render): (
                AnyUserData,
                Value,
                Option<Value>,
                Option<Value>,
            )| {
                let (instance, host) = instance_self(&this)?;
                csg_operation(
                    lua,
                    &host,
                    &instance,
                    &parts,
                    collision,
                    render,
                    CsgKind::Intersect,
                )
            },
        )?,
    );

    methods.insert(
        "ApplyMesh",
        lua.create_function(|lua, (this, source): (AnyUserData, AnyUserData)| {
            let (instance, host) = instance_self(&this)?;
            let (source, _) = instance_self(&source)?;
            if !source.is_a("MeshPart") {
                return Err(mlua::Error::RuntimeError(
                    "ApplyMesh expects a MeshPart".to_owned(),
                ));
            }
            for name in APPLY_MESH_PROPERTIES {
                if let Some(value) = source.get_property(name) {
                    instance.load_property(name, value).lua()?;
                }
            }
            flush(lua, &host)?;
            Ok(())
        })?,
    );

    methods.insert(
        "GetSurfaceSlotsAsync",
        lua.create_function(|_, this: AnyUserData| -> mlua::Result<()> {
            let _ = instance_self(&this)?;
            Err(mlua::Error::RuntimeError(
                "MeshPart.GetSurfaceSlotsAsync is not available in this client".to_owned(),
            ))
        })?,
    );

    methods.insert(
        "SubstituteGeometry",
        lua.create_function(|lua, (this, source): (AnyUserData, AnyUserData)| {
            let (instance, host) = instance_self(&this)?;
            let (source, _) = instance_self(&source)?;
            if !source.is_a("PartOperation") {
                return Err(mlua::Error::RuntimeError(
                    "SubstituteGeometry expects a PartOperation".to_owned(),
                ));
            }
            // The client stores no CSG mesh data. The geometry an operation
            // carries is represented by its mesh bounds, so the substitution
            // copies those.
            if let Some(value) = source.get_property("MeshSize") {
                instance.load_property("MeshSize", value).lua()?;
            }
            flush(lua, &host)?;
            Ok(())
        })?,
    );

    methods.insert(
        "Sit",
        lua.create_function(|lua, (this, humanoid): (AnyUserData, AnyUserData)| {
            let (seat, host) = instance_self(&this)?;
            let (humanoid, _) = instance_self(&humanoid)?;
            if !humanoid.is_a("Humanoid") {
                return Err(mlua::Error::RuntimeError(
                    "Sit expects a Humanoid".to_owned(),
                ));
            }
            seat.load_property("Occupant", Variant::Ref(Some(humanoid.referent())))
                .lua()?;
            humanoid.load_property("Sit", Variant::Bool(true)).lua()?;
            humanoid
                .load_property("SeatPart", Variant::Ref(Some(seat.referent())))
                .lua()?;
            flush(lua, &host)?;
            Ok(())
        })?,
    );

    methods.insert(
        "ApplySpecificImpulse",
        lua.create_function(|lua, (this, impulse): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            let impulse = world_api::vector(&impulse, "ApplySpecificImpulse")?;
            let velocity = match instance.get_property("AssemblyLinearVelocity") {
                Some(Variant::Vector3(velocity)) => velocity,
                _ => Vector3::ZERO,
            };
            instance
                .load_property(
                    "AssemblyLinearVelocity",
                    Variant::Vector3(velocity + impulse),
                )
                .lua()?;
            flush(lua, &host)?;
            Ok(())
        })?,
    );

    let mut state = host.borrow_mut();
    for (name, function) in methods {
        state.functions.part_methods.insert(name, function);
    }
    Ok(())
}

/// The part member for `instance` and `key`, when the instance's class
/// exposes it.
pub(crate) fn member_function(
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    key: &str,
) -> Option<Function> {
    let allowed = if BASE_METHODS.contains(&key) {
        instance.is_a("BasePart")
    } else if MESH_METHODS.contains(&key) {
        instance.is_a("MeshPart")
    } else if key == "SubstituteGeometry" {
        instance.is_a("PartOperation")
    } else if key == "Sit" {
        instance.is_a("Seat") || instance.is_a("VehicleSeat")
    } else if key == "ApplySpecificImpulse" {
        instance.is_a("SkateboardPlatform")
    } else {
        return None;
    };
    if !allowed {
        return None;
    }
    host.borrow().functions.part_methods.get(key).cloned()
}

/// Fires every `BindToCollisionSummaries` subscription for one frame.
///
/// Called once per frame after the physics step and its touch dispatch. The
/// provider is queried before any callback runs, so a callback that writes to
/// the tree cannot observe a borrowed provider.
pub(crate) fn fire_collision_summaries(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    time: f64,
) -> Result<(), ScriptError> {
    let subscriptions: Vec<(u64, Ref, Function, Option<Ref>)> = {
        let state = host.borrow();
        state
            .collision_subscriptions
            .iter()
            .map(|(id, subscription)| {
                (
                    *id,
                    subscription.part,
                    subscription.callback.clone(),
                    subscription.script,
                )
            })
            .collect()
    };
    if subscriptions.is_empty() {
        return Ok(());
    }
    let Some(provider) = provider(host) else {
        return Ok(());
    };
    let mut reports: Vec<(Function, Option<Ref>, Vec<CollisionSummary>)> = Vec::new();
    for (id, referent, callback, script) in subscriptions {
        if !host.borrow().collision_subscriptions.contains_key(&id) {
            continue;
        }
        let summaries = provider.borrow_mut().collision_summaries(referent, time);
        if summaries.is_empty() {
            continue;
        }
        reports.push((callback, script, summaries));
    }
    for (callback, script, summaries) in reports {
        let table = lua.create_table()?;
        for (index, summary) in summaries.into_iter().enumerate() {
            table.raw_set(index + 1, summary_value(lua, host, &summary)?)?;
        }
        let thread = host::create_function_thread(
            lua,
            host,
            vec![Value::Function(callback)],
            1,
            script,
            false,
            None,
            Vec::new(),
        )?;
        host::resume_thread(
            lua,
            host,
            thread,
            mlua::MultiValue::from_vec(vec![Value::Table(table)]),
            None,
        )?;
    }
    Ok(())
}

/// Builds one summary table.
fn summary_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    summary: &CollisionSummary,
) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    table.set("Time", summary.time)?;
    // Take the borrow before creating userdata: `instance_value` caches the
    // userdata, and a live `borrow` would make that cache insert fail.
    let part0_instance = host.borrow().instance(summary.part0);
    let part0 = match part0_instance {
        Some(instance) => Some(instance_api::instance_value(lua, host, &instance)?),
        None => None,
    };
    let part1_instance = host.borrow().instance(summary.part1);
    let part1 = match part1_instance {
        Some(instance) => Some(instance_api::instance_value(lua, host, &instance)?),
        None => None,
    };
    table.set(
        "Part0",
        match part0 {
            Some(value) => Value::UserData(value),
            None => Value::Nil,
        },
    )?;
    table.set(
        "Part1",
        match part1 {
            Some(value) => Value::UserData(value),
            None => Value::Nil,
        },
    )?;
    table.set("Point", datatypes::create_userdata(lua, summary.point)?)?;
    table.set("Normal", datatypes::create_userdata(lua, summary.normal)?)?;
    table.set(
        "RelativeVelocity",
        datatypes::create_userdata(lua, summary.relative_velocity)?,
    )?;
    table.set("Area", f64::from(summary.area))?;
    Ok(table)
}

/// One kind of solid-modeling operation.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CsgKind {
    /// The union of the calling part and the inputs.
    Union,
    /// The calling part minus the inputs.
    Subtract,
    /// The intersection of the calling part and the inputs.
    Intersect,
}

/// The client-side result of a `BasePart` solid-modeling operation.
fn csg_operation(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    part: &Instance,
    parts: &Value,
    collision: Option<Value>,
    render: Option<Value>,
    kind: CsgKind,
) -> mlua::Result<Value> {
    let member = match kind {
        CsgKind::Union => "UnionAsync",
        CsgKind::Subtract => "SubtractAsync",
        CsgKind::Intersect => "IntersectAsync",
    };
    if !part.is_a("Part") {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} can only be called on a Part"
        )));
    }
    if !in_workspace(host, part) {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} requires {} to be a descendant of Workspace",
            part.get_full_name()
        )));
    }
    let inputs = table_instances_checked(parts, member)?;
    if inputs.is_empty() {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} expects a non-empty array of Parts"
        )));
    }
    for input in &inputs {
        if !input.is_a("Part")
            || input.is_a("MeshPart")
            || input.is_a("PartOperation")
            || input.is_a("Terrain")
        {
            return Err(mlua::Error::RuntimeError(format!(
                "{member} supports only Parts, not {}",
                input.class_name()
            )));
        }
        if !in_workspace(host, input) {
            return Err(mlua::Error::RuntimeError(format!(
                "{member} requires every input part to be a descendant of Workspace"
            )));
        }
    }
    let collision = match collision {
        Some(value) => enum_number(&value, member)?,
        None => 0,
    };
    let render = match render {
        Some(value) => enum_number(&value, member)?,
        None => 0,
    };

    let class = match kind {
        CsgKind::Intersect => "IntersectOperation",
        CsgKind::Union | CsgKind::Subtract => "UnionOperation",
    };
    let name = match kind {
        CsgKind::Intersect => "Intersect",
        CsgKind::Union | CsgKind::Subtract => "Union",
    };
    let dom = Rc::clone(&host.borrow().dom);
    let operation = dom.new_instance(class).lua()?;
    operation.set_name(name).lua()?;
    for property in CSG_COPIED_PROPERTIES {
        if let Some(value) = part.get_property(property) {
            operation.load_property(property, value).lua()?;
        }
    }
    let origin = part_cframe(host, part);
    operation
        .load_property("CFrame", Variant::CFrame(origin))
        .lua()?;
    let size = operation_bounds(host, part, &inputs, kind);
    operation
        .load_property("Size", Variant::Vector3(size))
        .lua()?;
    operation
        .load_property("MeshSize", Variant::Vector3(size))
        .lua()?;
    operation
        .load_property("CollisionFidelity", Variant::Enum(EnumValue(collision)))
        .lua()?;
    operation
        .load_property("RenderFidelity", Variant::Enum(EnumValue(render)))
        .lua()?;
    flush(lua, host)?;
    Ok(Value::UserData(instance_api::instance_value(
        lua, host, &operation,
    )?))
}

/// The local-space bounds of the operation's geometry, in the calling part's
/// frame.
fn operation_bounds(
    host: &Rc<RefCell<HostState>>,
    part: &Instance,
    inputs: &[Instance],
    kind: CsgKind,
) -> Vector3 {
    let origin = part_cframe(host, part);
    let local_aabb = |instance: &Instance| {
        let cframe = part_cframe(host, instance);
        let size = part_size(host, instance);
        let mut minimum = Vector3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY);
        let mut maximum = Vector3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
        for corner in box_corners(cframe, size) {
            let local = origin.point_to_object_space(corner);
            minimum = minimum.min(local);
            maximum = maximum.max(local);
        }
        (minimum, maximum)
    };
    let (mut minimum, mut maximum) = local_aabb(part);
    match kind {
        CsgKind::Union => {
            for input in inputs {
                let (input_minimum, input_maximum) = local_aabb(input);
                minimum = minimum.min(input_minimum);
                maximum = maximum.max(input_maximum);
            }
        }
        CsgKind::Intersect => {
            for input in inputs {
                let (input_minimum, input_maximum) = local_aabb(input);
                minimum = minimum.max(input_minimum);
                maximum = maximum.min(input_maximum);
            }
        }
        CsgKind::Subtract => {}
    }
    let extent = maximum - minimum;
    Vector3::new(
        extent.x.max(MIN_OPERATION_SIZE),
        extent.y.max(MIN_OPERATION_SIZE),
        extent.z.max(MIN_OPERATION_SIZE),
    )
}

/// The eight world-space corners of a part's box.
fn box_corners(cframe: CFrame, size: Vector3) -> [Vector3; 8] {
    let half = size * 0.5;
    let mut corners = [Vector3::ZERO; 8];
    let mut index = 0;
    for x in [-half.x, half.x] {
        for y in [-half.y, half.y] {
            for z in [-half.z, half.z] {
                corners[index] = cframe.point_to_world_space(Vector3::new(x, y, z));
                index += 1;
            }
        }
    }
    corners
}

/// Resizes one side of a part like the Studio resize tool.
///
/// `normal` is an `Enum.NormalId` value and `amount` a stud delta. The
/// opposite face stays fixed. Returns whether the size changed.
fn resize_part(
    host: &Rc<RefCell<HostState>>,
    part: &Instance,
    normal: u32,
    amount: i64,
) -> mlua::Result<bool> {
    if normal as usize >= FACE_NORMALS.len() {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid NormalId value {normal}"
        )));
    }
    let axis = (normal % 3) as usize;
    let sign = if normal < 3 { 1.0 } else { -1.0 };
    let cframe = part_cframe(host, part);
    let mut size = part_size(host, part);
    let delta = amount as f32;
    let components = [size.x, size.y, size.z];
    let changed = components[axis] + delta;
    if delta == 0.0 || changed < MIN_OPERATION_SIZE {
        return Ok(false);
    }
    match axis {
        0 => size.x = changed,
        1 => size.y = changed,
        _ => size.z = changed,
    }
    let normal = FACE_NORMALS[normal as usize];
    let world_offset = cframe.vector_to_world_space(normal) * (delta * 0.5 * sign);
    let moved = CFrame::from_position(cframe.position() + world_offset) * cframe.rotation();
    part.load_property("Size", Variant::Vector3(size)).lua()?;
    part.load_property("CFrame", Variant::CFrame(moved)).lua()?;
    Ok(true)
}

/// The `JointInstance` and `Constraint` objects connected to `part` and
/// active in its simulated container.
fn connected_joints(host: &Rc<RefCell<HostState>>, part: &Instance) -> Vec<Instance> {
    let Some(workspace) = workspace(host) else {
        return Vec::new();
    };
    let referent = part.referent();
    workspace
        .descendants()
        .into_iter()
        .filter(|descendant| joint_is_active(host, descendant, referent))
        .collect()
}

/// Whether `joint` connects `part` and is active.
fn joint_is_active(host: &Rc<RefCell<HostState>>, joint: &Instance, part: Ref) -> bool {
    if matches!(joint.get_property("Enabled"), Some(Variant::Bool(false))) {
        return false;
    }
    if joint.is_a("JointInstance") || joint.is_a("WeldConstraint") {
        let Some(first) = property_ref(joint, "Part0") else {
            return false;
        };
        let Some(second) = property_ref(joint, "Part1") else {
            return false;
        };
        if first != part && second != part {
            return false;
        }
        return instance_in_workspace(host, first) && instance_in_workspace(host, second);
    }
    if joint.is_a("Constraint") {
        let (Some(first), Some(second)) = (
            attachment_part(host, joint, "Attachment0"),
            attachment_part(host, joint, "Attachment1"),
        ) else {
            return false;
        };
        if first.referent() != part && second.referent() != part {
            return false;
        }
        return in_workspace(host, &first) && in_workspace(host, &second);
    }
    false
}

/// The `BasePart` an attachment property names, when the attachment has one.
fn attachment_part(
    host: &Rc<RefCell<HostState>>,
    constraint: &Instance,
    property: &str,
) -> Option<Instance> {
    let attachment = property_ref(constraint, property)?;
    let attachment = host.borrow().instance(attachment)?;
    if !attachment.is_a("Attachment") {
        return None;
    }
    let part = attachment.parent()?;
    part.is_a("BasePart").then_some(part)
}

/// The enabled `NoCollisionConstraint` objects registered for `part`.
fn connected_no_collision_constraints(
    host: &Rc<RefCell<HostState>>,
    part: &Instance,
) -> Vec<Instance> {
    let Some(workspace) = workspace(host) else {
        return Vec::new();
    };
    let referent = part.referent();
    workspace
        .descendants()
        .into_iter()
        .filter(|descendant| {
            if !descendant.is_a("NoCollisionConstraint") {
                return false;
            }
            if !matches!(
                descendant.get_property("Enabled"),
                None | Some(Variant::Bool(true))
            ) {
                return false;
            }
            let (Some(first), Some(second)) = (
                property_ref(descendant, "Part0"),
                property_ref(descendant, "Part1"),
            ) else {
                return false;
            };
            if first != referent && second != referent {
                return false;
            }
            instance_in_workspace(host, first) && instance_in_workspace(host, second)
        })
        .collect()
}

/// Creates surface joints between `part` and its touching neighbours.
fn make_joints(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    part: &Instance,
    candidates: Option<&[Instance]>,
) -> mlua::Result<()> {
    let Some(workspace) = workspace(host) else {
        return Ok(());
    };
    let candidates: Vec<Instance> = match candidates {
        Some(list) => list
            .iter()
            .filter(|item| item.is_a("BasePart"))
            .cloned()
            .collect(),
        None => workspace
            .descendants()
            .into_iter()
            .filter(|item| item.is_a("BasePart") && !item.is_a("Terrain"))
            .collect(),
    };
    let referent = part.referent();
    let mut connected: BTreeSet<Ref> = BTreeSet::new();
    for descendant in workspace.descendants() {
        if !descendant.is_a("JointInstance") {
            continue;
        }
        let (Some(first), Some(second)) = (
            property_ref(&descendant, "Part0"),
            property_ref(&descendant, "Part1"),
        ) else {
            continue;
        };
        if first == referent {
            connected.insert(second);
        } else if second == referent {
            connected.insert(first);
        }
    }
    let Some(faces) = part_faces(part, host) else {
        return Ok(());
    };
    let mut created = 0_usize;
    for candidate in candidates {
        if candidate.referent() == referent || connected.contains(&candidate.referent()) {
            continue;
        }
        let Some(other_faces) = part_faces(&candidate, host) else {
            continue;
        };
        for (index, face) in faces.iter().enumerate() {
            let surface = surface_type(host, part, index);
            for (other_index, other_face) in other_faces.iter().enumerate() {
                if !faces_touch(face, other_face) {
                    continue;
                }
                let other_surface = surface_type(host, &candidate, other_index);
                let Some(class) = joint_class(surface, other_surface) else {
                    continue;
                };
                let contact = face.center;
                let c0 =
                    CFrame::from_position(part_cframe(host, part).point_to_object_space(contact));
                let c1 = CFrame::from_position(
                    part_cframe(host, &candidate).point_to_object_space(contact),
                );
                create_joint(host, class, part, &candidate, c0, c1)?;
                created += 1;
                break;
            }
        }
    }
    if created > 0 {
        flush(lua, host)?;
    }
    Ok(())
}

/// Creates one `JointInstance` and parents it to `part0`.
fn create_joint(
    host: &Rc<RefCell<HostState>>,
    class: &str,
    part0: &Instance,
    part1: &Instance,
    c0: CFrame,
    c1: CFrame,
) -> mlua::Result<()> {
    let dom = Rc::clone(&host.borrow().dom);
    let joint = dom.new_instance(class).lua()?;
    joint.set_parent(Some(part0)).lua()?;
    joint
        .load_property("Part0", Variant::Ref(Some(part0.referent())))
        .lua()?;
    joint
        .load_property("Part1", Variant::Ref(Some(part1.referent())))
        .lua()?;
    joint.load_property("C0", Variant::CFrame(c0)).lua()?;
    joint.load_property("C1", Variant::CFrame(c1)).lua()?;
    Ok(())
}

/// Destroys every `JointInstance` connected to `part`.
fn break_joints(lua: &Lua, host: &Rc<RefCell<HostState>>, part: &Instance) -> mlua::Result<()> {
    let Some(workspace) = workspace(host) else {
        return Ok(());
    };
    let referent = part.referent();
    let mut broken = 0_usize;
    for descendant in workspace.descendants() {
        if !descendant.is_a("JointInstance") {
            continue;
        }
        let connected = matches!(property_ref(&descendant, "Part0"), Some(first) if first == referent)
            || matches!(property_ref(&descendant, "Part1"), Some(second) if second == referent);
        if connected {
            descendant.destroy().lua()?;
            broken += 1;
        }
    }
    if broken > 0 {
        flush(lua, host)?;
    }
    Ok(())
}

/// The six planar faces of a part's box in world space, in `Enum.NormalId`
/// order.
///
/// A `Part` shaped as a sphere, cylinder or capsule has no planar sides, so it
/// takes part in no surface joint.
fn part_faces(part: &Instance, host: &Rc<RefCell<HostState>>) -> Option<[FaceFrame; 6]> {
    if part.is_a("Part") {
        let shape = stored_or_default(host, part, "Shape");
        let curved = matches!(
            shape,
            Some(Variant::Enum(EnumValue(0)))
                | Some(Variant::Enum(EnumValue(2)))
                | Some(Variant::Enum(EnumValue(5)))
        );
        if curved {
            return None;
        }
    }
    let cframe = part_cframe(host, part);
    let size = part_size(host, part);
    let half = size * 0.5;
    let components = [half.x, half.y, half.z];
    Some(std::array::from_fn(|index| {
        let normal = FACE_NORMALS[index];
        let center = cframe.point_to_world_space(normal * 0.5 * size);
        let (first, second) = FACE_TANGENTS[index];
        let tangent0 = FACE_NORMALS[first];
        let tangent1 = FACE_NORMALS[second];
        FaceFrame {
            center,
            normal: cframe.vector_to_world_space(normal),
            tangent0: cframe.vector_to_world_space(tangent0),
            tangent1: cframe.vector_to_world_space(tangent1),
            half0: components[first],
            half1: components[second],
        }
    }))
}

/// Whether two face rectangles are coplanar and overlap.
fn faces_touch(first: &FaceFrame, second: &FaceFrame) -> bool {
    if first.normal.dot(second.normal) > -0.999 {
        return false;
    }
    let offset = second.center - first.center;
    if offset.dot(first.normal).abs() > FACE_TOLERANCE {
        return false;
    }
    if first.tangent0.dot(second.tangent0).abs() < 0.999
        || first.tangent1.dot(second.tangent1).abs() < 0.999
    {
        return false;
    }
    let overlap0 = first.half0 + second.half0 - offset.dot(first.tangent0).abs();
    let overlap1 = first.half1 + second.half1 - offset.dot(first.tangent1).abs();
    overlap0 > FACE_TOLERANCE && overlap1 > FACE_TOLERANCE
}

/// The joint class two matching surface types create, if any.
fn joint_class(first: u32, second: u32) -> Option<&'static str> {
    // Smooth surfaces never create joints; `SmoothNoOutlines` behaves the
    // same way.
    if matches!(first, 0 | 10) || matches!(second, 0 | 10) {
        return None;
    }
    if first == 1 || second == 1 {
        return Some("Glue");
    }
    if first == 2 || second == 2 {
        return Some("Weld");
    }
    let studs = |surface: u32| matches!(surface, 3..=5);
    if studs(first) && studs(second) {
        return Some("Snap");
    }
    let hinge = |surface: u32| matches!(surface, 6..=8);
    if hinge(first) && hinge(second) {
        return Some(if first == 8 || second == 8 {
            "RotateV"
        } else {
            "Rotate"
        });
    }
    None
}

/// A part's surface type for one `Enum.NormalId`.
fn surface_type(host: &Rc<RefCell<HostState>>, part: &Instance, face: usize) -> u32 {
    let name = SURFACE_PROPERTIES[face];
    let value = part.get_property(name).or_else(|| {
        let class = part.class_name();
        host.borrow().metadata.default_property(class, name)
    });
    match value {
        Some(Variant::Enum(EnumValue(value))) => value,
        _ => 0,
    }
}

/// The reference a joint property stores, when set.
fn property_ref(instance: &Instance, property: &str) -> Option<Ref> {
    match instance.get_property(property) {
        Some(Variant::Ref(Some(referent))) => Some(referent),
        _ => None,
    }
}

/// Whether the instance named by `referent` is a `BasePart` inside
/// `Workspace`.
fn instance_in_workspace(host: &Rc<RefCell<HostState>>, referent: Ref) -> bool {
    let instance = host.borrow().instance(referent);
    instance
        .as_ref()
        .is_some_and(|instance| in_workspace(host, instance))
}

/// Whether `instance` is a `BasePart` descendant of `Workspace`.
fn in_workspace(host: &Rc<RefCell<HostState>>, instance: &Instance) -> bool {
    if !instance.is_a("BasePart") {
        return false;
    }
    let Some(workspace) = workspace(host) else {
        return false;
    };
    instance.is_descendant_of(&workspace)
}

/// The `Workspace` service of this context.
fn workspace(host: &Rc<RefCell<HostState>>) -> Option<Instance> {
    let data_model = host.borrow().data_model.clone();
    data_model.get_service("Workspace").ok().flatten()
}

/// The world-query provider, when the context has one.
fn provider(host: &Rc<RefCell<HostState>>) -> Option<Rc<RefCell<dyn WorldQueries>>> {
    host.borrow().world.clone()
}

/// The world-query provider, or the typed no-provider error.
fn require_provider(host: &Rc<RefCell<HostState>>) -> mlua::Result<Rc<RefCell<dyn WorldQueries>>> {
    provider(host).ok_or_else(|| world_error(WorldQueryError::NoProvider))
}

/// The typed refusal for a part the provider does not know.
fn part_not_in_world(instance: &Instance) -> mlua::Error {
    world_error(WorldQueryError::InvalidArgument(format!(
        "{} is not in the physics world",
        instance.get_full_name()
    )))
}

/// Converts a world-query error into a script error.
fn world_error(error: WorldQueryError) -> mlua::Error {
    mlua::Error::from(ScriptError::WorldQuery(error))
}

/// A part's `CFrame`, falling back to the class default.
fn part_cframe(host: &Rc<RefCell<HostState>>, part: &Instance) -> CFrame {
    match stored_or_default(host, part, "CFrame") {
        Some(Variant::CFrame(cframe)) => cframe,
        _ => CFrame::IDENTITY,
    }
}

/// A part's `Size`, falling back to the class default.
fn part_size(host: &Rc<RefCell<HostState>>, part: &Instance) -> Vector3 {
    match stored_or_default(host, part, "Size") {
        Some(Variant::Vector3(size)) => size,
        _ => Vector3::ZERO,
    }
}

/// A stored property value, or the class declaration's default.
fn stored_or_default(
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    name: &str,
) -> Option<Variant> {
    instance.get_property(name).or_else(|| {
        let class = instance.class_name();
        host.borrow().metadata.default_property(class, name)
    })
}

/// Multiplies a row-major 3×3 tensor by a vector.
fn inertia_mul(tensor: [[f32; 3]; 3], vector: Vector3) -> Vector3 {
    let components = [vector.x, vector.y, vector.z];
    let mut result = [0.0_f32; 3];
    for (row, value) in result.iter_mut().enumerate() {
        *value = tensor[row][0] * components[0]
            + tensor[row][1] * components[1]
            + tensor[row][2] * components[2];
    }
    Vector3::new(result[0], result[1], result[2])
}

/// The inverse of a row-major 3×3 tensor, or `None` when it is singular.
fn inertia_inverse(tensor: [[f32; 3]; 3]) -> Option<[[f32; 3]; 3]> {
    let [[a, b, c], [d, e, f], [g, h, i]] = tensor;
    let cofactor = [
        [e * i - f * h, c * h - b * i, b * f - c * e],
        [f * g - d * i, a * i - c * g, c * d - a * f],
        [d * h - e * g, b * g - a * h, a * e - b * d],
    ];
    let determinant = a * cofactor[0][0] + b * cofactor[1][0] + c * cofactor[2][0];
    if determinant == 0.0 || !determinant.is_finite() {
        return None;
    }
    let scale = 1.0 / determinant;
    Some(std::array::from_fn(|row| {
        std::array::from_fn(|column| cofactor[row][column] * scale)
    }))
}

/// The numeric value of an `EnumItem` argument.
fn enum_number(value: &Value, member: &str) -> mlua::Result<u32> {
    match value {
        Value::UserData(userdata) if userdata.is::<EnumItemData>() => {
            Ok(userdata.borrow::<EnumItemData>()?.value)
        }
        Value::Integer(value) => Ok((*value).max(0) as u32),
        Value::Number(value) if value.is_finite() && *value >= 0.0 => Ok(*value as u32),
        other => Err(mlua::Error::RuntimeError(format!(
            "{member} expects an EnumItem, got {}",
            other.type_name()
        ))),
    }
}

/// An integer argument, truncating a float like Roblox does.
fn integer(value: &Value, member: &str) -> mlua::Result<i64> {
    match value {
        Value::Integer(value) => Ok(*value),
        Value::Number(value) if value.is_finite() => Ok(*value as i64),
        other => Err(mlua::Error::RuntimeError(format!(
            "{member} expects a number, got {}",
            other.type_name()
        ))),
    }
}

/// Reads an array argument as instances.
fn table_instances(table: &Table, member: &str) -> mlua::Result<Vec<Instance>> {
    let mut instances = Vec::new();
    for value in table.clone().sequence_values::<Value>() {
        let value = value?;
        instances.push(instance_argument(&value, member)?);
    }
    Ok(instances)
}

/// Reads an array argument of instances, requiring a table.
fn table_instances_checked(value: &Value, member: &str) -> mlua::Result<Vec<Instance>> {
    match value {
        Value::Table(table) => table_instances(table, member),
        other => Err(mlua::Error::RuntimeError(format!(
            "{member} expects an array of Parts, got {}",
            other.type_name()
        ))),
    }
}

/// One instance element of an array argument.
fn instance_argument(value: &Value, member: &str) -> mlua::Result<Instance> {
    match value {
        Value::UserData(userdata) if userdata.is::<InstanceData>() => {
            Ok(userdata.borrow::<InstanceData>()?.instance.clone())
        }
        other => Err(mlua::Error::RuntimeError(format!(
            "{member} expects an array of Instances, got {}",
            other.type_name()
        ))),
    }
}

/// Builds an array of instance userdata.
fn instances_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instances: Vec<Instance>,
) -> mlua::Result<Value> {
    let table: Table = lua.create_table()?;
    for (index, instance) in instances.iter().enumerate() {
        table.raw_set(
            index + 1,
            Value::UserData(instance_api::instance_value(lua, host, instance)?),
        )?;
    }
    Ok(Value::Table(table))
}

/// Borrows the `Instance` userdata of a method receiver.
fn instance_self(this: &AnyUserData) -> mlua::Result<(Instance, Rc<RefCell<HostState>>)> {
    let data = this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError("expected an Instance".to_owned()))?;
    Ok((data.instance.clone(), Rc::clone(&data.host)))
}
