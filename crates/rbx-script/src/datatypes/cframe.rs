//! `CFrame` binding.

use mlua::{
    AnyUserData, Lua, MetaMethod, UserData, UserDataFields, UserDataMethods, Value, Variadic,
};
use rbx_math::{CFrame, Vector3};

use super::{
    DataTypeResult, DatatypeError, LuaType, components, create_userdata, eq_pair, fixed_numbers,
    number, number_at, required_number, required_userdata,
};

/// Installs the `CFrame` constructor table.
pub(super) fn register(lua: &Lua) -> mlua::Result<()> {
    let table = lua.create_table()?;
    table.set(
        "new",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            create_userdata(lua, cframe_new(&args)?)
        })?,
    )?;
    table.set("identity", create_userdata(lua, CFrame::IDENTITY)?)?;
    table.set(
        "Angles",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            let (rx, ry, rz) = euler(&args)?;
            create_userdata(lua, CFrame::angles(rx, ry, rz))
        })?,
    )?;
    table.set(
        "fromEulerAnglesXYZ",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            let (rx, ry, rz) = euler(&args)?;
            create_userdata(lua, CFrame::from_euler_angles_xyz(rx, ry, rz))
        })?,
    )?;
    table.set(
        "fromEulerAnglesYXZ",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            let (rx, ry, rz) = euler(&args)?;
            create_userdata(lua, CFrame::from_euler_angles_yxz(rx, ry, rz))
        })?,
    )?;
    table.set(
        "fromOrientation",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            let (rx, ry, rz) = euler(&args)?;
            create_userdata(lua, CFrame::from_orientation(rx, ry, rz))
        })?,
    )?;
    table.set(
        "fromAxisAngle",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            let axis = required_userdata::<Vector3>(&args, 0, "Vector3", "CFrame.fromAxisAngle")?;
            let angle = required_number(&args, 1, "CFrame.fromAxisAngle")?;
            create_userdata(lua, CFrame::from_axis_angle(axis, angle))
        })?,
    )?;
    table.set(
        "fromMatrix",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            let position = required_userdata::<Vector3>(&args, 0, "Vector3", "CFrame.fromMatrix")?;
            let vx = required_userdata::<Vector3>(&args, 1, "Vector3", "CFrame.fromMatrix")?;
            let vy = required_userdata::<Vector3>(&args, 2, "Vector3", "CFrame.fromMatrix")?;
            let frame = match args.get(3) {
                None | Some(Value::Nil) => CFrame::from_matrix(position, vx, vy),
                Some(vz) => {
                    CFrame::from_matrix_with_back(position, vx, vy, super::userdata(vz, "Vector3")?)
                }
            };
            create_userdata(lua, frame)
        })?,
    )?;
    table.set(
        "fromComponents",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            let values = fixed_numbers::<12>(&args, "CFrame.fromComponents")?;
            create_userdata(lua, cframe_from_components(&values))
        })?,
    )?;
    table.set(
        "lookAt",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            let at = required_userdata::<Vector3>(&args, 0, "Vector3", "CFrame.lookAt")?;
            let target = required_userdata::<Vector3>(&args, 1, "Vector3", "CFrame.lookAt")?;
            let frame = match args.get(2) {
                None | Some(Value::Nil) => CFrame::look_at(at, target),
                Some(up) => CFrame::look_at_with_up(at, target, super::userdata(up, "Vector3")?),
            };
            create_userdata(lua, frame)
        })?,
    )?;
    table.set(
        "lookAlong",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            let at = required_userdata::<Vector3>(&args, 0, "Vector3", "CFrame.lookAlong")?;
            let direction = required_userdata::<Vector3>(&args, 1, "Vector3", "CFrame.lookAlong")?;
            let frame = match args.get(2) {
                None | Some(Value::Nil) => CFrame::look_along(at, direction),
                Some(up) => {
                    CFrame::look_along_with_up(at, direction, super::userdata(up, "Vector3")?)
                }
            };
            create_userdata(lua, frame)
        })?,
    )?;
    table.set(
        "fromRotationBetweenVectors",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            let from = required_userdata::<Vector3>(
                &args,
                0,
                "Vector3",
                "CFrame.fromRotationBetweenVectors",
            )?;
            let to = required_userdata::<Vector3>(
                &args,
                1,
                "Vector3",
                "CFrame.fromRotationBetweenVectors",
            )?;
            create_userdata(lua, CFrame::from_rotation_between_vectors(from, to))
        })?,
    )?;
    lua.globals().set("CFrame", table)
}

fn euler(args: &[Value]) -> DataTypeResult<(f32, f32, f32)> {
    Ok((
        number_at(args, 0, 0.0)?,
        number_at(args, 1, 0.0)?,
        number_at(args, 2, 0.0)?,
    ))
}

fn cframe_new(args: &[Value]) -> DataTypeResult<CFrame> {
    match args.len() {
        0 => Ok(CFrame::IDENTITY),
        1 => Ok(CFrame::from_position(super::userdata(&args[0], "Vector3")?)),
        2 => Ok(CFrame::look_at(
            super::userdata(&args[0], "Vector3")?,
            super::userdata(&args[1], "Vector3")?,
        )),
        3 => Ok(CFrame::new(
            number(&args[0])?,
            number(&args[1])?,
            number(&args[2])?,
        )),
        7 => {
            let values = fixed_numbers::<7>(args, "CFrame.new")?;
            Ok(CFrame::from_quaternion(
                values[0], values[1], values[2], values[3], values[4], values[5], values[6],
            ))
        }
        12 => {
            let values = fixed_numbers::<12>(args, "CFrame.new")?;
            Ok(cframe_from_components(&values))
        }
        count => Err(DatatypeError::InvalidArgument(format!(
            "CFrame.new does not accept {count} arguments"
        ))),
    }
}

fn cframe_from_components(values: &[f32; 12]) -> CFrame {
    let mut rotation = [0.0; 9];
    rotation.copy_from_slice(&values[3..12]);
    CFrame::from_components(
        values[0],
        values[1],
        values[2],
        rotation[0],
        rotation[1],
        rotation[2],
        rotation[3],
        rotation[4],
        rotation[5],
        rotation[6],
        rotation[7],
        rotation[8],
    )
}

impl UserData for LuaType<CFrame> {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(MetaMethod::Type, "CFrame");
        fields.add_field_method_get("Position", |_, frame| Ok(LuaType(frame.position())));
        // Lower-case aliases the official `CFrame` datatype exposes.
        fields.add_field_method_get("p", |_, frame| Ok(LuaType(frame.position())));
        fields.add_field_method_get("X", |_, frame| Ok(frame.x()));
        fields.add_field_method_get("Y", |_, frame| Ok(frame.y()));
        fields.add_field_method_get("Z", |_, frame| Ok(frame.z()));
        fields.add_field_method_get("x", |_, frame| Ok(frame.x()));
        fields.add_field_method_get("y", |_, frame| Ok(frame.y()));
        fields.add_field_method_get("z", |_, frame| Ok(frame.z()));
        fields.add_field_method_get("Rotation", |_, frame| Ok(LuaType(frame.rotation())));
        fields.add_field_method_get("RightVector", |_, frame| Ok(LuaType(frame.right_vector())));
        fields.add_field_method_get("UpVector", |_, frame| Ok(LuaType(frame.up_vector())));
        fields.add_field_method_get("LookVector", |_, frame| Ok(LuaType(frame.look_vector())));
        fields.add_field_method_get("rightVector", |_, frame| Ok(LuaType(frame.right_vector())));
        fields.add_field_method_get("upVector", |_, frame| Ok(LuaType(frame.up_vector())));
        fields.add_field_method_get("lookVector", |_, frame| Ok(LuaType(frame.look_vector())));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, frame, ()| {
            Ok(components(&frame.get_components()))
        });
        methods.add_meta_function(MetaMethod::Eq, |_, (left, right): (Value, Value)| {
            Ok(eq_pair::<CFrame>(&left, &right))
        });
        methods.add_meta_function(MetaMethod::Mul, |lua, (left, right): (Value, Value)| {
            cframe_mul(lua, &left, &right)
        });
        methods.add_meta_function(MetaMethod::Add, |_, (left, right): (Value, Value)| {
            let frame = super::userdata::<CFrame>(&left, "CFrame")?;
            Ok(LuaType(
                frame + super::userdata::<Vector3>(&right, "Vector3")?,
            ))
        });
        methods.add_meta_function(MetaMethod::Sub, |_, (left, right): (Value, Value)| {
            let frame = super::userdata::<CFrame>(&left, "CFrame")?;
            Ok(LuaType(
                frame - super::userdata::<Vector3>(&right, "Vector3")?,
            ))
        });

        methods.add_method("Inverse", |_, frame, ()| Ok(LuaType(frame.inverse())));
        // Lower-case aliases the official `CFrame` userdata exposes.
        methods.add_method("inverse", |_, frame, ()| Ok(LuaType(frame.inverse())));
        methods.add_method("lerp", |_, frame, args: Variadic<Value>| {
            let goal = required_userdata::<CFrame>(&args, 0, "CFrame", "CFrame.lerp")?;
            let alpha = required_number(&args, 1, "CFrame.lerp")?;
            Ok(LuaType(frame.lerp(goal, alpha)))
        });
        methods.add_method("toWorldSpace", |_, frame, other: Value| {
            Ok(LuaType(frame.to_world_space(super::userdata::<CFrame>(
                &other, "CFrame",
            )?)))
        });
        methods.add_method("toObjectSpace", |_, frame, other: Value| {
            Ok(LuaType(frame.to_object_space(super::userdata::<CFrame>(
                &other, "CFrame",
            )?)))
        });
        methods.add_method("pointToWorldSpace", |_, frame, point: Value| {
            Ok(LuaType(frame.point_to_world_space(super::userdata::<
                Vector3,
            >(
                &point, "Vector3"
            )?)))
        });
        methods.add_method("pointToObjectSpace", |_, frame, point: Value| {
            Ok(LuaType(frame.point_to_object_space(super::userdata::<
                Vector3,
            >(
                &point, "Vector3"
            )?)))
        });
        methods.add_method("vectorToWorldSpace", |_, frame, vector: Value| {
            Ok(LuaType(frame.vector_to_world_space(super::userdata::<
                Vector3,
            >(
                &vector, "Vector3"
            )?)))
        });
        methods.add_method("vectorToObjectSpace", |_, frame, vector: Value| {
            Ok(LuaType(frame.vector_to_object_space(super::userdata::<
                Vector3,
            >(
                &vector, "Vector3"
            )?)))
        });
        methods.add_method("toEulerAnglesXYZ", |_, frame, ()| {
            Ok(frame.to_euler_angles_xyz())
        });
        methods.add_method("toEulerAnglesYXZ", |_, frame, ()| {
            Ok(frame.to_euler_angles_yxz())
        });
        methods.add_method("toOrientation", |_, frame, ()| Ok(frame.to_orientation()));
        methods.add_method("toAxisAngle", |_, frame, ()| {
            let (axis, angle) = frame.to_axis_angle();
            Ok((LuaType(axis), angle))
        });
        methods.add_method("angleBetween", |_, frame, other: Value| {
            Ok(frame.angle_between(super::userdata::<CFrame>(&other, "CFrame")?))
        });
        methods.add_method("fuzzyEq", |_, frame, args: Variadic<Value>| {
            let other = required_userdata::<CFrame>(&args, 0, "CFrame", "CFrame.fuzzyEq")?;
            let epsilon = number_at(&args, 1, CFrame::FUZZY_EPSILON)?;
            Ok(frame.fuzzy_eq_with(other, epsilon))
        });
        methods.add_method("components", |_, frame, ()| {
            let values = frame.get_components();
            Ok((
                values[0], values[1], values[2], values[3], values[4], values[5], values[6],
                values[7], values[8], values[9], values[10], values[11],
            ))
        });
        methods.add_method("orthonormalize", |_, frame, ()| {
            Ok(LuaType(frame.orthonormalize()))
        });
        methods.add_method("Lerp", |_, frame, args: Variadic<Value>| {
            let goal = required_userdata::<CFrame>(&args, 0, "CFrame", "CFrame.Lerp")?;
            let alpha = required_number(&args, 1, "CFrame.Lerp")?;
            Ok(LuaType(frame.lerp(goal, alpha)))
        });
        methods.add_method("ToWorldSpace", |_, frame, other: Value| {
            Ok(LuaType(frame.to_world_space(super::userdata::<CFrame>(
                &other, "CFrame",
            )?)))
        });
        methods.add_method("ToObjectSpace", |_, frame, other: Value| {
            Ok(LuaType(frame.to_object_space(super::userdata::<CFrame>(
                &other, "CFrame",
            )?)))
        });
        methods.add_method("PointToWorldSpace", |_, frame, point: Value| {
            Ok(LuaType(frame.point_to_world_space(super::userdata::<
                Vector3,
            >(
                &point, "Vector3"
            )?)))
        });
        methods.add_method("PointToObjectSpace", |_, frame, point: Value| {
            Ok(LuaType(frame.point_to_object_space(super::userdata::<
                Vector3,
            >(
                &point, "Vector3"
            )?)))
        });
        methods.add_method("VectorToWorldSpace", |_, frame, vector: Value| {
            Ok(LuaType(frame.vector_to_world_space(super::userdata::<
                Vector3,
            >(
                &vector, "Vector3"
            )?)))
        });
        methods.add_method("VectorToObjectSpace", |_, frame, vector: Value| {
            Ok(LuaType(frame.vector_to_object_space(super::userdata::<
                Vector3,
            >(
                &vector, "Vector3"
            )?)))
        });
        methods.add_method("ToEulerAnglesXYZ", |_, frame, ()| {
            Ok(frame.to_euler_angles_xyz())
        });
        methods.add_method("ToEulerAnglesYXZ", |_, frame, ()| {
            Ok(frame.to_euler_angles_yxz())
        });
        methods.add_method("ToOrientation", |_, frame, ()| Ok(frame.to_orientation()));
        methods.add_method("ToAxisAngle", |_, frame, ()| {
            let (axis, angle) = frame.to_axis_angle();
            Ok((LuaType(axis), angle))
        });
        methods.add_method("AngleBetween", |_, frame, other: Value| {
            Ok(frame.angle_between(super::userdata::<CFrame>(&other, "CFrame")?))
        });
        methods.add_method("FuzzyEq", |_, frame, args: Variadic<Value>| {
            let other = required_userdata::<CFrame>(&args, 0, "CFrame", "CFrame.FuzzyEq")?;
            let epsilon = number_at(&args, 1, CFrame::FUZZY_EPSILON)?;
            Ok(frame.fuzzy_eq_with(other, epsilon))
        });
        methods.add_method("GetComponents", |_, frame, ()| {
            let values = frame.get_components();
            Ok((
                values[0], values[1], values[2], values[3], values[4], values[5], values[6],
                values[7], values[8], values[9], values[10], values[11],
            ))
        });
        methods.add_method("Orthonormalize", |_, frame, ()| {
            Ok(LuaType(frame.orthonormalize()))
        });
    }
}

fn cframe_mul(lua: &Lua, left: &Value, right: &Value) -> mlua::Result<AnyUserData> {
    let left = super::userdata::<CFrame>(left, "CFrame")?;
    if let Value::UserData(userdata) = right
        && userdata.is::<LuaType<CFrame>>()
    {
        return create_userdata(lua, left * super::userdata::<CFrame>(right, "CFrame")?);
    }
    if let Value::UserData(userdata) = right
        && userdata.is::<LuaType<Vector3>>()
    {
        return create_userdata(lua, left * super::userdata::<Vector3>(right, "Vector3")?);
    }
    Err(DatatypeError::UnsupportedOperand {
        operation: "CFrame multiplication",
        found: super::describe(right),
    }
    .into())
}
