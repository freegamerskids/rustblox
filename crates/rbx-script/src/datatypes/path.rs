//! `Path2DControlPoint` binding.

use mlua::{Lua, MetaMethod, UserData, UserDataFields, UserDataMethods, Value, Variadic};
use rbx_math::UDim2;

use super::{LuaType, create_userdata, eq_pair, required_userdata};

/// One control point of a `Path2D`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Path2DControlPoint {
    /// Position on the path.
    pub position: UDim2,
    /// Incoming tangent.
    pub tangent_in: UDim2,
    /// Outgoing tangent.
    pub tangent_out: UDim2,
}

impl UserData for LuaType<Path2DControlPoint> {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(MetaMethod::Type, "Path2DControlPoint");
        fields.add_field_method_get("Position", |lua, point| {
            create_userdata(lua, point.position)
        });
        fields.add_field_method_get("TangentIn", |lua, point| {
            create_userdata(lua, point.tangent_in)
        });
        fields.add_field_method_get("TangentOut", |lua, point| {
            create_userdata(lua, point.tangent_out)
        });
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, point, ()| {
            Ok(format!(
                "Path2DControlPoint({:?}, {:?}, {:?})",
                point.position, point.tangent_in, point.tangent_out
            ))
        });
        methods.add_meta_function(MetaMethod::Eq, |_, (left, right): (Value, Value)| {
            Ok(eq_pair::<Path2DControlPoint>(&left, &right))
        });
    }
}

pub(super) fn register(lua: &Lua) -> mlua::Result<()> {
    let table = lua.create_table()?;
    table.set(
        "new",
        lua.create_function(
            |lua, args: Variadic<Value>| -> mlua::Result<mlua::AnyUserData> {
                let values: Vec<Value> = args.into_iter().collect();
                let position =
                    required_userdata::<UDim2>(&values, 0, "UDim2", "Path2DControlPoint.new")?;
                let tangent_in =
                    required_userdata::<UDim2>(&values, 1, "UDim2", "Path2DControlPoint.new")?;
                let tangent_out =
                    required_userdata::<UDim2>(&values, 2, "UDim2", "Path2DControlPoint.new")?;
                create_userdata(
                    lua,
                    Path2DControlPoint {
                        position,
                        tangent_in,
                        tangent_out,
                    },
                )
            },
        )?,
    )?;
    lua.globals().set("Path2DControlPoint", table)
}
