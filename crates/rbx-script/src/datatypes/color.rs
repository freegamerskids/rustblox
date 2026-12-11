//! `Color3` and `BrickColor` bindings.

use mlua::{
    AnyUserData, Lua, MetaMethod, UserData, UserDataFields, UserDataMethods, Value, Variadic,
};
use rbx_math::{BrickColor, Color3};

use super::{
    DataTypeResult, DatatypeError, LuaType, components, create_userdata, describe, eq_pair, number,
    number_at, required_number,
};

/// Installs the `Color3` and `BrickColor` constructor tables.
pub(super) fn register(lua: &Lua) -> mlua::Result<()> {
    register_color3(lua)?;
    register_brick_color(lua)
}

impl UserData for LuaType<Color3> {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(MetaMethod::Type, "Color3");
        fields.add_field_method_get("R", |_, color| Ok(color.r));
        fields.add_field_method_get("G", |_, color| Ok(color.g));
        fields.add_field_method_get("B", |_, color| Ok(color.b));
        fields.add_field_method_get("r", |_, color| Ok(color.r));
        fields.add_field_method_get("g", |_, color| Ok(color.g));
        fields.add_field_method_get("b", |_, color| Ok(color.b));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, color, ()| {
            Ok(components(&[color.r, color.g, color.b]))
        });
        methods.add_meta_function(MetaMethod::Eq, |_, (left, right): (Value, Value)| {
            Ok(eq_pair::<Color3>(&left, &right))
        });
        methods.add_meta_function(MetaMethod::Add, |_, (left, right): (Value, Value)| {
            Ok(LuaType(color_add(&left, &right)?))
        });
        methods.add_meta_function(MetaMethod::Sub, |_, (left, right): (Value, Value)| {
            Ok(LuaType(color_sub(&left, &right)?))
        });
        methods.add_meta_function(MetaMethod::Mul, |_, (left, right): (Value, Value)| {
            Ok(LuaType(color_mul(&left, &right)?))
        });
        methods.add_meta_function(MetaMethod::Div, |_, (left, right): (Value, Value)| {
            Ok(LuaType(color_div(&left, &right)?))
        });

        methods.add_method("ToHSV", |_, color, ()| Ok(color.to_hsv()));
        methods.add_method("ToHex", |_, color, ()| Ok(color.to_hex()));
        methods.add_method("Lerp", |_, color, args: Variadic<Value>| {
            let goal = super::required_userdata::<Color3>(&args, 0, "Color3", "Color3.Lerp")?;
            let alpha = required_number(&args, 1, "Color3.Lerp")?;
            Ok(LuaType(color.lerp(goal, alpha)))
        });
        methods.add_method("lerp", |_, color, args: Variadic<Value>| {
            let goal = super::required_userdata::<Color3>(&args, 0, "Color3", "Color3.lerp")?;
            let alpha = required_number(&args, 1, "Color3.lerp")?;
            Ok(LuaType(color.lerp(goal, alpha)))
        });
    }
}

impl UserData for LuaType<BrickColor> {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(MetaMethod::Type, "BrickColor");
        fields.add_field_method_get("Number", |_, color| Ok(color.number));
        fields.add_field_method_get("Name", |_, color| Ok(color.name()));
        fields.add_field_method_get("Color", |lua, color| create_userdata(lua, color.color()));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, color, ()| Ok(color.name()));
        methods.add_meta_function(MetaMethod::Eq, |_, (left, right): (Value, Value)| {
            Ok(eq_pair::<BrickColor>(&left, &right))
        });
    }
}

fn register_color3(lua: &Lua) -> mlua::Result<()> {
    let table = lua.create_table()?;
    table.set(
        "new",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            create_userdata(
                lua,
                Color3::new(
                    number_at(&args, 0, 0.0)?,
                    number_at(&args, 1, 0.0)?,
                    number_at(&args, 2, 0.0)?,
                ),
            )
        })?,
    )?;
    table.set(
        "fromRGB",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            create_userdata(
                lua,
                Color3::from_rgb(
                    number_at(&args, 0, 0.0)?,
                    number_at(&args, 1, 0.0)?,
                    number_at(&args, 2, 0.0)?,
                ),
            )
        })?,
    )?;
    table.set(
        "fromHSV",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            create_userdata(
                lua,
                Color3::from_hsv(
                    number_at(&args, 0, 0.0)?,
                    number_at(&args, 1, 0.0)?,
                    number_at(&args, 2, 0.0)?,
                ),
            )
        })?,
    )?;
    table.set(
        "fromHex",
        lua.create_function(|lua, value: Value| -> mlua::Result<AnyUserData> {
            let text = super::string(&value)?;
            let color = Color3::from_hex(&text)
                .map_err(|error| DatatypeError::InvalidArgument(error.to_string()))?;
            create_userdata(lua, color)
        })?,
    )?;
    lua.globals().set("Color3", table)
}

fn register_brick_color(lua: &Lua) -> mlua::Result<()> {
    let table = lua.create_table()?;
    table.set(
        "new",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            let color = match args.len() {
                0 => BrickColor::from_name("White").expect("White is a BrickColor"),
                1 => match &args[0] {
                    Value::String(_) => {
                        let name = super::string(&args[0])?;
                        BrickColor::from_name(&name).ok_or_else(|| {
                            DatatypeError::InvalidArgument(format!(
                                "unknown BrickColor name {name:?}"
                            ))
                        })?
                    }
                    Value::UserData(userdata) if userdata.is::<LuaType<Color3>>() => {
                        BrickColor::closest_color(super::userdata::<Color3>(&args[0], "Color3")?)
                    }
                    Value::Number(_) | Value::Integer(_) => {
                        let number = super::integer(&args[0])?;
                        let number = u16::try_from(number).map_err(|_| {
                            DatatypeError::InvalidArgument(
                                "BrickColor number is outside 0..=65535".into(),
                            )
                        })?;
                        BrickColor::from_number(number)
                    }
                    other => {
                        return Err(DatatypeError::UnexpectedUserData {
                            expected: "BrickColor, Color3, number or string",
                            found: describe(other),
                        }
                        .into());
                    }
                },
                3 => BrickColor::from_rgb(number(&args[0])?, number(&args[1])?, number(&args[2])?),
                count => {
                    return Err(DatatypeError::InvalidArgument(format!(
                        "BrickColor.new expects one or three arguments, found {count}"
                    ))
                    .into());
                }
            };
            create_userdata(lua, color)
        })?,
    )?;
    for name in [
        "White",
        "Black",
        "Neutral",
        "Gray",
        "DarkGray",
        "Red",
        "Bright red",
        "Dark red",
        "Blue",
        "Bright blue",
        "Dark blue",
        "Green",
        "Bright green",
        "Dark green",
        "Yellow",
        "Bright yellow",
        "Orange",
        "Brown",
        "Purple",
        "Pink",
        "Cyan",
    ] {
        if let Some(color) = BrickColor::from_name(name) {
            table.set(
                name,
                lua.create_function(move |lua, ()| create_userdata(lua, color))?,
            )?;
        }
    }
    table.set(
        "palette",
        lua.create_function(|lua, index: Value| -> mlua::Result<AnyUserData> {
            let index = super::integer(&index)?;
            let index = u8::try_from(index).map_err(|_| {
                DatatypeError::InvalidArgument("BrickColor palette index is outside 0..=255".into())
            })?;
            let color = BrickColor::palette(index).ok_or_else(|| {
                DatatypeError::InvalidArgument(format!(
                    "BrickColor palette index {index} is not in the Studio palette"
                ))
            })?;
            create_userdata(lua, color)
        })?,
    )?;
    lua.globals().set("BrickColor", table)
}

enum ColorOperand {
    Color(Color3),
    Scalar(f32),
}

fn operand(value: &Value) -> DataTypeResult<ColorOperand> {
    match value {
        Value::UserData(userdata) if userdata.is::<LuaType<Color3>>() => Ok(ColorOperand::Color(
            super::userdata::<Color3>(value, "Color3")?,
        )),
        Value::Number(_) | Value::Integer(_) => Ok(ColorOperand::Scalar(number(value)?)),
        other => Err(DatatypeError::UnsupportedOperand {
            operation: "Color3 arithmetic",
            found: describe(other),
        }),
    }
}

fn combine(left: ColorOperand, right: ColorOperand, operation: fn(f32, f32) -> f32) -> Color3 {
    let (red, green, blue) = match (left, right) {
        (ColorOperand::Color(left), ColorOperand::Color(right)) => (
            operation(left.r, right.r),
            operation(left.g, right.g),
            operation(left.b, right.b),
        ),
        (ColorOperand::Color(left), ColorOperand::Scalar(right)) => (
            operation(left.r, right),
            operation(left.g, right),
            operation(left.b, right),
        ),
        (ColorOperand::Scalar(left), ColorOperand::Color(right)) => (
            operation(left, right.r),
            operation(left, right.g),
            operation(left, right.b),
        ),
        (ColorOperand::Scalar(left), ColorOperand::Scalar(right)) => (
            operation(left, right),
            operation(left, right),
            operation(left, right),
        ),
    };
    Color3::new(red, green, blue)
}

fn color_add(left: &Value, right: &Value) -> mlua::Result<Color3> {
    Ok(combine(operand(left)?, operand(right)?, |left, right| {
        left + right
    }))
}

fn color_sub(left: &Value, right: &Value) -> mlua::Result<Color3> {
    Ok(combine(operand(left)?, operand(right)?, |left, right| {
        left - right
    }))
}

fn color_mul(left: &Value, right: &Value) -> mlua::Result<Color3> {
    Ok(combine(operand(left)?, operand(right)?, |left, right| {
        left * right
    }))
}

fn color_div(left: &Value, right: &Value) -> mlua::Result<Color3> {
    Ok(combine(operand(left)?, operand(right)?, |left, right| {
        left / right
    }))
}
