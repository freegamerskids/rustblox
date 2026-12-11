//! `Vector2`, `Vector3`, `Vector2int16` and `Vector3int16` bindings.

use std::ops::Mul;

use mlua::{
    AnyUserData, Lua, MetaMethod, UserData, UserDataFields, UserDataMethods, Value, Variadic,
};
use rbx_math::{Axis, NormalId, Vector2, Vector2int16, Vector3, Vector3int16};

use super::{
    DataTypeResult, DatatypeError, LuaType, components, create_userdata, describe, eq_pair, number,
    number_at, required_number, required_userdata,
};

/// Reads a vector constructor component, reproducing the engine's documented
/// silent coercion of a whole vector argument to zero.
fn component(args: &[Value], index: usize) -> DataTypeResult<f32> {
    match args.get(index) {
        None | Some(Value::Nil) => Ok(0.0),
        Some(Value::Number(number)) => Ok(*number as f32),
        Some(Value::Integer(integer)) => Ok(*integer as f32),
        Some(Value::UserData(_)) => Ok(0.0),
        Some(other) => Err(DatatypeError::UnexpectedType {
            expected: "a number",
            found: other.type_name(),
        }),
    }
}

/// Installs the vector constructor tables.
pub(super) fn register(lua: &Lua) -> mlua::Result<()> {
    register_vector3(lua)?;
    register_vector2(lua)?;
    register_int16(lua)?;
    Ok(())
}

impl UserData for LuaType<Vector3> {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(MetaMethod::Type, "Vector3");
        fields.add_field_method_get("X", |_, vector| Ok(vector.x));
        fields.add_field_method_get("Y", |_, vector| Ok(vector.y));
        fields.add_field_method_get("Z", |_, vector| Ok(vector.z));
        fields.add_field_method_get("x", |_, vector| Ok(vector.x));
        fields.add_field_method_get("y", |_, vector| Ok(vector.y));
        fields.add_field_method_get("z", |_, vector| Ok(vector.z));
        fields.add_field_method_get("Magnitude", |_, vector| Ok(vector.magnitude()));
        fields.add_field_method_get("magnitude", |_, vector| Ok(vector.magnitude()));
        fields.add_field_method_get("Unit", |_, vector| Ok(LuaType(vector.unit())));
        fields.add_field_method_get("unit", |_, vector| Ok(LuaType(vector.unit())));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, vector, ()| {
            Ok(components(&[vector.x, vector.y, vector.z]))
        });
        methods.add_meta_function(MetaMethod::Eq, |_, (left, right): (Value, Value)| {
            Ok(eq_pair::<Vector3>(&left, &right))
        });
        methods.add_meta_function(MetaMethod::Add, |_, (left, right): (Value, Value)| {
            Ok(LuaType(vector3_add(&left, &right)?))
        });
        methods.add_meta_function(MetaMethod::Sub, |_, (left, right): (Value, Value)| {
            Ok(LuaType(vector3_sub(&left, &right)?))
        });
        methods.add_meta_function(MetaMethod::Mul, |_, (left, right): (Value, Value)| {
            Ok(LuaType(vector3_mul(&left, &right)?))
        });
        methods.add_meta_function(MetaMethod::Div, |_, (left, right): (Value, Value)| {
            Ok(LuaType(vector3_div(&left, &right)?))
        });
        methods.add_meta_function(MetaMethod::IDiv, |_, (left, right): (Value, Value)| {
            Ok(LuaType(vector3_floor_div(&left, &right)?))
        });
        methods.add_meta_function(MetaMethod::Unm, |_, value: Value| {
            Ok(LuaType(-super::userdata::<Vector3>(&value, "Vector3")?))
        });

        methods.add_method("Abs", |_, vector, ()| Ok(LuaType(vector.abs())));
        methods.add_method("Ceil", |_, vector, ()| Ok(LuaType(vector.ceil())));
        methods.add_method("Floor", |_, vector, ()| Ok(LuaType(vector.floor())));
        methods.add_method("Sign", |_, vector, ()| Ok(LuaType(vector.sign())));
        methods.add_method("Dot", |_, vector, other: Value| {
            Ok(vector.dot(super::userdata::<Vector3>(&other, "Vector3")?))
        });
        methods.add_method("Cross", |_, vector, other: Value| {
            Ok(LuaType(
                vector.cross(super::userdata::<Vector3>(&other, "Vector3")?),
            ))
        });
        methods.add_method("Angle", |_, vector, args: Variadic<Value>| {
            let other = required_userdata::<Vector3>(&args, 0, "Vector3", "Vector3.Angle")?;
            match args.get(1) {
                None | Some(Value::Nil) => Ok(vector.angle(other)),
                Some(axis) => Ok(vector.angle_signed(other, super::userdata(axis, "Vector3")?)),
            }
        });
        methods.add_method("FuzzyEq", |_, vector, args: Variadic<Value>| {
            let other = required_userdata::<Vector3>(&args, 0, "Vector3", "Vector3.FuzzyEq")?;
            let epsilon = number_at(&args, 1, Vector3::FUZZY_EPSILON)?;
            Ok(vector.fuzzy_eq_with(other, epsilon))
        });
        methods.add_method("isClose", |_, vector, args: Variadic<Value>| {
            let other = required_userdata::<Vector3>(&args, 0, "Vector3", "Vector3.isClose")?;
            let epsilon = number_at(&args, 1, Vector3::FUZZY_EPSILON)?;
            Ok(vector.fuzzy_eq_with(other, epsilon))
        });
        methods.add_method("Lerp", |_, vector, args: Variadic<Value>| {
            let goal = required_userdata::<Vector3>(&args, 0, "Vector3", "Vector3.Lerp")?;
            let alpha = required_number(&args, 1, "Vector3.Lerp")?;
            Ok(LuaType(vector.lerp(goal, alpha)))
        });
        methods.add_method("lerp", |_, vector, args: Variadic<Value>| {
            let goal = required_userdata::<Vector3>(&args, 0, "Vector3", "Vector3.lerp")?;
            let alpha = required_number(&args, 1, "Vector3.lerp")?;
            Ok(LuaType(vector.lerp(goal, alpha)))
        });
        methods.add_method("Max", |_, vector, args: Variadic<Value>| {
            Ok(LuaType(fold_vectors(vector.0, &args, Vector3::max)?))
        });
        methods.add_method("Min", |_, vector, args: Variadic<Value>| {
            Ok(LuaType(fold_vectors(vector.0, &args, Vector3::min)?))
        });
    }
}

fn fold_vectors(
    mut vector: Vector3,
    args: &[Value],
    operation: fn(Vector3, Vector3) -> Vector3,
) -> DataTypeResult<Vector3> {
    for value in args {
        vector = operation(vector, super::userdata::<Vector3>(value, "Vector3")?);
    }
    Ok(vector)
}

impl UserData for LuaType<Vector2> {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(MetaMethod::Type, "Vector2");
        fields.add_field_method_get("X", |_, vector| Ok(vector.x));
        fields.add_field_method_get("Y", |_, vector| Ok(vector.y));
        fields.add_field_method_get("x", |_, vector| Ok(vector.x));
        fields.add_field_method_get("y", |_, vector| Ok(vector.y));
        fields.add_field_method_get("Magnitude", |_, vector| Ok(vector.magnitude()));
        fields.add_field_method_get("magnitude", |_, vector| Ok(vector.magnitude()));
        fields.add_field_method_get("Unit", |_, vector| Ok(LuaType(vector.unit())));
        fields.add_field_method_get("unit", |_, vector| Ok(LuaType(vector.unit())));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, vector, ()| {
            Ok(components(&[vector.x, vector.y]))
        });
        methods.add_meta_function(MetaMethod::Eq, |_, (left, right): (Value, Value)| {
            Ok(eq_pair::<Vector2>(&left, &right))
        });
        methods.add_meta_function(MetaMethod::Add, |_, (left, right): (Value, Value)| {
            Ok(LuaType(vector2_add(&left, &right)?))
        });
        methods.add_meta_function(MetaMethod::Sub, |_, (left, right): (Value, Value)| {
            Ok(LuaType(vector2_sub(&left, &right)?))
        });
        methods.add_meta_function(MetaMethod::Mul, |_, (left, right): (Value, Value)| {
            Ok(LuaType(vector2_mul(&left, &right)?))
        });
        methods.add_meta_function(MetaMethod::Div, |_, (left, right): (Value, Value)| {
            Ok(LuaType(vector2_div(&left, &right)?))
        });
        methods.add_meta_function(MetaMethod::IDiv, |_, (left, right): (Value, Value)| {
            Ok(LuaType(vector2_floor_div(&left, &right)?))
        });
        methods.add_meta_function(MetaMethod::Unm, |_, value: Value| {
            Ok(LuaType(-super::userdata::<Vector2>(&value, "Vector2")?))
        });

        methods.add_method("Abs", |_, vector, ()| Ok(LuaType(vector.abs())));
        methods.add_method("Ceil", |_, vector, ()| Ok(LuaType(vector.ceil())));
        methods.add_method("Floor", |_, vector, ()| Ok(LuaType(vector.floor())));
        methods.add_method("Sign", |_, vector, ()| Ok(LuaType(vector.sign())));
        methods.add_method("Dot", |_, vector, other: Value| {
            Ok(vector.dot(super::userdata::<Vector2>(&other, "Vector2")?))
        });
        methods.add_method("Cross", |_, vector, other: Value| {
            Ok(vector.cross(super::userdata::<Vector2>(&other, "Vector2")?))
        });
        methods.add_method("Angle", |_, vector, args: Variadic<Value>| {
            let other = required_userdata::<Vector2>(&args, 0, "Vector2", "Vector2.Angle")?;
            if super::truthy(args.get(1)) {
                Ok(vector.angle_signed(other))
            } else {
                Ok(vector.angle(other))
            }
        });
        methods.add_method("FuzzyEq", |_, vector, args: Variadic<Value>| {
            let other = required_userdata::<Vector2>(&args, 0, "Vector2", "Vector2.FuzzyEq")?;
            let epsilon = number_at(&args, 1, Vector2::FUZZY_EPSILON)?;
            Ok(vector.fuzzy_eq_with(other, epsilon))
        });
        methods.add_method("Lerp", |_, vector, args: Variadic<Value>| {
            let goal = required_userdata::<Vector2>(&args, 0, "Vector2", "Vector2.Lerp")?;
            let alpha = required_number(&args, 1, "Vector2.Lerp")?;
            Ok(LuaType(vector.lerp(goal, alpha)))
        });
        methods.add_method("lerp", |_, vector, args: Variadic<Value>| {
            let goal = required_userdata::<Vector2>(&args, 0, "Vector2", "Vector2.lerp")?;
            let alpha = required_number(&args, 1, "Vector2.lerp")?;
            Ok(LuaType(vector.lerp(goal, alpha)))
        });
        methods.add_method("Max", |_, vector, args: Variadic<Value>| {
            let mut vector = vector.0;
            for value in args.iter() {
                vector = vector.max(super::userdata::<Vector2>(value, "Vector2")?);
            }
            Ok(LuaType(vector))
        });
        methods.add_method("Min", |_, vector, args: Variadic<Value>| {
            let mut vector = vector.0;
            for value in args.iter() {
                vector = vector.min(super::userdata::<Vector2>(value, "Vector2")?);
            }
            Ok(LuaType(vector))
        });
    }
}

impl UserData for LuaType<Vector2int16> {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(MetaMethod::Type, "Vector2int16");
        fields.add_field_method_get("X", |_, vector| Ok(vector.x));
        fields.add_field_method_get("Y", |_, vector| Ok(vector.y));
        fields.add_field_method_get("x", |_, vector| Ok(vector.x));
        fields.add_field_method_get("y", |_, vector| Ok(vector.y));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, vector, ()| {
            Ok(components(&[f32::from(vector.x), f32::from(vector.y)]))
        });
        methods.add_meta_function(MetaMethod::Eq, |_, (left, right): (Value, Value)| {
            Ok(eq_pair::<Vector2int16>(&left, &right))
        });
        methods.add_meta_function(MetaMethod::Add, |_, (left, right): (Value, Value)| {
            let left = super::userdata::<Vector2int16>(&left, "Vector2int16")?;
            let right = super::userdata::<Vector2int16>(&right, "Vector2int16")?;
            Ok(LuaType(left + right))
        });
        methods.add_meta_function(MetaMethod::Sub, |_, (left, right): (Value, Value)| {
            let left = super::userdata::<Vector2int16>(&left, "Vector2int16")?;
            let right = super::userdata::<Vector2int16>(&right, "Vector2int16")?;
            Ok(LuaType(left - right))
        });
        methods.add_meta_function(MetaMethod::Mul, |lua, (left, right): (Value, Value)| {
            int16_multiply(lua, &left, &right)
        });
        methods.add_meta_function(MetaMethod::Div, |lua, (left, right): (Value, Value)| {
            int16_divide(lua, &left, &right)
        });
    }
}

impl UserData for LuaType<Vector3int16> {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(MetaMethod::Type, "Vector3int16");
        fields.add_field_method_get("X", |_, vector| Ok(vector.x));
        fields.add_field_method_get("Y", |_, vector| Ok(vector.y));
        fields.add_field_method_get("Z", |_, vector| Ok(vector.z));
        fields.add_field_method_get("x", |_, vector| Ok(vector.x));
        fields.add_field_method_get("y", |_, vector| Ok(vector.y));
        fields.add_field_method_get("z", |_, vector| Ok(vector.z));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, vector, ()| {
            Ok(components(&[
                f32::from(vector.x),
                f32::from(vector.y),
                f32::from(vector.z),
            ]))
        });
        methods.add_meta_function(MetaMethod::Eq, |_, (left, right): (Value, Value)| {
            Ok(eq_pair::<Vector3int16>(&left, &right))
        });
        methods.add_meta_function(MetaMethod::Add, |_, (left, right): (Value, Value)| {
            let left = super::userdata::<Vector3int16>(&left, "Vector3int16")?;
            let right = super::userdata::<Vector3int16>(&right, "Vector3int16")?;
            Ok(LuaType(left + right))
        });
        methods.add_meta_function(MetaMethod::Sub, |_, (left, right): (Value, Value)| {
            let left = super::userdata::<Vector3int16>(&left, "Vector3int16")?;
            let right = super::userdata::<Vector3int16>(&right, "Vector3int16")?;
            Ok(LuaType(left - right))
        });
        methods.add_meta_function(MetaMethod::Mul, |lua, (left, right): (Value, Value)| {
            int16_multiply(lua, &left, &right)
        });
        methods.add_meta_function(MetaMethod::Div, |lua, (left, right): (Value, Value)| {
            int16_divide(lua, &left, &right)
        });
    }
}

fn int16_multiply(lua: &Lua, left: &Value, right: &Value) -> mlua::Result<AnyUserData> {
    if let Value::UserData(userdata) = left
        && userdata.is::<LuaType<Vector2int16>>()
    {
        let vector = super::userdata::<Vector2int16>(left, "Vector2int16")?;
        if let Value::UserData(other) = right
            && other.is::<LuaType<Vector2int16>>()
        {
            return create_userdata(
                lua,
                vector * super::userdata::<Vector2int16>(right, "Vector2int16")?,
            );
        }
        return match right {
            Value::Number(_) | Value::Integer(_) => {
                create_userdata(lua, vector.mul(number(right)?))
            }
            _ => Err(DatatypeError::UnsupportedOperand {
                operation: "Vector2int16 multiplication",
                found: describe(right),
            }
            .into()),
        };
    }
    if let Value::UserData(userdata) = right
        && userdata.is::<LuaType<Vector2int16>>()
    {
        let vector = super::userdata::<Vector2int16>(right, "Vector2int16")?;
        return match left {
            Value::Number(_) | Value::Integer(_) => create_userdata(lua, vector.mul(number(left)?)),
            _ => Err(DatatypeError::UnsupportedOperand {
                operation: "Vector2int16 multiplication",
                found: describe(left),
            }
            .into()),
        };
    }
    if let Value::UserData(userdata) = left
        && userdata.is::<LuaType<Vector3int16>>()
    {
        let vector = super::userdata::<Vector3int16>(left, "Vector3int16")?;
        if let Value::UserData(other) = right
            && other.is::<LuaType<Vector3int16>>()
        {
            return create_userdata(
                lua,
                vector * super::userdata::<Vector3int16>(right, "Vector3int16")?,
            );
        }
        return match right {
            Value::Number(_) | Value::Integer(_) => {
                create_userdata(lua, vector.mul(number(right)?))
            }
            _ => Err(DatatypeError::UnsupportedOperand {
                operation: "Vector3int16 multiplication",
                found: describe(right),
            }
            .into()),
        };
    }
    if let Value::UserData(userdata) = right
        && userdata.is::<LuaType<Vector3int16>>()
    {
        let vector = super::userdata::<Vector3int16>(right, "Vector3int16")?;
        return match left {
            Value::Number(_) | Value::Integer(_) => create_userdata(lua, vector.mul(number(left)?)),
            _ => Err(DatatypeError::UnsupportedOperand {
                operation: "Vector3int16 multiplication",
                found: describe(left),
            }
            .into()),
        };
    }
    Err(DatatypeError::UnsupportedOperand {
        operation: "int16 vector multiplication",
        found: describe(left),
    }
    .into())
}

fn int16_divide(lua: &Lua, left: &Value, right: &Value) -> mlua::Result<AnyUserData> {
    if let Value::UserData(userdata) = left
        && userdata.is::<LuaType<Vector2int16>>()
    {
        let vector = super::userdata::<Vector2int16>(left, "Vector2int16")?;
        if let Value::UserData(other) = right
            && other.is::<LuaType<Vector2int16>>()
        {
            let rhs = super::userdata::<Vector2int16>(right, "Vector2int16")?;
            if rhs.x == 0 || rhs.y == 0 {
                return Err(DatatypeError::InvalidArgument(
                    "attempt to divide a Vector2int16 by zero".into(),
                )
                .into());
            }
            return create_userdata(lua, vector / rhs);
        }
        return match right {
            Value::Number(_) | Value::Integer(_) => {
                let scalar = number(right)?;
                if scalar == 0.0 {
                    return Err(DatatypeError::InvalidArgument(
                        "attempt to divide a Vector2int16 by zero".into(),
                    )
                    .into());
                }
                create_userdata(lua, vector / scalar)
            }
            _ => Err(DatatypeError::UnsupportedOperand {
                operation: "Vector2int16 division",
                found: describe(right),
            }
            .into()),
        };
    }
    if let Value::UserData(userdata) = left
        && userdata.is::<LuaType<Vector3int16>>()
    {
        let vector = super::userdata::<Vector3int16>(left, "Vector3int16")?;
        if let Value::UserData(other) = right
            && other.is::<LuaType<Vector3int16>>()
        {
            let rhs = super::userdata::<Vector3int16>(right, "Vector3int16")?;
            if rhs.x == 0 || rhs.y == 0 || rhs.z == 0 {
                return Err(DatatypeError::InvalidArgument(
                    "attempt to divide a Vector3int16 by zero".into(),
                )
                .into());
            }
            return create_userdata(lua, vector / rhs);
        }
        return match right {
            Value::Number(_) | Value::Integer(_) => {
                let scalar = number(right)?;
                if scalar == 0.0 {
                    return Err(DatatypeError::InvalidArgument(
                        "attempt to divide a Vector3int16 by zero".into(),
                    )
                    .into());
                }
                create_userdata(lua, vector / scalar)
            }
            _ => Err(DatatypeError::UnsupportedOperand {
                operation: "Vector3int16 division",
                found: describe(right),
            }
            .into()),
        };
    }
    Err(DatatypeError::UnsupportedOperand {
        operation: "int16 vector division",
        found: describe(left),
    }
    .into())
}

/// A numeric operand of vector arithmetic: a vector or a plain number.
enum VectorOperand3 {
    Vector(Vector3),
    Scalar(f32),
}

fn operand3(value: &Value) -> DataTypeResult<VectorOperand3> {
    match value {
        Value::UserData(userdata) if userdata.is::<LuaType<Vector3>>() => Ok(
            VectorOperand3::Vector(super::userdata::<Vector3>(value, "Vector3")?),
        ),
        // Compiled application modules carry constants as Luau's native
        // `vector` type; arithmetic accepts them as Vector3.
        Value::Vector(vector) => Ok(VectorOperand3::Vector(Vector3::new(
            vector.x(),
            vector.y(),
            vector.z(),
        ))),
        Value::Number(_) | Value::Integer(_) => Ok(VectorOperand3::Scalar(number(value)?)),
        other => Err(DatatypeError::UnsupportedOperand {
            operation: "Vector3 arithmetic",
            found: describe(other),
        }),
    }
}

fn vector3_add(left: &Value, right: &Value) -> DataTypeResult<Vector3> {
    Ok(match (operand3(left)?, operand3(right)?) {
        (VectorOperand3::Vector(left), VectorOperand3::Vector(right)) => left + right,
        (VectorOperand3::Vector(left), VectorOperand3::Scalar(right)) => left + right,
        (VectorOperand3::Scalar(left), VectorOperand3::Vector(right)) => left + right,
        (VectorOperand3::Scalar(_), VectorOperand3::Scalar(_)) => {
            return Err(scalar_pair_error("Vector3 addition"));
        }
    })
}

fn vector3_sub(left: &Value, right: &Value) -> DataTypeResult<Vector3> {
    Ok(match (operand3(left)?, operand3(right)?) {
        (VectorOperand3::Vector(left), VectorOperand3::Vector(right)) => left - right,
        (VectorOperand3::Vector(left), VectorOperand3::Scalar(right)) => left - right,
        (VectorOperand3::Scalar(left), VectorOperand3::Vector(right)) => left - right,
        (VectorOperand3::Scalar(_), VectorOperand3::Scalar(_)) => {
            return Err(scalar_pair_error("Vector3 subtraction"));
        }
    })
}

fn vector3_mul(left: &Value, right: &Value) -> DataTypeResult<Vector3> {
    Ok(match (operand3(left)?, operand3(right)?) {
        (VectorOperand3::Vector(left), VectorOperand3::Vector(right)) => left * right,
        (VectorOperand3::Vector(left), VectorOperand3::Scalar(right)) => left * right,
        (VectorOperand3::Scalar(left), VectorOperand3::Vector(right)) => left * right,
        (VectorOperand3::Scalar(_), VectorOperand3::Scalar(_)) => {
            return Err(scalar_pair_error("Vector3 multiplication"));
        }
    })
}

fn vector3_div(left: &Value, right: &Value) -> DataTypeResult<Vector3> {
    Ok(match (operand3(left)?, operand3(right)?) {
        (VectorOperand3::Vector(left), VectorOperand3::Vector(right)) => left / right,
        (VectorOperand3::Vector(left), VectorOperand3::Scalar(right)) => left / right,
        (VectorOperand3::Scalar(left), VectorOperand3::Vector(right)) => {
            Vector3::new(left / right.x, left / right.y, left / right.z)
        }
        (VectorOperand3::Scalar(_), VectorOperand3::Scalar(_)) => {
            return Err(scalar_pair_error("Vector3 division"));
        }
    })
}

fn vector3_floor_div(left: &Value, right: &Value) -> DataTypeResult<Vector3> {
    Ok(match (operand3(left)?, operand3(right)?) {
        (VectorOperand3::Vector(left), VectorOperand3::Vector(right)) => left.floor_div(right),
        (VectorOperand3::Vector(left), VectorOperand3::Scalar(right)) => {
            left.floor_div_scalar(right)
        }
        (VectorOperand3::Scalar(left), VectorOperand3::Vector(right)) => Vector3::new(
            (left / right.x).floor(),
            (left / right.y).floor(),
            (left / right.z).floor(),
        ),
        (VectorOperand3::Scalar(_), VectorOperand3::Scalar(_)) => {
            return Err(scalar_pair_error("Vector3 floor division"));
        }
    })
}

enum VectorOperand2 {
    Vector(Vector2),
    Scalar(f32),
}

fn operand2(value: &Value) -> DataTypeResult<VectorOperand2> {
    match value {
        Value::UserData(userdata) if userdata.is::<LuaType<Vector2>>() => Ok(
            VectorOperand2::Vector(super::userdata::<Vector2>(value, "Vector2")?),
        ),
        Value::Number(_) | Value::Integer(_) => Ok(VectorOperand2::Scalar(number(value)?)),
        other => Err(DatatypeError::UnsupportedOperand {
            operation: "Vector2 arithmetic",
            found: describe(other),
        }),
    }
}

fn vector2_add(left: &Value, right: &Value) -> DataTypeResult<Vector2> {
    Ok(match (operand2(left)?, operand2(right)?) {
        (VectorOperand2::Vector(left), VectorOperand2::Vector(right)) => left + right,
        (VectorOperand2::Vector(left), VectorOperand2::Scalar(right)) => left + right,
        (VectorOperand2::Scalar(left), VectorOperand2::Vector(right)) => left + right,
        (VectorOperand2::Scalar(_), VectorOperand2::Scalar(_)) => {
            return Err(scalar_pair_error("Vector2 addition"));
        }
    })
}

fn vector2_sub(left: &Value, right: &Value) -> DataTypeResult<Vector2> {
    Ok(match (operand2(left)?, operand2(right)?) {
        (VectorOperand2::Vector(left), VectorOperand2::Vector(right)) => left - right,
        (VectorOperand2::Vector(left), VectorOperand2::Scalar(right)) => left - right,
        (VectorOperand2::Scalar(left), VectorOperand2::Vector(right)) => left - right,
        (VectorOperand2::Scalar(_), VectorOperand2::Scalar(_)) => {
            return Err(scalar_pair_error("Vector2 subtraction"));
        }
    })
}

fn vector2_mul(left: &Value, right: &Value) -> DataTypeResult<Vector2> {
    Ok(match (operand2(left)?, operand2(right)?) {
        (VectorOperand2::Vector(left), VectorOperand2::Vector(right)) => left * right,
        (VectorOperand2::Vector(left), VectorOperand2::Scalar(right)) => left * right,
        (VectorOperand2::Scalar(left), VectorOperand2::Vector(right)) => left * right,
        (VectorOperand2::Scalar(_), VectorOperand2::Scalar(_)) => {
            return Err(scalar_pair_error("Vector2 multiplication"));
        }
    })
}

fn vector2_div(left: &Value, right: &Value) -> DataTypeResult<Vector2> {
    Ok(match (operand2(left)?, operand2(right)?) {
        (VectorOperand2::Vector(left), VectorOperand2::Vector(right)) => left / right,
        (VectorOperand2::Vector(left), VectorOperand2::Scalar(right)) => left / right,
        (VectorOperand2::Scalar(left), VectorOperand2::Vector(right)) => {
            Vector2::new(left / right.x, left / right.y)
        }
        (VectorOperand2::Scalar(_), VectorOperand2::Scalar(_)) => {
            return Err(scalar_pair_error("Vector2 division"));
        }
    })
}

fn vector2_floor_div(left: &Value, right: &Value) -> DataTypeResult<Vector2> {
    Ok(match (operand2(left)?, operand2(right)?) {
        (VectorOperand2::Vector(left), VectorOperand2::Vector(right)) => {
            Vector2::new((left.x / right.x).floor(), (left.y / right.y).floor())
        }
        (VectorOperand2::Vector(left), VectorOperand2::Scalar(right)) => {
            Vector2::new((left.x / right).floor(), (left.y / right).floor())
        }
        (VectorOperand2::Scalar(left), VectorOperand2::Vector(right)) => {
            Vector2::new((left / right.x).floor(), (left / right.y).floor())
        }
        (VectorOperand2::Scalar(_), VectorOperand2::Scalar(_)) => {
            return Err(scalar_pair_error("Vector2 floor division"));
        }
    })
}

fn scalar_pair_error(operation: &'static str) -> DatatypeError {
    DatatypeError::UnsupportedOperand {
        operation,
        found: "number".into(),
    }
}

fn register_vector3(lua: &Lua) -> mlua::Result<()> {
    let table = lua.create_table()?;
    table.set(
        "new",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            create_userdata(
                lua,
                Vector3::new(
                    component(&args, 0)?,
                    component(&args, 1)?,
                    component(&args, 2)?,
                ),
            )
        })?,
    )?;
    table.set("zero", create_userdata(lua, Vector3::ZERO)?)?;
    table.set("one", create_userdata(lua, Vector3::ONE)?)?;
    table.set("xAxis", create_userdata(lua, Vector3::X_AXIS)?)?;
    table.set("yAxis", create_userdata(lua, Vector3::Y_AXIS)?)?;
    table.set("zAxis", create_userdata(lua, Vector3::Z_AXIS)?)?;
    table.set(
        "FromAxis",
        lua.create_function(|lua, name: Value| -> mlua::Result<AnyUserData> {
            let text = super::string(&name)?;
            let axis = super::axis(&text).ok_or_else(|| {
                DatatypeError::InvalidArgument(format!("unknown Axis name {text:?}"))
            })?;
            create_userdata(
                lua,
                match axis {
                    Axis::X => Vector3::X_AXIS,
                    Axis::Y => Vector3::Y_AXIS,
                    Axis::Z => Vector3::Z_AXIS,
                },
            )
        })?,
    )?;
    table.set(
        "FromNormalId",
        lua.create_function(|lua, name: Value| -> mlua::Result<AnyUserData> {
            let text = super::string(&name)?;
            let normal = super::normal_id(&text).ok_or_else(|| {
                DatatypeError::InvalidArgument(format!("unknown NormalId name {text:?}"))
            })?;
            create_userdata(lua, normal_vector(normal))
        })?,
    )?;
    table.set("fromAxis", table.get::<Value>("FromAxis")?)?;
    table.set("fromNormalId", table.get::<Value>("FromNormalId")?)?;
    table.set(
        "max",
        lua.create_function(|_, args: Variadic<Value>| {
            Ok(LuaType(static_fold_vectors(
                &args,
                "Vector3.max",
                Vector3::max,
            )?))
        })?,
    )?;
    table.set(
        "min",
        lua.create_function(|_, args: Variadic<Value>| {
            Ok(LuaType(static_fold_vectors(
                &args,
                "Vector3.min",
                Vector3::min,
            )?))
        })?,
    )?;
    lua.globals().set("Vector3", table)
}

fn normal_vector(normal: NormalId) -> Vector3 {
    match normal {
        NormalId::Right => Vector3::X_AXIS,
        NormalId::Left => -Vector3::X_AXIS,
        NormalId::Top => Vector3::Y_AXIS,
        NormalId::Bottom => -Vector3::Y_AXIS,
        NormalId::Back => Vector3::Z_AXIS,
        NormalId::Front => -Vector3::Z_AXIS,
    }
}

fn static_fold_vectors(
    args: &[Value],
    call: &'static str,
    operation: fn(Vector3, Vector3) -> Vector3,
) -> mlua::Result<Vector3> {
    let mut iter = args.iter();
    let first = iter
        .next()
        .ok_or_else(|| DatatypeError::InvalidArgument(format!("{call} requires a Vector3")))?;
    let mut result = super::userdata::<Vector3>(first, "Vector3")?;
    for value in iter {
        result = operation(result, super::userdata::<Vector3>(value, "Vector3")?);
    }
    Ok(result)
}

fn register_vector2(lua: &Lua) -> mlua::Result<()> {
    let table = lua.create_table()?;
    table.set(
        "new",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            create_userdata(
                lua,
                Vector2::new(component(&args, 0)?, component(&args, 1)?),
            )
        })?,
    )?;
    table.set("zero", create_userdata(lua, Vector2::ZERO)?)?;
    table.set("one", create_userdata(lua, Vector2::ONE)?)?;
    table.set("xAxis", create_userdata(lua, Vector2::X_AXIS)?)?;
    table.set("yAxis", create_userdata(lua, Vector2::Y_AXIS)?)?;
    table.set(
        "max",
        lua.create_function(
            |_, args: Variadic<Value>| -> mlua::Result<LuaType<Vector2>> {
                let mut iter = args.iter();
                let first = iter.next().ok_or_else(|| {
                    DatatypeError::InvalidArgument("Vector2.max requires a Vector2".into())
                })?;
                let mut result = super::userdata::<Vector2>(first, "Vector2")?;
                for value in iter {
                    result = result.max(super::userdata::<Vector2>(value, "Vector2")?);
                }
                Ok(LuaType(result))
            },
        )?,
    )?;
    table.set(
        "min",
        lua.create_function(
            |_, args: Variadic<Value>| -> mlua::Result<LuaType<Vector2>> {
                let mut iter = args.iter();
                let first = iter.next().ok_or_else(|| {
                    DatatypeError::InvalidArgument("Vector2.min requires a Vector2".into())
                })?;
                let mut result = super::userdata::<Vector2>(first, "Vector2")?;
                for value in iter {
                    result = result.min(super::userdata::<Vector2>(value, "Vector2")?);
                }
                Ok(LuaType(result))
            },
        )?,
    )?;
    lua.globals().set("Vector2", table)
}

fn register_int16(lua: &Lua) -> mlua::Result<()> {
    let vector2 = lua.create_table()?;
    vector2.set(
        "new",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            create_userdata(
                lua,
                Vector2int16::from_f32(component(&args, 0)?, component(&args, 1)?),
            )
        })?,
    )?;
    lua.globals().set("Vector2int16", vector2)?;

    let vector3 = lua.create_table()?;
    vector3.set(
        "new",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            create_userdata(
                lua,
                Vector3int16::from_f32(
                    component(&args, 0)?,
                    component(&args, 1)?,
                    component(&args, 2)?,
                ),
            )
        })?,
    )?;
    lua.globals().set("Vector3int16", vector3)
}
