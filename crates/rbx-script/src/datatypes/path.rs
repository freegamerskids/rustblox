//! `Path2DControlPoint` binding.
//!
//! The datatype stores the position of one `Path2D` control point and the
//! tangents on its two sides. `Path2DControlPoint.new` accepts no arguments
//! (an empty point), a position, or a position and both tangents, as the
//! datatype reference documents.

use mlua::{
    AnyUserData, Lua, MetaMethod, UserData, UserDataFields, UserDataMethods, Value, Variadic,
};
use rbx_math::UDim2;

use super::{LuaType, create_userdata, eq_pair};

/// One control point of a `Path2D`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Path2DControlPoint {
    /// Position on the path.
    pub position: UDim2,
    /// Incoming tangent (`LeftTangent`).
    pub tangent_in: UDim2,
    /// Outgoing tangent (`RightTangent`).
    pub tangent_out: UDim2,
}

impl UserData for LuaType<Path2DControlPoint> {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(MetaMethod::Type, "Path2DControlPoint");
        fields.add_field_method_get("Position", |lua, point| {
            create_userdata(lua, point.position)
        });
        fields.add_field_method_get("LeftTangent", |lua, point| {
            create_userdata(lua, point.tangent_in)
        });
        fields.add_field_method_get("RightTangent", |lua, point| {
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

/// Reads one `UDim2` constructor argument; absent and `nil` mean the default.
fn udim2(value: Option<&Value>, call: &'static str) -> mlua::Result<UDim2> {
    match value {
        None | Some(Value::Nil) => Ok(UDim2::default()),
        Some(Value::UserData(userdata)) => userdata
            .borrow::<LuaType<UDim2>>()
            .map(|value| value.0)
            .map_err(|_| {
                mlua::Error::RuntimeError(format!("invalid argument to '{call}' (UDim2 expected)"))
            }),
        Some(_) => Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{call}' (UDim2 expected)"
        ))),
    }
}

pub(super) fn register(lua: &Lua) -> mlua::Result<()> {
    let table = lua.create_table()?;
    table.set(
        "new",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            let values: Vec<Value> = args.into_iter().collect();
            if values.len() > 3 {
                return Err(mlua::Error::RuntimeError(
                    "invalid argument #4 to 'Path2DControlPoint.new' (no value expected)"
                        .to_owned(),
                ));
            }
            let point = Path2DControlPoint {
                position: udim2(values.first(), "Path2DControlPoint.new")?,
                tangent_in: udim2(values.get(1), "Path2DControlPoint.new")?,
                tangent_out: udim2(values.get(2), "Path2DControlPoint.new")?,
            };
            create_userdata(lua, point)
        })?,
    )?;
    lua.globals().set("Path2DControlPoint", table)
}
