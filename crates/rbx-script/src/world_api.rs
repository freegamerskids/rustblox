//! Host wiring for [`crate::world::WorldQueries`].
//!
//! This module exposes the `Workspace` world-query functions and the derived
//! `BasePart` physics members to Luau, converts their arguments into the
//! provider-facing query snapshots, and converts results back to instance and
//! datatype userdata. It owns no physics state: every operation is delegated
//! to the provider installed on the context.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, Table, Value};
use rbx_dom::Instance;
use rbx_math::{CFrame, Vector3};
use rbx_variant::{Ref, Variant};

use crate::datatypes;
use crate::datatypes::query::{OverlapParamsData, RaycastParamsData, RaycastResultData};
use crate::error::ScriptError;
use crate::host::{self, HostState, ScriptContextKind, flush};
use crate::instance_api;
use crate::world::{
    AssemblyVelocity, OverlapQuery, RaycastQuery, WorldQueries, WorldQueryError, WorldRaycastResult,
};

/// The `WorldRoot` query and collision-group functions.
const WORLD_METHODS: [&str; 29] = [
    "Raycast",
    "Blockcast",
    "Spherecast",
    "Shapecast",
    "GetPartsInPart",
    "GetPartBoundsInBox",
    "GetPartBoundsInRadius",
    "GetMass",
    "GetServerTimeNow",
    "FindPartOnRay",
    "FindPartOnRayWithIgnoreList",
    "FindPartOnRayWithWhitelist",
    "findPartOnRay",
    "FindPartsInRegion3",
    "FindPartsInRegion3WithIgnoreList",
    "FindPartsInRegion3WithWhiteList",
    "findPartsInRegion3",
    "IsRegion3Empty",
    "IsRegion3EmptyWithIgnoreList",
    "ArePartsTouchingOthers",
    "BulkMoveTo",
    "RegisterCollisionGroup",
    "UnregisterCollisionGroup",
    "RenameCollisionGroup",
    "GetRegisteredCollisionGroups",
    "GetMaxCollisionGroups",
    "IsCollisionGroupRegistered",
    "CollisionGroupsAreCollidable",
    "CollisionGroupSetCollidable",
];

/// The `Workspace`-only diagnostics and legacy joint members.
const WORKSPACE_METHODS: [&str; 3] = ["GetPhysicsThrottling", "GetRealPhysicsFPS", "PGSIsEnabled"];

/// The default `FindPartsInRegion3` result cap.
const REGION3_DEFAULT_MAX_PARTS: usize = 20;

/// The `Enum.BulkMoveMode` item that also raises the derived property
/// signals.
const BULK_MOVE_FIRE_ALL_EVENTS: u32 = 0;

/// The `BasePart` methods answered by the provider.
const BASE_METHODS: [&str; 4] = [
    "GetMass",
    "ApplyImpulse",
    "ApplyImpulseAtPosition",
    "ApplyAngularImpulse",
];

/// The derived `BasePart` properties the provider answers.
const DERIVED_PROPERTIES: [&str; 4] = [
    "AssemblyMass",
    "AssemblyCenterOfMass",
    "AssemblyRootPart",
    "Mass",
];

/// Creates the world-query functions and stores them for member lookup.
pub(crate) fn install(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let mut functions = Vec::with_capacity(WORLD_METHODS.len());
    functions.push((
        "Raycast",
        lua.create_function(
            |lua, (this, origin, direction, params): (AnyUserData, Value, Value, Option<Value>)| {
                let (instance, host) = instance_self(&this)?;
                require_world_root(&host, &instance, "Raycast")?;
                let origin = vector(&origin, "Raycast")?;
                let direction = vector(&direction, "Raycast")?;
                let params = raycast_params(params)?;
                let result = run_raycast(&host, |provider| {
                    provider.raycast(origin, direction, &params)
                })?;
                result_value(lua, &host, result)
            },
        )?,
    ));
    functions.push((
        "Blockcast",
        lua.create_function(
            |lua,
             (this, cframe, size, direction, params): (
                AnyUserData,
                Value,
                Value,
                Value,
                Option<Value>,
            )| {
                let (instance, host) = instance_self(&this)?;
                require_world_root(&host, &instance, "Blockcast")?;
                let cframe = cframe_value(&cframe, "Blockcast")?;
                let size = vector(&size, "Blockcast")?;
                let direction = vector(&direction, "Blockcast")?;
                let params = raycast_params(params)?;
                let result = run_raycast(&host, |provider| {
                    provider.blockcast(cframe, size, direction, &params)
                })?;
                result_value(lua, &host, result)
            },
        )?,
    ));
    functions.push((
        "Spherecast",
        lua.create_function(
            |lua,
             (this, position, radius, direction, params): (
                AnyUserData,
                Value,
                Value,
                Value,
                Option<Value>,
            )| {
                let (instance, host) = instance_self(&this)?;
                require_world_root(&host, &instance, "Spherecast")?;
                let position = vector(&position, "Spherecast")?;
                let radius = number(&radius, "Spherecast")?;
                let direction = vector(&direction, "Spherecast")?;
                let params = raycast_params(params)?;
                let result = run_raycast(&host, |provider| {
                    provider.spherecast(position, radius, direction, &params)
                })?;
                result_value(lua, &host, result)
            },
        )?,
    ));
    functions.push((
        "Shapecast",
        lua.create_function(
            |lua,
             (this, part, direction, params, cframe_override, size_override): (
                AnyUserData,
                Value,
                Value,
                Option<Value>,
                Option<Value>,
                Option<Value>,
            )| {
                let (instance, host) = instance_self(&this)?;
                require_world_root(&host, &instance, "Shapecast")?;
                let part = instance_ref(&part, "Shapecast")?;
                let direction = vector(&direction, "Shapecast")?;
                let params = raycast_params(params)?;
                let cframe_override = optional_cframe(cframe_override.as_ref())?;
                let size_override = optional_vector(size_override.as_ref(), "Shapecast")?;
                let result = run_raycast(&host, |provider| {
                    provider.shapecast(part, direction, &params, cframe_override, size_override)
                })?;
                result_value(lua, &host, result)
            },
        )?,
    ));
    functions.push((
        "GetPartsInPart",
        lua.create_function(
            |lua, (this, part, params): (AnyUserData, Value, Option<Value>)| {
                let (instance, host) = instance_self(&this)?;
                require_world_root(&host, &instance, "GetPartsInPart")?;
                let part = instance_ref(&part, "GetPartsInPart")?;
                let params = overlap_params(params)?;
                let parts = run_parts(&host, |provider| provider.parts_in_part(part, &params))?;
                parts_value(lua, &host, parts)
            },
        )?,
    ));
    functions.push((
        "GetPartBoundsInBox",
        lua.create_function(
            |lua, (this, cframe, size, params): (AnyUserData, Value, Value, Option<Value>)| {
                let (instance, host) = instance_self(&this)?;
                require_world_root(&host, &instance, "GetPartBoundsInBox")?;
                let cframe = cframe_value(&cframe, "GetPartBoundsInBox")?;
                let size = vector(&size, "GetPartBoundsInBox")?;
                let params = overlap_params(params)?;
                let parts = run_parts(&host, |provider| {
                    provider.part_bounds_in_box(cframe, size, &params)
                })?;
                parts_value(lua, &host, parts)
            },
        )?,
    ));
    functions.push((
        "GetPartBoundsInRadius",
        lua.create_function(
            |lua, (this, position, radius, params): (AnyUserData, Value, Value, Option<Value>)| {
                let (instance, host) = instance_self(&this)?;
                require_world_root(&host, &instance, "GetPartBoundsInRadius")?;
                let position = vector(&position, "GetPartBoundsInRadius")?;
                let radius = number(&radius, "GetPartBoundsInRadius")?;
                let params = overlap_params(params)?;
                let parts = run_parts(&host, |provider| {
                    provider.part_bounds_in_radius(position, radius, &params)
                })?;
                parts_value(lua, &host, parts)
            },
        )?,
    ));
    functions.push((
        "GetMass",
        lua.create_function(|_, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            let class = instance.class_name();
            let metadata = host.borrow().metadata.clone();
            if !host::is_a(metadata.as_ref(), class, "BasePart") {
                return Err(mlua::Error::RuntimeError(format!(
                    "GetMass is not a valid member of {class}"
                )));
            }
            let provider = provider(&host)?;
            let mass = provider
                .borrow_mut()
                .part_mass(instance.referent())
                .ok_or_else(|| {
                    WorldQueryError::InvalidArgument(format!(
                        "{} is not in the physics world",
                        instance.get_full_name()
                    ))
                })
                .map_err(|error| mlua::Error::from(ScriptError::WorldQuery(error)))?;
            Ok(mass)
        })?,
    ));
    functions.push((
        "ApplyImpulse",
        lua.create_function(|_, (this, impulse): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            require_base_part(&host, &instance, "ApplyImpulse")?;
            let impulse = vector(&impulse, "ApplyImpulse")?;
            let referent = instance.referent();
            apply_impulse(&host, &instance, "ApplyImpulse", |provider| {
                provider.apply_impulse(referent, impulse)
            })
        })?,
    ));
    functions.push((
        "ApplyImpulseAtPosition",
        lua.create_function(
            |_, (this, impulse, position): (AnyUserData, Value, Value)| {
                let (instance, host) = instance_self(&this)?;
                require_base_part(&host, &instance, "ApplyImpulseAtPosition")?;
                let impulse = vector(&impulse, "ApplyImpulseAtPosition")?;
                let position = vector(&position, "ApplyImpulseAtPosition")?;
                let referent = instance.referent();
                apply_impulse(&host, &instance, "ApplyImpulseAtPosition", |provider| {
                    provider.apply_impulse_at_position(referent, impulse, position)
                })
            },
        )?,
    ));
    functions.push((
        "ApplyAngularImpulse",
        lua.create_function(|_, (this, impulse): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            require_base_part(&host, &instance, "ApplyAngularImpulse")?;
            let impulse = vector(&impulse, "ApplyAngularImpulse")?;
            let referent = instance.referent();
            apply_impulse(&host, &instance, "ApplyAngularImpulse", |provider| {
                provider.apply_angular_impulse(referent, impulse)
            })
        })?,
    ));
    functions.push((
        "GetServerTimeNow",
        lua.create_function(|_, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_world_root(&host, &instance, "GetServerTimeNow")?;
            // The host has no wall clock; the deterministic simulated time is
            // the server clock scripts can compare against one another.
            Ok(host.borrow().sim_time)
        })?,
    ));
    // The deprecated raycast keeps its own argument order and returns the
    // hit, the contact point, the normal and the material; a miss reads as
    // `nil` and the ray's end point.
    let find_part_on_ray = lua.create_function(
        |lua,
         (this, ray, ignore_instance, _terrain_cells, ignore_water): (
            AnyUserData,
            Value,
            Option<Value>,
            Option<bool>,
            Option<bool>,
        )| {
            let (instance, host) = instance_self(&this)?;
            require_world_root(&host, &instance, "FindPartOnRay")?;
            let ray = ray_value(&ray, "FindPartOnRay")?;
            let exclude = optional_instance(ignore_instance.as_ref())?;
            let params = RaycastQuery {
                filter: crate::world::QueryFilter {
                    exclude,
                    ..crate::world::QueryFilter::default()
                },
                ignore_water: ignore_water.unwrap_or(false),
                ..RaycastQuery::default()
            };
            let result = run_raycast(&host, |provider| {
                provider.raycast(ray.origin, ray.direction, &params)
            })?;
            legacy_ray_value(lua, &host, ray, result)
        },
    )?;
    functions.push(("FindPartOnRay", find_part_on_ray.clone()));
    functions.push(("findPartOnRay", find_part_on_ray));
    functions.push((
        "FindPartOnRayWithIgnoreList",
        lua.create_function(
            |lua,
             (this, ray, ignore_list, _terrain_cells, ignore_water): (
                AnyUserData,
                Value,
                Value,
                Option<bool>,
                Option<bool>,
            )| {
                let (instance, host) = instance_self(&this)?;
                require_world_root(&host, &instance, "FindPartOnRayWithIgnoreList")?;
                let ray = ray_value(&ray, "FindPartOnRayWithIgnoreList")?;
                let exclude = instance_list(&ignore_list, "FindPartOnRayWithIgnoreList")?;
                let params = RaycastQuery {
                    filter: crate::world::QueryFilter {
                        exclude,
                        ..crate::world::QueryFilter::default()
                    },
                    ignore_water: ignore_water.unwrap_or(false),
                    ..RaycastQuery::default()
                };
                let result = run_raycast(&host, |provider| {
                    provider.raycast(ray.origin, ray.direction, &params)
                })?;
                legacy_ray_value(lua, &host, ray, result)
            },
        )?,
    ));
    functions.push(
        (
            "FindPartOnRayWithWhitelist",
            lua.create_function(
                |lua,
                 (this, ray, whitelist, ignore_water): (
                    AnyUserData,
                    Value,
                    Value,
                    Option<bool>,
                )| {
                    let (instance, host) = instance_self(&this)?;
                    require_world_root(&host, &instance, "FindPartOnRayWithWhitelist")?;
                    let ray = ray_value(&ray, "FindPartOnRayWithWhitelist")?;
                    let include = instance_list(&whitelist, "FindPartOnRayWithWhitelist")?;
                    let params = RaycastQuery {
                        filter: crate::world::QueryFilter {
                            include: Some(include),
                            ..crate::world::QueryFilter::default()
                        },
                        ignore_water: ignore_water.unwrap_or(false),
                        ..RaycastQuery::default()
                    };
                    let result = run_raycast(&host, |provider| {
                        provider.raycast(ray.origin, ray.direction, &params)
                    })?;
                    legacy_ray_value(lua, &host, ray, result)
                },
            )?,
        ),
    );

    // `docs/spec/physics.md` 3.11.7: the legacy Region3 queries are bounds
    // queries against an axis-aligned box with `OverlapParams` defaults. The
    // result order is the provider's stable part order.
    let find_parts_in_region3 = lua.create_function(
        |lua,
         (this, region, ignore_instance, max_parts): (
            AnyUserData,
            Value,
            Option<Value>,
            Option<Value>,
        )| {
            let (instance, host) = instance_self(&this)?;
            require_world_root(&host, &instance, "FindPartsInRegion3")?;
            let region = region_value(&region, "FindPartsInRegion3")?;
            let exclude = optional_instance(ignore_instance.as_ref())?;
            let max_parts = region_max_parts(max_parts.as_ref(), "FindPartsInRegion3")?;
            let parts = region_parts(&host, region, exclude, None, max_parts)?;
            parts_value(lua, &host, parts)
        },
    )?;
    functions.push(("FindPartsInRegion3", find_parts_in_region3.clone()));
    functions.push(("findPartsInRegion3", find_parts_in_region3));
    functions.push(
        (
            "FindPartsInRegion3WithIgnoreList",
            lua.create_function(
                |lua,
                 (this, region, ignore_list, max_parts): (
                    AnyUserData,
                    Value,
                    Value,
                    Option<Value>,
                )| {
                    let (instance, host) = instance_self(&this)?;
                    require_world_root(&host, &instance, "FindPartsInRegion3WithIgnoreList")?;
                    let region = region_value(&region, "FindPartsInRegion3WithIgnoreList")?;
                    let exclude = instance_list(&ignore_list, "FindPartsInRegion3WithIgnoreList")?;
                    let max_parts =
                        region_max_parts(max_parts.as_ref(), "FindPartsInRegion3WithIgnoreList")?;
                    let parts = region_parts(&host, region, exclude, None, max_parts)?;
                    parts_value(lua, &host, parts)
                },
            )?,
        ),
    );
    functions.push(
        (
            "FindPartsInRegion3WithWhiteList",
            lua.create_function(
                |lua,
                 (this, region, whitelist, max_parts): (
                    AnyUserData,
                    Value,
                    Value,
                    Option<Value>,
                )| {
                    let (instance, host) = instance_self(&this)?;
                    require_world_root(&host, &instance, "FindPartsInRegion3WithWhiteList")?;
                    let region = region_value(&region, "FindPartsInRegion3WithWhiteList")?;
                    let include = instance_list(&whitelist, "FindPartsInRegion3WithWhiteList")?;
                    let max_parts =
                        region_max_parts(max_parts.as_ref(), "FindPartsInRegion3WithWhiteList")?;
                    let parts = region_parts(&host, region, Vec::new(), Some(include), max_parts)?;
                    parts_value(lua, &host, parts)
                },
            )?,
        ),
    );
    functions.push((
        "IsRegion3Empty",
        lua.create_function(
            |_, (this, region, ignore_instance): (AnyUserData, Value, Option<Value>)| {
                let (instance, host) = instance_self(&this)?;
                require_world_root(&host, &instance, "IsRegion3Empty")?;
                let region = region_value(&region, "IsRegion3Empty")?;
                let exclude = optional_instance(ignore_instance.as_ref())?;
                let parts = region_parts(&host, region, exclude, None, 1)?;
                Ok(parts.is_empty())
            },
        )?,
    ));
    functions.push((
        "IsRegion3EmptyWithIgnoreList",
        lua.create_function(
            |_, (this, region, ignore_list): (AnyUserData, Value, Value)| {
                let (instance, host) = instance_self(&this)?;
                require_world_root(&host, &instance, "IsRegion3EmptyWithIgnoreList")?;
                let region = region_value(&region, "IsRegion3EmptyWithIgnoreList")?;
                let exclude = instance_list(&ignore_list, "IsRegion3EmptyWithIgnoreList")?;
                let parts = region_parts(&host, region, exclude, None, 1)?;
                Ok(parts.is_empty())
            },
        )?,
    ));
    functions.push((
        "ArePartsTouchingOthers",
        lua.create_function(
            |_, (this, part_list, _overlap_ignored): (AnyUserData, Value, Option<Value>)| {
                let (instance, host) = instance_self(&this)?;
                require_world_root(&host, &instance, "ArePartsTouchingOthers")?;
                let parts = instance_list(&part_list, "ArePartsTouchingOthers")?;
                let provider = provider(&host).map_err(mlua::Error::from)?;
                for referent in parts {
                    let touching = provider
                        .borrow_mut()
                        .touching_parts(referent)
                        .map_err(|error| mlua::Error::from(ScriptError::WorldQuery(error)))?;
                    if !touching.is_empty() {
                        return Ok(true);
                    }
                }
                Ok(false)
            },
        )?,
    ));
    functions.push((
        "BulkMoveTo",
        lua.create_function(
            |lua,
             (this, part_list, cframe_list, event_mode): (
                AnyUserData,
                Value,
                Value,
                Option<Value>,
            )| {
                let (instance, host) = instance_self(&this)?;
                require_world_root(&host, &instance, "BulkMoveTo")?;
                let parts = instance_list(&part_list, "BulkMoveTo")?;
                let cframes = cframes_from_value(&cframe_list, "BulkMoveTo")?;
                if parts.len() != cframes.len() {
                    return Err(mlua::Error::RuntimeError(format!(
                        "BulkMoveTo expects partList and cframeList to have the same length (got {} and {})",
                        parts.len(),
                        cframes.len()
                    )));
                }
                let mode = bulk_move_mode(event_mode.as_ref())?;
                let metadata = host.borrow().metadata.clone();
                let mut resolved = Vec::with_capacity(parts.len());
                for referent in parts {
                    let Some(part) = host.borrow().instance(referent) else {
                        return Err(mlua::Error::RuntimeError(
                            "BulkMoveTo expects BaseParts that are in the tree".to_owned(),
                        ));
                    };
                    if !host::is_a(metadata.as_ref(), part.class_name(), "BasePart") {
                        return Err(mlua::Error::RuntimeError(format!(
                            "BulkMoveTo expects BaseParts, got {}",
                            part.class_name()
                        )));
                    }
                    resolved.push(part);
                }
                for (part, cframe) in resolved.iter().zip(cframes) {
                    part.set_property("CFrame", Variant::CFrame(cframe))
                        .map_err(|error| {
                            mlua::Error::RuntimeError(format!(
                                "BulkMoveTo could not move {}: {error}",
                                part.get_full_name()
                            ))
                        })?;
                    if mode == BULK_MOVE_FIRE_ALL_EVENTS {
                        // `Enum.BulkMoveMode.FireAllEvents` also raises the
                        // derived property signals; the tree itself only
                        // records the `CFrame` write.
                        for property in ["Position", "Orientation", "Rotation"] {
                            crate::signal_api::fire_dom_signal(
                                lua,
                                &host,
                                part.get_property_changed_signal(property),
                                Vec::new(),
                            )
                            .map_err(mlua::Error::from)?;
                        }
                    }
                }
                flush(lua, &host)?;
                Ok(())
            },
        )?,
    ));

    // Collision groups are stored in the physics world's registry.
    functions.push((
        "RegisterCollisionGroup",
        lua.create_function(|_, (this, name): (AnyUserData, String)| {
            let (instance, host) = instance_self(&this)?;
            require_world_root(&host, &instance, "RegisterCollisionGroup")?;
            require_server_collision_groups(&host, "RegisterCollisionGroup")?;
            let provider = provider(&host).map_err(mlua::Error::from)?;
            provider
                .borrow_mut()
                .register_collision_group(&name)
                .map_err(world_error)
        })?,
    ));
    functions.push((
        "UnregisterCollisionGroup",
        lua.create_function(|_, (this, name): (AnyUserData, String)| {
            let (instance, host) = instance_self(&this)?;
            require_world_root(&host, &instance, "UnregisterCollisionGroup")?;
            require_server_collision_groups(&host, "UnregisterCollisionGroup")?;
            let provider = provider(&host).map_err(mlua::Error::from)?;
            provider
                .borrow_mut()
                .unregister_collision_group(&name)
                .map_err(world_error)
        })?,
    ));
    functions.push((
        "RenameCollisionGroup",
        lua.create_function(|_, (this, from, to): (AnyUserData, String, String)| {
            let (instance, host) = instance_self(&this)?;
            require_world_root(&host, &instance, "RenameCollisionGroup")?;
            require_server_collision_groups(&host, "RenameCollisionGroup")?;
            let provider = provider(&host).map_err(mlua::Error::from)?;
            provider
                .borrow_mut()
                .rename_collision_group(&from, &to)
                .map_err(world_error)
        })?,
    ));
    functions.push((
        "GetRegisteredCollisionGroups",
        lua.create_function(|lua, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_world_root(&host, &instance, "GetRegisteredCollisionGroups")?;
            let names = {
                let provider = provider(&host).map_err(mlua::Error::from)?;
                provider.borrow_mut().registered_collision_groups()
            };
            let table: Table = lua.create_table()?;
            for (index, name) in names.into_iter().enumerate() {
                table.raw_set(index + 1, lua.create_string(&name)?)?;
            }
            Ok(table)
        })?,
    ));
    functions.push((
        "GetMaxCollisionGroups",
        lua.create_function(|_, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_world_root(&host, &instance, "GetMaxCollisionGroups")?;
            let provider = provider(&host).map_err(mlua::Error::from)?;
            Ok(provider.borrow_mut().max_collision_groups() as i64)
        })?,
    ));
    functions.push((
        "IsCollisionGroupRegistered",
        lua.create_function(|_, (this, name): (AnyUserData, String)| {
            let (instance, host) = instance_self(&this)?;
            require_world_root(&host, &instance, "IsCollisionGroupRegistered")?;
            let provider = provider(&host).map_err(mlua::Error::from)?;
            Ok(provider.borrow_mut().is_collision_group_registered(&name))
        })?,
    ));
    functions.push((
        "CollisionGroupsAreCollidable",
        lua.create_function(|_, (this, first, second): (AnyUserData, String, String)| {
            let (instance, host) = instance_self(&this)?;
            require_world_root(&host, &instance, "CollisionGroupsAreCollidable")?;
            let provider = provider(&host).map_err(mlua::Error::from)?;
            Ok(provider
                .borrow_mut()
                .collision_groups_are_collidable(&first, &second))
        })?,
    ));
    functions.push((
        "CollisionGroupSetCollidable",
        lua.create_function(
            |_, (this, first, second, collidable): (AnyUserData, String, String, bool)| {
                let (instance, host) = instance_self(&this)?;
                require_world_root(&host, &instance, "CollisionGroupSetCollidable")?;
                require_server_collision_groups(&host, "CollisionGroupSetCollidable")?;
                let provider = provider(&host).map_err(mlua::Error::from)?;
                provider
                    .borrow_mut()
                    .set_collision_groups_collidable(&first, &second, collidable)
                    .map_err(world_error)
            },
        )?,
    ));

    // `Workspace` physics diagnostics: fixed local simulation reports a full
    // solver rate and no throttling (`docs/spec/physics.md` 3.6).
    functions.push((
        "GetPhysicsThrottling",
        lua.create_function(|_, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_workspace(&host, &instance, "GetPhysicsThrottling")?;
            Ok(100_i64)
        })?,
    ));
    functions.push((
        "GetRealPhysicsFPS",
        lua.create_function(|_, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_workspace(&host, &instance, "GetRealPhysicsFPS")?;
            Ok(240.0_f64)
        })?,
    ));
    functions.push((
        "PGSIsEnabled",
        lua.create_function(|_, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_workspace(&host, &instance, "PGSIsEnabled")?;
            Ok(true)
        })?,
    ));

    let mut state = host.borrow_mut();
    for (name, function) in functions {
        state.functions.world_methods.insert(name, function);
    }
    Ok(())
}

/// Runs one impulse method and mirrors the resulting assembly velocity back
/// into the tree, so reading the property immediately sees the new value.
fn apply_impulse(
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    member: &str,
    call: impl FnOnce(&mut dyn WorldQueries) -> Result<AssemblyVelocity, WorldQueryError>,
) -> mlua::Result<()> {
    let provider = provider(host).map_err(mlua::Error::from)?;
    let velocity = call(&mut *provider.borrow_mut())
        .map_err(|error| mlua::Error::from(ScriptError::WorldQuery(error)))?;
    for (property, value) in [
        ("AssemblyLinearVelocity", velocity.linear),
        ("AssemblyAngularVelocity", velocity.angular),
    ] {
        instance
            .set_property(property, Variant::Vector3(value))
            .map_err(|error| {
                mlua::Error::from(ScriptError::WorldQuery(WorldQueryError::Backend(format!(
                    "{member} could not write {property}: {error}"
                ))))
            })?;
    }
    Ok(())
}

/// The world method for `class` and `key`, when the class exposes it.
pub(crate) fn member_function(
    host: &Rc<RefCell<HostState>>,
    class: &str,
    key: &str,
) -> Option<Function> {
    let state = host.borrow();
    let function = state.functions.world_methods.get(key)?.clone();
    let metadata = state.metadata.clone();
    drop(state);
    let allowed = if BASE_METHODS.contains(&key) {
        host::is_a(metadata.as_ref(), class, "BasePart")
    } else if WORKSPACE_METHODS.contains(&key) {
        host::is_a(metadata.as_ref(), class, "Workspace")
    } else {
        WORLD_METHODS.contains(&key) && host::is_a(metadata.as_ref(), class, "WorldRoot")
    };
    allowed.then_some(function)
}

/// Whether `key` is a provider-backed read-only `BasePart` property.
pub(crate) fn is_derived_property(host: &Rc<RefCell<HostState>>, class: &str, key: &str) -> bool {
    let metadata = host.borrow().metadata.clone();
    host::is_a(metadata.as_ref(), class, "BasePart") && DERIVED_PROPERTIES.contains(&key)
}

/// Reads a derived `BasePart` physics property.
///
/// Returns `None` when the member is not one of the provider-backed
/// properties, so the ordinary property path can continue.
pub(crate) fn derived_property(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    class: &str,
    key: &str,
) -> Result<Option<Value>, ScriptError> {
    if !is_derived_property(host, class, key) {
        return Ok(None);
    }
    let referent = instance.referent();
    let provider = provider(host)?;
    // A part or Terrain instance outside the simulated world has no assembly.
    // Reading one of these declared read-only properties still succeeds: mass
    // values read zero, the centre of mass reads the zero vector and the root
    // part reads nil.
    let value = match key {
        "AssemblyMass" => Value::Number(f64::from(
            provider.borrow_mut().assembly_mass(referent).unwrap_or(0.0),
        )),
        "AssemblyCenterOfMass" => Value::UserData(datatypes::create_userdata(
            lua,
            provider
                .borrow_mut()
                .assembly_center_of_mass(referent)
                .unwrap_or_default(),
        )?),
        "AssemblyRootPart" => match provider.borrow_mut().assembly_root_part(referent) {
            Some(root) => match host.borrow().instance(root) {
                Some(root) => Value::UserData(instance_api::instance_value(lua, host, &root)?),
                None => Value::Nil,
            },
            None => Value::Nil,
        },
        "Mass" => Value::Number(f64::from(
            provider.borrow_mut().part_mass(referent).unwrap_or(0.0),
        )),
        _ => Value::Nil,
    };
    Ok(Some(value))
}

/// The provider installed on the context, or the typed missing-provider
/// error.
fn provider(host: &Rc<RefCell<HostState>>) -> Result<Rc<RefCell<dyn WorldQueries>>, ScriptError> {
    host.borrow()
        .world
        .clone()
        .ok_or(ScriptError::WorldQuery(WorldQueryError::NoProvider))
}

fn run_raycast(
    host: &Rc<RefCell<HostState>>,
    call: impl FnOnce(&mut dyn WorldQueries) -> Result<Option<WorldRaycastResult>, WorldQueryError>,
) -> Result<Option<WorldRaycastResult>, mlua::Error> {
    let provider = provider(host).map_err(mlua::Error::from)?;
    call(&mut *provider.borrow_mut())
        .map_err(|error| mlua::Error::from(ScriptError::WorldQuery(error)))
}

fn run_parts(
    host: &Rc<RefCell<HostState>>,
    call: impl FnOnce(&mut dyn WorldQueries) -> Result<Vec<Ref>, WorldQueryError>,
) -> Result<Vec<Ref>, mlua::Error> {
    let provider = provider(host).map_err(mlua::Error::from)?;
    call(&mut *provider.borrow_mut())
        .map_err(|error| mlua::Error::from(ScriptError::WorldQuery(error)))
}

fn result_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    result: Option<WorldRaycastResult>,
) -> mlua::Result<Value> {
    let Some(result) = result else {
        return Ok(Value::Nil);
    };
    let Some(instance) = host.borrow().instance(result.instance) else {
        return Ok(Value::Nil);
    };
    let object = instance_api::instance_value(lua, host, &instance)?;
    let data = RaycastResultData {
        instance: object,
        position: result.position,
        normal: result.normal,
        distance: result.distance,
        material: result.material,
    };
    Ok(Value::UserData(lua.create_userdata(data)?))
}

pub(crate) fn parts_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    parts: Vec<Ref>,
) -> mlua::Result<Value> {
    let table: Table = lua.create_table()?;
    for (index, referent) in parts.into_iter().enumerate() {
        let Some(instance) = host.borrow().instance(referent) else {
            continue;
        };
        table.raw_set(
            index + 1,
            Value::UserData(instance_api::instance_value(lua, host, &instance)?),
        )?;
    }
    Ok(Value::Table(table))
}

fn ray_value(value: &Value, member: &str) -> mlua::Result<rbx_math::Ray> {
    datatypes::userdata::<rbx_math::Ray>(value, "Ray")
        .map_err(|error| mlua::Error::RuntimeError(format!("{member} expects a Ray: {error}")))
}

fn instance_list(value: &Value, member: &str) -> mlua::Result<Vec<Ref>> {
    let Value::Table(table) = value else {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} expects an instance array, got {}",
            datatypes::describe(value)
        )));
    };
    let mut list = Vec::new();
    for entry in table.sequence_values::<Value>() {
        list.push(instance_ref(&entry?, member)?);
    }
    Ok(list)
}

fn legacy_ray_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    ray: rbx_math::Ray,
    result: Option<WorldRaycastResult>,
) -> mlua::Result<(Value, Value, Value, Value)> {
    let Some(result) = result else {
        // A miss reads as no part and the end point of the ray.
        let end = datatypes::create_userdata(lua, ray.origin + ray.direction)?;
        return Ok((Value::Nil, Value::UserData(end), Value::Nil, Value::Nil));
    };
    let Some(instance) = host.borrow().instance(result.instance) else {
        let end = datatypes::create_userdata(lua, ray.origin + ray.direction)?;
        return Ok((Value::Nil, Value::UserData(end), Value::Nil, Value::Nil));
    };
    let object = instance_api::instance_value(lua, host, &instance)?;
    let position = datatypes::create_userdata(lua, result.position)?;
    let normal = datatypes::create_userdata(lua, result.normal)?;
    let material = crate::datatypes::query::material_value(lua, result.material)?;
    Ok((
        Value::UserData(object),
        Value::UserData(position),
        Value::UserData(normal),
        material,
    ))
}

fn raycast_params(value: Option<Value>) -> mlua::Result<RaycastQuery> {
    match value {
        None | Some(Value::Nil) => Ok(RaycastQuery::default()),
        Some(Value::UserData(userdata)) if userdata.is::<RaycastParamsData>() => {
            Ok(userdata.borrow::<RaycastParamsData>()?.to_query())
        }
        Some(other) => Err(mlua::Error::RuntimeError(format!(
            "expected a RaycastParams, got {}",
            datatypes::describe(&other)
        ))),
    }
}

fn overlap_params(value: Option<Value>) -> mlua::Result<OverlapQuery> {
    match value {
        None | Some(Value::Nil) => Ok(OverlapQuery::default()),
        Some(Value::UserData(userdata)) if userdata.is::<OverlapParamsData>() => {
            Ok(userdata.borrow::<OverlapParamsData>()?.to_query())
        }
        Some(other) => Err(mlua::Error::RuntimeError(format!(
            "expected an OverlapParams, got {}",
            datatypes::describe(&other)
        ))),
    }
}

fn instance_self(this: &AnyUserData) -> mlua::Result<(Instance, Rc<RefCell<HostState>>)> {
    let data = this
        .borrow::<instance_api::InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError("expected an Instance".to_owned()))?;
    Ok((data.instance.clone(), Rc::clone(&data.host)))
}

pub(crate) fn instance_ref(value: &Value, member: &str) -> mlua::Result<Ref> {
    match value {
        Value::UserData(userdata) if userdata.is::<instance_api::InstanceData>() => {
            let data = userdata.borrow::<instance_api::InstanceData>()?;
            Ok(data.instance.referent())
        }
        other => Err(mlua::Error::RuntimeError(format!(
            "{member} expects an Instance, got {}",
            datatypes::describe(other)
        ))),
    }
}

fn require_base_part(
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    member: &str,
) -> mlua::Result<()> {
    let class = instance.class_name();
    let metadata = host.borrow().metadata.clone();
    if host::is_a(metadata.as_ref(), class, "BasePart") {
        Ok(())
    } else {
        Err(mlua::Error::RuntimeError(format!(
            "{member} is not a valid member of {class}"
        )))
    }
}

/// The `Workspace`-only member guard.
fn require_workspace(
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    member: &str,
) -> mlua::Result<()> {
    let class = instance.class_name();
    let metadata = host.borrow().metadata.clone();
    if host::is_a(metadata.as_ref(), class, "Workspace") {
        Ok(())
    } else {
        Err(mlua::Error::RuntimeError(format!(
            "{member} is not a valid member of {class}"
        )))
    }
}

/// The `Region3` behind a script value.
fn region_value(value: &Value, member: &str) -> mlua::Result<rbx_math::Region3> {
    let region = datatypes::userdata::<rbx_math::Region3>(value, "Region3").map_err(|error| {
        mlua::Error::RuntimeError(format!("{member} expects a Region3: {error}"))
    })?;
    for corner in [region.min, region.max] {
        if !corner.x.is_finite() || !corner.y.is_finite() || !corner.z.is_finite() {
            return Err(mlua::Error::RuntimeError(format!(
                "{member} expects a finite Region3"
            )));
        }
    }
    if region.min.x > region.max.x || region.min.y > region.max.y || region.min.z > region.max.z {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} expects a Region3 whose Min does not exceed its Max"
        )));
    }
    Ok(region)
}

/// The `maxParts` cap of a legacy Region3 query, defaulting to 20.
fn region_max_parts(value: Option<&Value>, member: &str) -> mlua::Result<usize> {
    match value {
        None | Some(Value::Nil) => Ok(REGION3_DEFAULT_MAX_PARTS),
        Some(Value::Integer(value)) => Ok((*value).max(0) as usize),
        Some(Value::Number(value)) if value.is_finite() => Ok((*value).max(0.0) as usize),
        Some(other) => Err(mlua::Error::RuntimeError(format!(
            "{member} expects maxParts to be a number, got {}",
            datatypes::describe(other)
        ))),
    }
}

/// Runs a Region3 bounds query through the provider.
fn region_parts(
    host: &Rc<RefCell<HostState>>,
    region: rbx_math::Region3,
    exclude: Vec<Ref>,
    include: Option<Vec<Ref>>,
    max_parts: usize,
) -> mlua::Result<Vec<Ref>> {
    if max_parts == 0 {
        // The legacy cap stops the search immediately.
        return Ok(Vec::new());
    }
    let size = region.max - region.min;
    let center = (region.min + region.max) * 0.5;
    let query = OverlapQuery {
        filter: crate::world::QueryFilter {
            include,
            exclude,
            ..crate::world::QueryFilter::default()
        },
        max_parts,
        tolerance: 0.0,
    };
    run_parts(host, |provider| {
        provider.part_bounds_in_box(CFrame::from_position(center), size, &query)
    })
}

/// The instance list of a `BulkMoveTo` cframe argument.
fn cframes_from_value(value: &Value, member: &str) -> mlua::Result<Vec<CFrame>> {
    let Value::Table(table) = value else {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} expects a CFrame array, got {}",
            datatypes::describe(value)
        )));
    };
    let mut list = Vec::new();
    for entry in table.sequence_values::<Value>() {
        list.push(cframe_value(&entry?, member)?);
    }
    Ok(list)
}

/// Converts a provider failure into the script error a caller observes.
fn world_error(error: WorldQueryError) -> mlua::Error {
    mlua::Error::from(ScriptError::WorldQuery(error))
}

/// The validated `Enum.BulkMoveMode` value; `FireAllEvents` is the default.
fn bulk_move_mode(value: Option<&Value>) -> mlua::Result<u32> {
    let Some(value) = value else {
        return Ok(BULK_MOVE_FIRE_ALL_EVENTS);
    };
    if matches!(value, Value::Nil) {
        return Ok(BULK_MOVE_FIRE_ALL_EVENTS);
    }
    let number = enum_number_value(value).ok_or_else(|| {
        mlua::Error::RuntimeError("BulkMoveTo expects an Enum.BulkMoveMode".to_owned())
    })?;
    if number <= 1 {
        Ok(number)
    } else {
        Err(mlua::Error::RuntimeError(format!(
            "BulkMoveTo received an unknown BulkMoveMode value {number}"
        )))
    }
}

/// The numeric value of an enum item or non-negative number argument.
fn enum_number_value(value: &Value) -> Option<u32> {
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

/// The referents of an optional instance argument.
fn optional_instance(value: Option<&Value>) -> mlua::Result<Vec<Ref>> {
    match value {
        None | Some(Value::Nil) => Ok(Vec::new()),
        Some(value) => Ok(vec![instance_ref(value, "query filter")?]),
    }
}

/// Rejects a collision-group mutation from a client or plugin caller.
///
/// The registry documents its mutators as server-only; reads stay available
/// everywhere.
fn require_server_collision_groups(
    host: &Rc<RefCell<HostState>>,
    member: &str,
) -> mlua::Result<()> {
    if host.borrow().kind == ScriptContextKind::Server {
        Ok(())
    } else {
        Err(mlua::Error::RuntimeError(format!(
            "{member} can only be called from the server"
        )))
    }
}

fn require_world_root(
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    member: &str,
) -> mlua::Result<()> {
    let class = instance.class_name();
    let metadata = host.borrow().metadata.clone();
    if host::is_a(metadata.as_ref(), class, "WorldRoot") {
        Ok(())
    } else {
        Err(mlua::Error::RuntimeError(format!(
            "{member} is not a valid member of {class}"
        )))
    }
}

pub(crate) fn vector(value: &Value, member: &str) -> mlua::Result<Vector3> {
    datatypes::userdata::<Vector3>(value, "Vector3")
        .map_err(|error| mlua::Error::RuntimeError(format!("{member} expects a Vector3: {error}")))
}

fn optional_vector(value: Option<&Value>, member: &str) -> mlua::Result<Option<Vector3>> {
    match value {
        None | Some(Value::Nil) => Ok(None),
        Some(value) => vector(value, member).map(Some),
    }
}

pub(crate) fn cframe_value(value: &Value, member: &str) -> mlua::Result<CFrame> {
    datatypes::userdata::<CFrame>(value, "CFrame")
        .map_err(|error| mlua::Error::RuntimeError(format!("{member} expects a CFrame: {error}")))
}

fn optional_cframe(value: Option<&Value>) -> mlua::Result<Option<CFrame>> {
    match value {
        None | Some(Value::Nil) => Ok(None),
        Some(value) => cframe_value(value, "Shapecast").map(Some),
    }
}

fn number(value: &Value, member: &str) -> mlua::Result<f32> {
    datatypes::number(value)
        .map_err(|error| mlua::Error::RuntimeError(format!("{member} expects a number: {error}")))
}
