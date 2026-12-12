//! Host wiring for [`crate::terrain::TerrainProvider`].
//!
//! This module exposes the `Terrain` instance methods, the `TerrainRegion`
//! datatype and the two host-owned read-only properties `MaxExtents` and
//! `IsSmooth`. It owns the Luau 3-D array layout and every argument check that
//! does not need the voxel grid; the provider owns the grid math.

use std::cell::RefCell;
use std::rc::Rc;

use crate::datatypes;
use crate::enum_api::EnumItemData;
use crate::error::ScriptError;
use crate::host::HostState;
use crate::instance_api;
use crate::terrain::{
    TerrainApiError, TerrainChannel, TerrainChannelRead, TerrainChannelWrite, TerrainVoxels,
};
use mlua::{AnyUserData, Function, Lua, MultiValue, Table, Value};
use rbx_dom::Instance;
use rbx_math::{CFrame, Color3, Region3, Region3int16, Vector3, Vector3int16};
use rbx_variant::Variant;

/// The methods this module answers on a `Terrain` instance.
pub(crate) const TERRAIN_METHODS: [&str; 36] = [
    "AutowedgeCell",
    "AutowedgeCells",
    "ClearVoxelsAsync_beta",
    "GetCell",
    "GetMaterialSlot",
    "GetWaterCell",
    "IterateVoxelsAsync_beta",
    "ModifyVoxelsAsync_beta",
    "ReadVoxelsAsync_beta",
    "ResetMaterialSlot",
    "SetCell",
    "SetCells",
    "SetMaterialSlot",
    "SetWaterCell",
    "WriteVoxelsAsync_beta",
    "FillBlock",
    "FillBall",
    "FillCylinder",
    "FillWedge",
    "FillRegion",
    "Clear",
    "CountCells",
    "ReplaceMaterial",
    "ReadVoxels",
    "WriteVoxels",
    "ReadVoxelChannels",
    "WriteVoxelChannels",
    "CopyRegion",
    "PasteRegion",
    "CellCenterToWorld",
    "CellCornerToWorld",
    "WorldToCell",
    "WorldToCellPreferSolid",
    "WorldToCellPreferEmpty",
    "GetMaterialColor",
    "SetMaterialColor",
];

/// Creates the terrain methods and stores them for member lookup.
pub(crate) fn install(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let mut functions: Vec<(&'static str, Function)> = Vec::new();

    functions.push((
        "FillBlock",
        lua.create_function(
            |_, (this, cframe, size, material): (AnyUserData, Value, Value, Value)| {
                let (instance, host) = instance_self(&this)?;
                require_terrain(&instance, "FillBlock")?;
                let cframe = cframe_value(&cframe, "FillBlock")?;
                let size = vector(&size, "FillBlock")?;
                let material = material_number(&host, &material, "FillBlock")?;
                run(&host, |provider| {
                    provider.fill_block(cframe, size, material)
                })
            },
        )?,
    ));
    functions.push((
        "FillBall",
        lua.create_function(
            |_, (this, center, radius, material): (AnyUserData, Value, Value, Value)| {
                let (instance, host) = instance_self(&this)?;
                require_terrain(&instance, "FillBall")?;
                let center = vector(&center, "FillBall")?;
                let radius = number(&radius, "FillBall")?;
                let material = material_number(&host, &material, "FillBall")?;
                run(&host, |provider| {
                    provider.fill_ball(center, radius, material)
                })
            },
        )?,
    ));
    functions.push((
        "FillCylinder",
        lua.create_function(
            |_,
             (this, cframe, height, radius, material): (
                AnyUserData,
                Value,
                Value,
                Value,
                Value,
            )| {
                let (instance, host) = instance_self(&this)?;
                require_terrain(&instance, "FillCylinder")?;
                let cframe = cframe_value(&cframe, "FillCylinder")?;
                let height = number(&height, "FillCylinder")?;
                let radius = number(&radius, "FillCylinder")?;
                let material = material_number(&host, &material, "FillCylinder")?;
                run(&host, |provider| {
                    provider.fill_cylinder(cframe, height, radius, material)
                })
            },
        )?,
    ));
    functions.push((
        "FillWedge",
        lua.create_function(
            |_, (this, cframe, size, material): (AnyUserData, Value, Value, Value)| {
                let (instance, host) = instance_self(&this)?;
                require_terrain(&instance, "FillWedge")?;
                let cframe = cframe_value(&cframe, "FillWedge")?;
                let size = vector(&size, "FillWedge")?;
                let material = material_number(&host, &material, "FillWedge")?;
                run(&host, |provider| {
                    provider.fill_wedge(cframe, size, material)
                })
            },
        )?,
    ));
    functions.push((
        "FillRegion",
        lua.create_function(
            |_, (this, region, resolution, material): (AnyUserData, Value, Value, Value)| {
                let (instance, host) = instance_self(&this)?;
                require_terrain(&instance, "FillRegion")?;
                let region = region_value(&region, "FillRegion")?;
                let resolution = number(&resolution, "FillRegion")?;
                let material = material_number(&host, &material, "FillRegion")?;
                run(&host, |provider| {
                    provider.fill_region(region, resolution, material)
                })
            },
        )?,
    ));
    functions.push((
        "Clear",
        lua.create_function(|_, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_terrain(&instance, "Clear")?;
            run(&host, |provider| provider.clear())
        })?,
    ));
    functions.push((
        "CountCells",
        lua.create_function(|_, this: AnyUserData| {
            let (instance, host) = instance_self(&this)?;
            require_terrain(&instance, "CountCells")?;
            let provider = provider(&host)?;
            let count = provider.borrow_mut().count_cells();
            Ok(count)
        })?,
    ));
    functions.push((
        "ReplaceMaterial",
        lua.create_function(
            |_,
             (this, region, resolution, source, target): (
                AnyUserData,
                Value,
                Value,
                Value,
                Value,
            )| {
                let (instance, host) = instance_self(&this)?;
                require_terrain(&instance, "ReplaceMaterial")?;
                let region = region_value(&region, "ReplaceMaterial")?;
                let resolution = number(&resolution, "ReplaceMaterial")?;
                let source = material_number(&host, &source, "ReplaceMaterial")?;
                let target = material_number(&host, &target, "ReplaceMaterial")?;
                run(&host, |provider| {
                    provider.replace_material(region, resolution, source, target)
                })
            },
        )?,
    ));
    functions.push((
        "ReadVoxels",
        lua.create_function(
            |lua, (this, region, resolution): (AnyUserData, Value, Value)| {
                let (instance, host) = instance_self(&this)?;
                require_terrain(&instance, "ReadVoxels")?;
                let region = region_value(&region, "ReadVoxels")?;
                let resolution = number(&resolution, "ReadVoxels")?;
                let voxels = run(&host, |provider| provider.read_voxels(region, resolution))?;
                let (materials, occupancies) = voxel_tables(lua, &host, &voxels)?;
                Ok((materials, occupancies))
            },
        )?,
    ));
    functions.push((
        "WriteVoxels",
        lua.create_function(
            |_,
             (this, region, resolution, materials, occupancies): (
                AnyUserData,
                Value,
                Value,
                Value,
                Value,
            )| {
                let (instance, host) = instance_self(&this)?;
                require_terrain(&instance, "WriteVoxels")?;
                let region = region_value(&region, "WriteVoxels")?;
                let resolution = number(&resolution, "WriteVoxels")?;
                let size = cell_size(region, resolution, "WriteVoxels")?;
                let materials = read_material_cube(&host, &materials, size, "WriteVoxels")?;
                let occupancies = read_number_cube(&occupancies, size, "WriteVoxels")?;
                run(&host, |provider| {
                    provider.write_voxels(region, resolution, &materials, &occupancies)
                })
            },
        )?,
    ));
    functions.push((
        "ReadVoxelChannels",
        lua.create_function(
            |lua, (this, region, resolution, channels): (AnyUserData, Value, Value, Value)| {
                let (instance, host) = instance_self(&this)?;
                require_terrain(&instance, "ReadVoxelChannels")?;
                let region = region_value(&region, "ReadVoxelChannels")?;
                let resolution = number(&resolution, "ReadVoxelChannels")?;
                let channels = read_channel_names(&channels, "ReadVoxelChannels")?;
                let read = run(&host, |provider| {
                    provider.read_voxel_channels(region, resolution, &channels)
                })?;
                channel_read_table(lua, &host, &read)
            },
        )?,
    ));
    functions.push((
        "WriteVoxelChannels",
        lua.create_function(
            |_, (this, region, resolution, channels): (AnyUserData, Value, Value, Value)| {
                let (instance, host) = instance_self(&this)?;
                require_terrain(&instance, "WriteVoxelChannels")?;
                let region = region_value(&region, "WriteVoxelChannels")?;
                let resolution = number(&resolution, "WriteVoxelChannels")?;
                let size = cell_size(region, resolution, "WriteVoxelChannels")?;
                let channels = read_channel_write(&host, &channels, size, "WriteVoxelChannels")?;
                run(&host, |provider| {
                    provider.write_voxel_channels(region, resolution, &channels)
                })
            },
        )?,
    ));
    functions.push((
        "CopyRegion",
        lua.create_function(|lua, (this, region): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            require_terrain(&instance, "CopyRegion")?;
            let region = region_int16_value(&region, "CopyRegion")?;
            let snapshot = run(&host, |provider| provider.copy_region(region))?;
            datatypes::terrain_region::region_value(lua, &snapshot)
        })?,
    ));
    functions.push((
        "PasteRegion",
        lua.create_function(
            |_, (this, region, corner, paste_empty): (AnyUserData, Value, Value, Option<bool>)| {
                let (instance, host) = instance_self(&this)?;
                require_terrain(&instance, "PasteRegion")?;
                let region = datatypes::terrain_region::region_data(&region, "PasteRegion")?;
                let corner = vector_int16_value(&corner, "PasteRegion")?;
                run(&host, |provider| {
                    provider.paste_region(&region, corner, paste_empty.unwrap_or(false))
                })
            },
        )?,
    ));
    functions.push((
        "CellCenterToWorld",
        lua.create_function(|lua, (this, x, y, z): (AnyUserData, f32, f32, f32)| {
            let (instance, host) = instance_self(&this)?;
            require_terrain(&instance, "CellCenterToWorld")?;
            let cell = cell_argument(x, y, z, "CellCenterToWorld")?;
            let world = {
                let provider = provider(&host)?;
                provider.borrow_mut().cell_center_to_world(cell)
            };
            Ok(Value::UserData(datatypes::create_userdata(lua, world)?))
        })?,
    ));
    functions.push((
        "CellCornerToWorld",
        lua.create_function(|lua, (this, x, y, z): (AnyUserData, f32, f32, f32)| {
            let (instance, host) = instance_self(&this)?;
            require_terrain(&instance, "CellCornerToWorld")?;
            let cell = cell_argument(x, y, z, "CellCornerToWorld")?;
            let world = {
                let provider = provider(&host)?;
                provider.borrow_mut().cell_corner_to_world(cell)
            };
            Ok(Value::UserData(datatypes::create_userdata(lua, world)?))
        })?,
    ));
    functions.push((
        "WorldToCell",
        lua.create_function(|lua, (this, position): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            require_terrain(&instance, "WorldToCell")?;
            let position = vector(&position, "WorldToCell")?;
            finite_vector(position, "WorldToCell")?;
            let cell = {
                let provider = provider(&host)?;
                provider.borrow_mut().world_to_cell(position)
            };
            Ok(Value::UserData(datatypes::create_userdata(lua, cell)?))
        })?,
    ));
    functions.push((
        "WorldToCellPreferSolid",
        lua.create_function(|lua, (this, position): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            require_terrain(&instance, "WorldToCellPreferSolid")?;
            let position = vector(&position, "WorldToCellPreferSolid")?;
            finite_vector(position, "WorldToCellPreferSolid")?;
            let cell = {
                let provider = provider(&host)?;
                provider.borrow_mut().world_to_cell_prefer_solid(position)
            };
            Ok(Value::UserData(datatypes::create_userdata(lua, cell)?))
        })?,
    ));
    functions.push((
        "WorldToCellPreferEmpty",
        lua.create_function(|lua, (this, position): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            require_terrain(&instance, "WorldToCellPreferEmpty")?;
            let position = vector(&position, "WorldToCellPreferEmpty")?;
            finite_vector(position, "WorldToCellPreferEmpty")?;
            let cell = {
                let provider = provider(&host)?;
                provider.borrow_mut().world_to_cell_prefer_empty(position)
            };
            Ok(Value::UserData(datatypes::create_userdata(lua, cell)?))
        })?,
    ));
    functions.push((
        "GetMaterialColor",
        lua.create_function(|lua, (this, material): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            require_terrain(&instance, "GetMaterialColor")?;
            let material = material_number(&host, &material, "GetMaterialColor")?;
            let color = run(&host, |provider| provider.get_material_color(material))?;
            Ok(Value::UserData(datatypes::create_userdata(lua, color)?))
        })?,
    ));
    functions.push((
        "SetMaterialColor",
        lua.create_function(|_, (this, material, color): (AnyUserData, Value, Value)| {
            let (instance, host) = instance_self(&this)?;
            require_terrain(&instance, "SetMaterialColor")?;
            let material = material_number(&host, &material, "SetMaterialColor")?;
            let color = color_value(&color, "SetMaterialColor")?;
            run(&host, |provider| {
                provider.set_material_color(material, color)
            })
        })?,
    ));

    // Deprecated legacy cell members. Each mirrors the documented legacy
    // behaviour of `docs/spec/terrain.md` 3.5.10 on the smooth grid.
    functions.push((
        "GetCell",
        lua.create_function(|lua, (this, x, y, z): (AnyUserData, Value, Value, Value)| {
            let (instance, host) = instance_self(&this)?;
            require_terrain(&instance, "GetCell")?;
            let cell = cell_arguments(&x, &y, &z, "GetCell")?;
            let (material, block, orientation) = run(&host, |provider| provider.get_cell(cell))?;
            Ok((
                crate::api::enum_value_for(lua, &host, "CellMaterial", material)?,
                crate::api::enum_value_for(lua, &host, "CellBlock", block)?,
                crate::api::enum_value_for(lua, &host, "CellOrientation", orientation)?,
            ))
        })?,
    ));
    functions.push((
        "SetCell",
        lua.create_function(
            |_,
             (this, x, y, z, material, _block, _orientation): (
                AnyUserData,
                Value,
                Value,
                Value,
                Value,
                Option<Value>,
                Option<Value>,
            )| {
                let (instance, host) = instance_self(&this)?;
                require_terrain(&instance, "SetCell")?;
                let cell = cell_arguments(&x, &y, &z, "SetCell")?;
                let material = cell_material_number(&host, &material, "SetCell")?;
                run(&host, |provider| provider.set_cell(cell, material))
            },
        )?,
    ));
    functions.push((
        "SetCells",
        lua.create_function(
            |_,
             (this, region, material, _block, _orientation): (
                AnyUserData,
                Value,
                Value,
                Option<Value>,
                Option<Value>,
            )| {
                let (instance, host) = instance_self(&this)?;
                require_terrain(&instance, "SetCells")?;
                let region = region_int16_value(&region, "SetCells")?;
                let material = cell_material_number(&host, &material, "SetCells")?;
                run(&host, |provider| provider.set_cells(region, material))
            },
        )?,
    ));
    functions.push((
        "GetWaterCell",
        lua.create_function(|lua, (this, x, y, z): (AnyUserData, Value, Value, Value)| {
            let (instance, host) = instance_self(&this)?;
            require_terrain(&instance, "GetWaterCell")?;
            let cell = cell_arguments(&x, &y, &z, "GetWaterCell")?;
            let (water, force, direction) = run(&host, |provider| provider.get_water_cell(cell))?;
            Ok((
                water,
                crate::api::enum_value_for(lua, &host, "WaterForce", force)?,
                crate::api::enum_value_for(lua, &host, "WaterDirection", direction)?,
            ))
        })?,
    ));
    functions.push((
        "SetWaterCell",
        lua.create_function(
            |_,
             (this, x, y, z, _force, _direction): (
                AnyUserData,
                Value,
                Value,
                Value,
                Option<Value>,
                Option<Value>,
            )| {
                let (instance, host) = instance_self(&this)?;
                require_terrain(&instance, "SetWaterCell")?;
                let cell = cell_arguments(&x, &y, &z, "SetWaterCell")?;
                run(&host, |provider| provider.set_water_cell(cell))
            },
        )?,
    ));
    functions.push((
        "AutowedgeCell",
        lua.create_function(|_, (this, x, y, z): (AnyUserData, Value, Value, Value)| {
            let (instance, _host) = instance_self(&this)?;
            require_terrain(&instance, "AutowedgeCell")?;
            let _ = cell_arguments(&x, &y, &z, "AutowedgeCell")?;
            // Documented: always `true`, no operation.
            Ok(true)
        })?,
    ));
    functions.push((
        "AutowedgeCells",
        lua.create_function(|_, (this, region): (AnyUserData, Value)| {
            let (instance, _host) = instance_self(&this)?;
            require_terrain(&instance, "AutowedgeCells")?;
            let _ = region_int16_value(&region, "AutowedgeCells")?;
            // Documented: no operation.
            Ok(())
        })?,
    ));
    functions.push((
        "GetMaterialSlot",
        lua.create_function(
            |lua, (this, slot): (AnyUserData, Value)| -> mlua::Result<MultiValue> {
                let (instance, host) = instance_self(&this)?;
                require_terrain(&instance, "GetMaterialSlot")?;
                let slot = slot_index(&slot, "GetMaterialSlot")?;
                let Some((base, variant, color)) =
                    run(&host, |provider| provider.get_material_slot(slot))?
                else {
                    return Ok(MultiValue::from_iter([Value::Nil]));
                };
                Ok(MultiValue::from_iter([
                    material_table_value(lua, &host, base)?,
                    Value::String(lua.create_string(&variant)?),
                    Value::UserData(datatypes::create_userdata(lua, color)?),
                ]))
            },
        )?,
    ));
    functions.push((
        "SetMaterialSlot",
        lua.create_function(
            |_, (this, slot, base, variant, color): (AnyUserData, Value, Value, Value, Value)| {
                let (instance, host) = instance_self(&this)?;
                require_terrain(&instance, "SetMaterialSlot")?;
                let slot = slot_index(&slot, "SetMaterialSlot")?;
                let base = material_number(&host, &base, "SetMaterialSlot")?;
                let variant = key_string(&variant, "SetMaterialSlot")?;
                let color = color_value(&color, "SetMaterialSlot")?;
                run(&host, |provider| {
                    provider.set_material_slot(slot, base, &variant, color)
                })
            },
        )?,
    ));
    functions.push((
        "ResetMaterialSlot",
        lua.create_function(|_, (this, slot): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&this)?;
            require_terrain(&instance, "ResetMaterialSlot")?;
            let slot = slot_index(&slot, "ResetMaterialSlot")?;
            run(&host, |provider| provider.reset_material_slot(slot))
        })?,
    ));
    // The streamed voxel operations return `Terrain*Operation` instances and
    // are Studio-only; this engine has no operation objects. Each member is a
    // dedicated typed failure instead of the generic placeholder.
    for name in [
        "ClearVoxelsAsync_beta",
        "ReadVoxelsAsync_beta",
        "WriteVoxelsAsync_beta",
        "ModifyVoxelsAsync_beta",
        "IterateVoxelsAsync_beta",
    ] {
        functions.push((
            name,
            lua.create_function(move |_, this: AnyUserData| -> mlua::Result<()> {
                let (instance, _host) = instance_self(&this)?;
                require_terrain(&instance, name)?;
                Err(mlua::Error::RuntimeError(format!(
                    "Terrain:{name} is not supported: streamed voxel operations are not available in this engine"
                )))
            })?,
        ));
    }

    let mut state = host.borrow_mut();
    for (name, function) in functions {
        state.functions.terrain_methods.insert(name, function);
    }
    Ok(())
}

/// The member lookup for a `Terrain` instance.
pub(crate) fn member_function(
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    key: &str,
) -> Option<Function> {
    if instance.class_name() != "Terrain" || !TERRAIN_METHODS.contains(&key) {
        return None;
    }
    let installed = host.borrow().terrain.is_some();
    if !installed {
        return None;
    }
    host.borrow().functions.terrain_methods.get(key).cloned()
}

/// Reads the host-owned read-only terrain properties.
pub(crate) fn special_property(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    key: &str,
) -> Result<Option<Value>, ScriptError> {
    let class = instance.class_name();
    if class == "Terrain" {
        match key {
            "MaxExtents" => {
                let extents = provider(host)
                    .map_err(|error| ScriptError::Lua(error.to_string()))?
                    .borrow_mut()
                    .max_extents();
                let value = datatypes::create_userdata(lua, extents)?;
                return Ok(Some(Value::UserData(value)));
            }
            "IsSmooth" => return Ok(Some(Value::Boolean(true))),
            "SmoothGrid" | "PhysicsGrid" | "MaterialColors" | "VoxelGridAssetContentMap" => {
                return Ok(None);
            }
            _ => {}
        }
    }
    if class == "Workspace" && key == "Terrain" {
        let terrain = instance
            .children()
            .into_iter()
            .find(|child| child.class_name() == "Terrain");
        return Ok(Some(match terrain {
            Some(terrain) => Value::UserData(instance_api::instance_value(lua, host, &terrain)?),
            None => Value::Nil,
        }));
    }
    Ok(None)
}

/// Clamps a script write to a terrain appearance property.
///
/// `docs/spec/terrain.md` 3.8.1 clamps on assignment, so the stored value the
/// next read returns is already inside the documented range. Every other
/// property is returned unchanged.
pub(crate) fn clamp_property_write(
    class: &str,
    name: &str,
    value: Variant,
) -> Result<Variant, ScriptError> {
    if class != "Terrain" {
        return Ok(value);
    }
    match name {
        "WaterColor" => match value {
            Variant::Color3(color) => {
                if !color.r.is_finite() || !color.g.is_finite() || !color.b.is_finite() {
                    return Err(ScriptError::Lua(
                        "WaterColor components must be finite".to_owned(),
                    ));
                }
                Ok(Variant::Color3(Color3::new(
                    color.r.clamp(0.0, 1.0),
                    color.g.clamp(0.0, 1.0),
                    color.b.clamp(0.0, 1.0),
                )))
            }
            other => Ok(other),
        },
        "WaterTransparency" | "WaterReflectance" | "WaterWaveSize" | "WaterWaveSpeed"
        | "GrassLength" => {
            let number = match value {
                Variant::Float32(value) => f64::from(value),
                Variant::Float64(value) => value,
                Variant::Int32(value) => f64::from(value),
                other => return Ok(other),
            };
            if !number.is_finite() {
                return Err(ScriptError::Lua(format!("{name} must be finite")));
            }
            let (low, high) = match name {
                "WaterWaveSpeed" => (0.0, 100.0),
                "GrassLength" => (0.1, 1.0),
                _ => (0.0, 1.0),
            };
            Ok(Variant::Float32(number.clamp(low, high) as f32))
        }
        _ => Ok(value),
    }
}

/// Rejects a write to a host-owned read-only terrain property.
pub(crate) fn write_property(instance: &Instance, name: &str) -> bool {
    let class = instance.class_name();
    (class == "Terrain" && matches!(name, "MaxExtents" | "IsSmooth"))
        || (class == "Workspace" && name == "Terrain")
}

fn require_terrain(instance: &Instance, member: &str) -> mlua::Result<()> {
    if instance.class_name() == "Terrain" {
        Ok(())
    } else {
        Err(mlua::Error::RuntimeError(format!(
            "{member} is not a valid member of {}",
            instance.class_name()
        )))
    }
}

fn provider(
    host: &Rc<RefCell<HostState>>,
) -> mlua::Result<Rc<RefCell<dyn crate::terrain::TerrainProvider>>> {
    host.borrow()
        .terrain
        .clone()
        .ok_or_else(|| mlua::Error::RuntimeError("the terrain service is not available".to_owned()))
}

fn run<T>(
    host: &Rc<RefCell<HostState>>,
    operation: impl FnOnce(&mut dyn crate::terrain::TerrainProvider) -> Result<T, TerrainApiError>,
) -> mlua::Result<T> {
    let provider = provider(host)?;
    let result = operation(&mut *provider.borrow_mut());
    result.map_err(|error| mlua::Error::RuntimeError(error.to_string()))
}

fn instance_self(this: &AnyUserData) -> mlua::Result<(Instance, Rc<RefCell<HostState>>)> {
    let data = this
        .borrow::<instance_api::InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError("expected an Instance".to_owned()))?;
    Ok((data.instance.clone(), Rc::clone(&data.host)))
}

fn key_string(value: &Value, member: &str) -> mlua::Result<String> {
    match value {
        Value::String(text) => Ok(text
            .to_str()
            .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?
            .to_string()),
        other => Err(mlua::Error::RuntimeError(format!(
            "{member} expects a string key, got {}",
            datatypes::describe(other)
        ))),
    }
}

fn number(value: &Value, member: &str) -> mlua::Result<f32> {
    datatypes::number(value)
        .map_err(|error| mlua::Error::RuntimeError(format!("{member} expects a number: {error}")))
}

fn vector(value: &Value, member: &str) -> mlua::Result<Vector3> {
    datatypes::userdata::<Vector3>(value, "Vector3")
        .map_err(|error| mlua::Error::RuntimeError(format!("{member} expects a Vector3: {error}")))
}

fn finite_vector(value: Vector3, member: &str) -> mlua::Result<()> {
    if value.x.is_finite() && value.y.is_finite() && value.z.is_finite() {
        Ok(())
    } else {
        Err(mlua::Error::RuntimeError(format!(
            "{member} expects a finite Vector3"
        )))
    }
}

fn cframe_value(value: &Value, member: &str) -> mlua::Result<CFrame> {
    datatypes::userdata::<CFrame>(value, "CFrame")
        .map_err(|error| mlua::Error::RuntimeError(format!("{member} expects a CFrame: {error}")))
}

fn region_value(value: &Value, member: &str) -> mlua::Result<Region3> {
    datatypes::userdata::<Region3>(value, "Region3")
        .map_err(|error| mlua::Error::RuntimeError(format!("{member} expects a Region3: {error}")))
}

/// The three integer cell coordinates of a legacy cell member.
fn cell_arguments(x: &Value, y: &Value, z: &Value, member: &str) -> mlua::Result<Vector3int16> {
    let x = integer_component(x, member)?;
    let y = integer_component(y, member)?;
    let z = integer_component(z, member)?;
    Ok(Vector3int16::new(x as i16, y as i16, z as i16))
}

/// One integral cell coordinate that fits `Vector3int16`.
fn integer_component(value: &Value, member: &str) -> mlua::Result<i32> {
    let number = number(value, member)?;
    let rounded = number.round();
    if !number.is_finite() || (rounded - number).abs() > 1.0e-6 {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} expects integral cell coordinates"
        )));
    }
    if rounded < f32::from(i16::MIN) || rounded > f32::from(i16::MAX) {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} cell coordinate {rounded} is outside the terrain grid"
        )));
    }
    Ok(rounded as i32)
}

/// A validated `Enum.CellMaterial` argument.
fn cell_material_number(
    host: &Rc<RefCell<HostState>>,
    value: &Value,
    member: &str,
) -> mlua::Result<u32> {
    let number = match value {
        Value::UserData(userdata) if userdata.is::<EnumItemData>() => {
            let item = userdata.borrow::<EnumItemData>()?;
            if item.enum_name != "CellMaterial" {
                return Err(mlua::Error::RuntimeError(format!(
                    "{member} expects an Enum.CellMaterial, got Enum.{}",
                    item.enum_name
                )));
            }
            item.value
        }
        Value::Integer(value) if *value >= 0 => *value as u32,
        Value::Number(value) if value.is_finite() && *value >= 0.0 => *value as u32,
        other => {
            return Err(mlua::Error::RuntimeError(format!(
                "{member} expects an Enum.CellMaterial, got {}",
                datatypes::describe(other)
            )));
        }
    };
    let known = host
        .borrow()
        .metadata
        .enum_items("CellMaterial")
        .is_some_and(|items| items.iter().any(|(_, item)| *item == number));
    if known {
        Ok(number)
    } else {
        Err(mlua::Error::RuntimeError(format!(
            "{member} received an unknown CellMaterial value {number}"
        )))
    }
}

/// A non-negative slot index argument.
fn slot_index(value: &Value, member: &str) -> mlua::Result<u32> {
    match value {
        Value::Integer(value) if *value >= 0 => Ok(*value as u32),
        Value::Number(value) if value.is_finite() && *value >= 0.0 && value.fract() == 0.0 => {
            Ok(*value as u32)
        }
        other => Err(mlua::Error::RuntimeError(format!(
            "{member} expects a slot index, got {}",
            datatypes::describe(other)
        ))),
    }
}

fn region_int16_value(value: &Value, member: &str) -> mlua::Result<Region3int16> {
    datatypes::userdata::<Region3int16>(value, "Region3int16").map_err(|error| {
        mlua::Error::RuntimeError(format!("{member} expects a Region3int16: {error}"))
    })
}

fn vector_int16_value(value: &Value, member: &str) -> mlua::Result<Vector3int16> {
    datatypes::userdata::<Vector3int16>(value, "Vector3int16").map_err(|error| {
        mlua::Error::RuntimeError(format!("{member} expects a Vector3int16: {error}"))
    })
}

fn color_value(value: &Value, member: &str) -> mlua::Result<Color3> {
    datatypes::userdata::<Color3>(value, "Color3")
        .map_err(|error| mlua::Error::RuntimeError(format!("{member} expects a Color3: {error}")))
}

fn material_number(
    host: &Rc<RefCell<HostState>>,
    value: &Value,
    member: &str,
) -> mlua::Result<u32> {
    let number = match value {
        Value::UserData(userdata) if userdata.is::<EnumItemData>() => {
            let item = userdata.borrow::<EnumItemData>()?;
            if item.enum_name != "Material" {
                return Err(mlua::Error::RuntimeError(format!(
                    "{member} expects an Enum.Material, got Enum.{}",
                    item.enum_name
                )));
            }
            item.value
        }
        Value::Integer(value) if *value >= 0 => *value as u32,
        Value::Number(value) if value.is_finite() && *value >= 0.0 => *value as u32,
        other => {
            return Err(mlua::Error::RuntimeError(format!(
                "{member} expects an Enum.Material, got {}",
                datatypes::describe(other)
            )));
        }
    };
    let known = host
        .borrow()
        .metadata
        .enum_items("Material")
        .is_some_and(|items| items.iter().any(|(_, item)| *item == number));
    if known {
        Ok(number)
    } else {
        Err(mlua::Error::RuntimeError(format!(
            "{member} received an unknown Material value {number}"
        )))
    }
}

fn material_table_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    value: u32,
) -> mlua::Result<Value> {
    let name = host
        .borrow()
        .metadata
        .enum_items("Material")
        .and_then(|items| {
            items
                .into_iter()
                .find(|(_, item)| *item == value)
                .map(|(name, _)| name)
        });
    match name {
        Some(name) => {
            let item = crate::enum_api::item_value(lua, host, "Material", &name)?;
            Ok(Value::UserData(item))
        }
        None => Ok(Value::Integer(i64::from(value))),
    }
}

fn cell_argument(x: f32, y: f32, z: f32, member: &str) -> mlua::Result<Vector3int16> {
    let cell = [x, y, z].map(|value| {
        let rounded = value.round();
        if !value.is_finite() || (rounded - value).abs() > 1.0e-6 {
            None
        } else {
            Some(rounded as i32)
        }
    });
    match cell {
        [Some(x), Some(y), Some(z)] => Ok(Vector3int16::new(
            x.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
            y.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
            z.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
        )),
        _ => Err(mlua::Error::RuntimeError(format!(
            "{member} expects integral finite cell coordinates"
        ))),
    }
}

/// The integer cell size of an aligned region, used to size the arrays.
fn cell_size(region: Region3, resolution: f32, member: &str) -> mlua::Result<Vector3int16> {
    if resolution != 4.0 {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} expects a resolution of exactly 4"
        )));
    }
    let size = region.max - region.min;
    let components = [size.x, size.y, size.z].map(|value| {
        if value.is_finite() && value > 0.0 && (value / 4.0).fract() == 0.0 {
            Some((value / 4.0) as i32)
        } else {
            None
        }
    });
    let corners = [region.min, region.max];
    let aligned = corners.iter().all(|corner| {
        [corner.x, corner.y, corner.z]
            .iter()
            .all(|value| value.is_finite() && (value / 4.0).fract() == 0.0)
    });
    match (components, aligned) {
        ([Some(x), Some(y), Some(z)], true) => Ok(Vector3int16::new(x as i16, y as i16, z as i16)),
        _ => Err(mlua::Error::RuntimeError(format!(
            "{member} expects a finite region aligned to the 4-stud grid"
        ))),
    }
}

fn read_material_cube(
    host: &Rc<RefCell<HostState>>,
    value: &Value,
    size: Vector3int16,
    member: &str,
) -> mlua::Result<Vec<u32>> {
    let cells = read_cube(value, size, member)?;
    let mut materials = Vec::with_capacity(cells.len());
    for cell in cells {
        materials.push(material_number(host, &cell, member)?);
    }
    Ok(materials)
}

fn read_number_cube(value: &Value, size: Vector3int16, member: &str) -> mlua::Result<Vec<f32>> {
    let cells = read_cube(value, size, member)?;
    let mut numbers = Vec::with_capacity(cells.len());
    for cell in cells {
        numbers.push(match cell {
            Value::Integer(value) => value as f32,
            Value::Number(value) if value.is_finite() => value as f32,
            other => {
                return Err(mlua::Error::RuntimeError(format!(
                    "{member} expects a numeric 3-D array, got {}",
                    datatypes::describe(&other)
                )));
            }
        });
    }
    Ok(numbers)
}

fn read_cube(value: &Value, size: Vector3int16, member: &str) -> mlua::Result<Vec<Value>> {
    let expected = [size.x as usize, size.y as usize, size.z as usize];
    let table = match value {
        Value::Table(table) => table,
        other => {
            return Err(mlua::Error::RuntimeError(format!(
                "{member} expects a 3-D array, got {}",
                datatypes::describe(other)
            )));
        }
    };
    let mut cells = Vec::with_capacity(expected[0] * expected[1] * expected[2]);
    let outer = table.clone();
    if outer.raw_len() != expected[0] {
        return Err(dimension_error(member, expected[0], outer.raw_len()));
    }
    for x in 1..=expected[0] {
        let row: Value = outer.raw_get(x)?;
        let row = expect_cube_row(&row, member, expected[1], 1)?;
        for y in 1..=expected[1] {
            let column: Value = row.raw_get(y)?;
            let column = expect_cube_row(&column, member, expected[2], 2)?;
            for z in 1..=expected[2] {
                cells.push(column.raw_get::<Value>(z)?);
            }
        }
    }
    Ok(cells)
}

fn expect_cube_row(
    value: &Value,
    member: &str,
    expected: usize,
    axis: usize,
) -> mlua::Result<Table> {
    match value {
        Value::Table(table) if table.raw_len() == expected => Ok(table.clone()),
        Value::Table(table) => Err(dimension_error(member, expected, table.raw_len())),
        other => Err(mlua::Error::RuntimeError(format!(
            "{member} expects a nested 3-D array at axis {axis}, got {}",
            datatypes::describe(other)
        ))),
    }
}

fn dimension_error(member: &str, expected: usize, actual: usize) -> mlua::Error {
    mlua::Error::RuntimeError(format!(
        "{member} array dimension mismatch: expected {expected}, got {actual}"
    ))
}

fn read_channel_names(value: &Value, member: &str) -> mlua::Result<Vec<TerrainChannel>> {
    let table = match value {
        Value::Table(table) => table,
        other => {
            return Err(mlua::Error::RuntimeError(format!(
                "{member} expects an array of channel names, got {}",
                datatypes::describe(other)
            )));
        }
    };
    let length = table.raw_len();
    let mut channels = Vec::with_capacity(length);
    for index in 1..=length {
        let name: Value = table.raw_get(index)?;
        let name = key_string(&name, member)?;
        let channel = TerrainChannel::from_name(&name).ok_or_else(|| {
            mlua::Error::RuntimeError(format!("{member} received an unknown channel {name:?}"))
        })?;
        channels.push(channel);
    }
    Ok(channels)
}

fn read_channel_write(
    host: &Rc<RefCell<HostState>>,
    value: &Value,
    size: Vector3int16,
    member: &str,
) -> mlua::Result<TerrainChannelWrite> {
    let table = match value {
        Value::Table(table) => table,
        other => {
            return Err(mlua::Error::RuntimeError(format!(
                "{member} expects a channel dictionary, got {}",
                datatypes::describe(other)
            )));
        }
    };
    let mut write = TerrainChannelWrite::default();
    for pair in table.clone().pairs::<Value, Value>() {
        let (key, array) = pair?;
        let key = key_string(&key, member)?;
        match key.as_str() {
            "SolidMaterial" => {
                write.solid_material = Some(read_material_cube(host, &array, size, member)?);
            }
            "SolidMaterialIndex" => {
                write.solid_material_index = Some(read_index_cube(&array, size, member)?);
            }
            "SolidOccupancy" => {
                write.solid_occupancy = Some(read_number_cube(&array, size, member)?);
            }
            "LiquidOccupancy" => {
                write.liquid_occupancy = Some(read_number_cube(&array, size, member)?);
            }
            other => {
                return Err(mlua::Error::RuntimeError(format!(
                    "{member} received an unknown channel {other:?}"
                )));
            }
        }
    }
    Ok(write)
}

fn read_index_cube(value: &Value, size: Vector3int16, member: &str) -> mlua::Result<Vec<u32>> {
    let cells = read_cube(value, size, member)?;
    let mut indices = Vec::with_capacity(cells.len());
    for cell in cells {
        let index = match cell {
            Value::Integer(value) if (0..=63).contains(&value) => value as u32,
            Value::Number(value)
                if value.is_finite() && (0.0..=63.0).contains(&value) && value.fract() == 0.0 =>
            {
                value as u32
            }
            other => {
                return Err(mlua::Error::RuntimeError(format!(
                    "{member} expects material indices in 0..63, got {}",
                    datatypes::describe(&other)
                )));
            }
        };
        indices.push(index);
    }
    Ok(indices)
}

fn size_key(lua: &Lua, size: Vector3int16) -> mlua::Result<Value> {
    let vector = Vector3::new(f32::from(size.x), f32::from(size.y), f32::from(size.z));
    Ok(Value::UserData(datatypes::create_userdata(lua, vector)?))
}

fn voxel_tables(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    voxels: &TerrainVoxels,
) -> mlua::Result<(Table, Table)> {
    let expected = [
        voxels.size.x as usize,
        voxels.size.y as usize,
        voxels.size.z as usize,
    ];
    let materials = lua.create_table()?;
    let occupancies = lua.create_table()?;
    let mut index = 0;
    for x in 0..expected[0] {
        let material_y = lua.create_table()?;
        let occupancy_y = lua.create_table()?;
        for y in 0..expected[1] {
            let material_z = lua.create_table()?;
            let occupancy_z = lua.create_table()?;
            for z in 0..expected[2] {
                let material = voxels.materials.get(index).copied().unwrap_or(1792);
                let occupancy = voxels.occupancies.get(index).copied().unwrap_or(0.0);
                material_z.raw_set(z + 1, material_table_value(lua, host, material)?)?;
                occupancy_z.raw_set(z + 1, f64::from(occupancy))?;
                index += 1;
            }
            material_y.raw_set(y + 1, material_z)?;
            occupancy_y.raw_set(y + 1, occupancy_z)?;
        }
        materials.raw_set(x + 1, material_y)?;
        occupancies.raw_set(x + 1, occupancy_y)?;
    }
    materials.raw_set("Size", size_key(lua, voxels.size)?)?;
    occupancies.raw_set("Size", size_key(lua, voxels.size)?)?;
    Ok((materials, occupancies))
}

fn channel_read_table(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    read: &TerrainChannelRead,
) -> mlua::Result<Value> {
    let table = lua.create_table()?;
    table.raw_set("Size", size_key(lua, read.size)?)?;
    if let Some(values) = &read.solid_material {
        let array = channel_cube(lua, read.size, values.len(), |lua, index| {
            material_table_value(lua, host, values[index])
        })?;
        table.raw_set("SolidMaterial", array)?;
    }
    if let Some(values) = &read.solid_material_index {
        let array = channel_cube(lua, read.size, values.len(), |_lua, index| {
            Ok(Value::Integer(i64::from(values[index])))
        })?;
        table.raw_set("SolidMaterialIndex", array)?;
    }
    if let Some(values) = &read.solid_occupancy {
        let array = channel_cube(lua, read.size, values.len(), |_, index| {
            Ok(Value::Number(f64::from(values[index])))
        })?;
        table.raw_set("SolidOccupancy", array)?;
    }
    if let Some(values) = &read.liquid_occupancy {
        let array = channel_cube(lua, read.size, values.len(), |_, index| {
            Ok(Value::Number(f64::from(values[index])))
        })?;
        table.raw_set("LiquidOccupancy", array)?;
    }
    Ok(Value::Table(table))
}

fn channel_cube(
    lua: &Lua,
    size: Vector3int16,
    length: usize,
    mut value: impl FnMut(&Lua, usize) -> mlua::Result<Value>,
) -> mlua::Result<Table> {
    let expected = [size.x as usize, size.y as usize, size.z as usize];
    if expected[0] * expected[1] * expected[2] != length {
        return Err(mlua::Error::RuntimeError(
            "the terrain provider returned a mismatched channel array".to_owned(),
        ));
    }
    let table = lua.create_table()?;
    let mut index = 0;
    for x in 0..expected[0] {
        let row_y = lua.create_table()?;
        for y in 0..expected[1] {
            let row_z = lua.create_table()?;
            for z in 0..expected[2] {
                row_z.raw_set(z + 1, value(lua, index)?)?;
                index += 1;
            }
            row_y.raw_set(y + 1, row_z)?;
        }
        table.raw_set(x + 1, row_y)?;
    }
    Ok(table)
}
