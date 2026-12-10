//! `UDim`, `UDim2` and `Rect` bindings.

use mlua::{
    AnyUserData, Lua, MetaMethod, UserData, UserDataFields, UserDataMethods, Value, Variadic,
};
use rbx_math::{Rect, UDim, UDim2, Vector2};

use super::{DatatypeError, LuaType, create_userdata, eq_pair, number_at, required_number};

/// Installs the `UDim`, `UDim2` and `Rect` constructor tables.
pub(super) fn register(lua: &Lua) -> mlua::Result<()> {
    register_udim(lua)?;
    register_udim2(lua)?;
    register_rect(lua)
}

impl UserData for LuaType<UDim> {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(MetaMethod::Type, "UDim");
        fields.add_field_method_get("Scale", |_, udim| Ok(udim.scale));
        fields.add_field_method_get("Offset", |_, udim| Ok(udim.offset));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, udim, ()| Ok(udim_text(udim.0)));
        methods.add_meta_function(MetaMethod::Eq, |_, (left, right): (Value, Value)| {
            Ok(eq_pair::<UDim>(&left, &right))
        });
        methods.add_meta_function(MetaMethod::Add, |_, (left, right): (Value, Value)| {
            Ok(LuaType(
                super::userdata::<UDim>(&left, "UDim")? + super::userdata::<UDim>(&right, "UDim")?,
            ))
        });
        methods.add_meta_function(MetaMethod::Sub, |_, (left, right): (Value, Value)| {
            Ok(LuaType(
                super::userdata::<UDim>(&left, "UDim")? - super::userdata::<UDim>(&right, "UDim")?,
            ))
        });
        methods.add_method("Lerp", |_, udim, args: Variadic<Value>| {
            let goal = super::required_userdata::<UDim>(&args, 0, "UDim", "UDim.Lerp")?;
            let alpha = required_number(&args, 1, "UDim.Lerp")?;
            Ok(LuaType(udim.lerp(goal, alpha)))
        });
        methods.add_method("lerp", |_, udim, args: Variadic<Value>| {
            let goal = super::required_userdata::<UDim>(&args, 0, "UDim", "UDim.lerp")?;
            let alpha = required_number(&args, 1, "UDim.lerp")?;
            Ok(LuaType(udim.lerp(goal, alpha)))
        });
    }
}

impl UserData for LuaType<UDim2> {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(MetaMethod::Type, "UDim2");
        fields.add_field_method_get("X", |lua, udim| create_userdata(lua, udim.x));
        fields.add_field_method_get("Y", |lua, udim| create_userdata(lua, udim.y));
        fields.add_field_method_get("Width", |lua, udim| create_userdata(lua, udim.width()));
        fields.add_field_method_get("Height", |lua, udim| create_userdata(lua, udim.height()));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, udim, ()| Ok(udim2_text(udim.0)));
        methods.add_meta_function(MetaMethod::Eq, |_, (left, right): (Value, Value)| {
            Ok(eq_pair::<UDim2>(&left, &right))
        });
        methods.add_meta_function(MetaMethod::Add, |_, (left, right): (Value, Value)| {
            Ok(LuaType(
                super::userdata::<UDim2>(&left, "UDim2")?
                    + super::userdata::<UDim2>(&right, "UDim2")?,
            ))
        });
        methods.add_meta_function(MetaMethod::Sub, |_, (left, right): (Value, Value)| {
            Ok(LuaType(
                super::userdata::<UDim2>(&left, "UDim2")?
                    - super::userdata::<UDim2>(&right, "UDim2")?,
            ))
        });
        methods.add_method("Lerp", |_, udim, args: Variadic<Value>| {
            let goal = super::required_userdata::<UDim2>(&args, 0, "UDim2", "UDim2.Lerp")?;
            let alpha = required_number(&args, 1, "UDim2.Lerp")?;
            Ok(LuaType(udim.lerp(goal, alpha)))
        });
        methods.add_method("lerp", |_, udim, args: Variadic<Value>| {
            let goal = super::required_userdata::<UDim2>(&args, 0, "UDim2", "UDim2.lerp")?;
            let alpha = required_number(&args, 1, "UDim2.lerp")?;
            Ok(LuaType(udim.lerp(goal, alpha)))
        });
    }
}

impl UserData for LuaType<Rect> {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(MetaMethod::Type, "Rect");
        fields.add_field_method_get("Min", |lua, rect| create_userdata(lua, rect.min()));
        fields.add_field_method_get("Max", |lua, rect| create_userdata(lua, rect.max()));
        fields.add_field_method_get("Width", |_, rect| Ok(rect.width()));
        fields.add_field_method_get("Height", |_, rect| Ok(rect.height()));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, rect, ()| {
            Ok(super::components(&[
                rect.min().x,
                rect.min().y,
                rect.max().x,
                rect.max().y,
            ]))
        });
        methods.add_meta_function(MetaMethod::Eq, |_, (left, right): (Value, Value)| {
            Ok(eq_pair::<Rect>(&left, &right))
        });
    }
}

fn udim_text(udim: UDim) -> String {
    format!("{{{}, {}}}", udim.scale, udim.offset)
}

fn udim2_text(udim: UDim2) -> String {
    format!("{}, {}", udim_text(udim.x), udim_text(udim.y))
}

fn register_udim(lua: &Lua) -> mlua::Result<()> {
    let table = lua.create_table()?;
    table.set(
        "new",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            create_userdata(
                lua,
                UDim::new(number_at(&args, 0, 0.0)?, number_at(&args, 1, 0.0)?),
            )
        })?,
    )?;
    lua.globals().set("UDim", table)
}

fn register_udim2(lua: &Lua) -> mlua::Result<()> {
    let table = lua.create_table()?;
    table.set(
        "new",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            let udim2 = match args.len() {
                0 => UDim2::default(),
                2 => {
                    if let Value::UserData(userdata) = &args[0]
                        && userdata.is::<LuaType<UDim>>()
                    {
                        UDim2::from_udims(
                            super::userdata::<UDim>(&args[0], "UDim")?,
                            super::userdata::<UDim>(&args[1], "UDim")?,
                        )
                    } else {
                        return Err(DatatypeError::InvalidArgument(
                            "UDim2.new with two arguments expects two UDim values".into(),
                        )
                        .into());
                    }
                }
                4 => UDim2::new(
                    super::number(&args[0])?,
                    super::number(&args[1])?,
                    super::number(&args[2])?,
                    super::number(&args[3])?,
                ),
                count => {
                    return Err(DatatypeError::InvalidArgument(format!(
                        "UDim2.new does not accept {count} arguments"
                    ))
                    .into());
                }
            };
            create_userdata(lua, udim2)
        })?,
    )?;
    table.set(
        "fromScale",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            create_userdata(
                lua,
                UDim2::from_scale(number_at(&args, 0, 0.0)?, number_at(&args, 1, 0.0)?),
            )
        })?,
    )?;
    table.set(
        "fromOffset",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            create_userdata(
                lua,
                UDim2::from_offset(number_at(&args, 0, 0.0)?, number_at(&args, 1, 0.0)?),
            )
        })?,
    )?;
    lua.globals().set("UDim2", table)
}

fn register_rect(lua: &Lua) -> mlua::Result<()> {
    let table = lua.create_table()?;
    table.set(
        "new",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            let rect = match args.len() {
                0 => Rect::default(),
                2 => Rect::new(
                    super::userdata::<Vector2>(&args[0], "Vector2")?,
                    super::userdata::<Vector2>(&args[1], "Vector2")?,
                ),
                4 => Rect::from_corners(
                    super::number(&args[0])?,
                    super::number(&args[1])?,
                    super::number(&args[2])?,
                    super::number(&args[3])?,
                ),
                count => {
                    return Err(DatatypeError::InvalidArgument(format!(
                        "Rect.new does not accept {count} arguments"
                    ))
                    .into());
                }
            };
            create_userdata(lua, rect)
        })?,
    )?;
    lua.globals().set("Rect", table)
}
