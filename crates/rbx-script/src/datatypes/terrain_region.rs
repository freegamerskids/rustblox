//! The `TerrainRegion` datatype returned by `Terrain:CopyRegion`.
//!
//! A `TerrainRegion` is an in-memory datatype, not an `Instance`: it is never
//! parented, never replicates, and carries an independent sparse snapshot of
//! the cells. `PasteRegion` consumes a snapshot without modifying it, so the
//! same object may be pasted repeatedly.

use mlua::{AnyUserData, Lua, MetaMethod, UserData, UserDataFields, Value};

use crate::terrain::TerrainRegionSnapshot;

impl UserData for TerrainRegionSnapshot {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(MetaMethod::Type, "TerrainRegion");
        fields.add_field_method_get("ExtentsMin", |lua, this| {
            Ok(Value::UserData(crate::datatypes::create_userdata(
                lua,
                this.extents_min,
            )?))
        });
        fields.add_field_method_get("ExtentsMax", |lua, this| {
            Ok(Value::UserData(crate::datatypes::create_userdata(
                lua,
                this.extents_max,
            )?))
        });
        fields.add_field_method_get("SizeInCells", |lua, this| {
            Ok(Value::UserData(crate::datatypes::create_userdata(
                lua,
                this.size_in_cells(),
            )?))
        });
        fields.add_field_method_get("IsSmooth", |_, _| Ok(Value::Boolean(true)));
        fields.add_field_method_get("SmoothGrid", |lua, this| {
            Ok(Value::String(lua.create_string(&this.smooth_grid)?))
        });
    }
}

/// Builds the Luau userdata for a snapshot.
pub(crate) fn region_value(
    lua: &Lua,
    snapshot: &TerrainRegionSnapshot,
) -> mlua::Result<AnyUserData> {
    lua.create_userdata(snapshot.clone())
}

/// Reads a `TerrainRegion` argument.
pub(crate) fn region_data(value: &Value, member: &str) -> mlua::Result<TerrainRegionSnapshot> {
    match value {
        Value::UserData(userdata) if userdata.is::<TerrainRegionSnapshot>() => {
            Ok(userdata.borrow::<TerrainRegionSnapshot>()?.clone())
        }
        other => Err(mlua::Error::RuntimeError(format!(
            "{member} expects a TerrainRegion, got {}",
            crate::datatypes::describe(other)
        ))),
    }
}
