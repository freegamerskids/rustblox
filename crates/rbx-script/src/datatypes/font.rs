//! `Font` and `PhysicalProperties` bindings.

use mlua::{
    AnyUserData, Lua, MetaMethod, UserData, UserDataFields, UserDataMethods, Value, Variadic,
};
use rbx_variant::{CustomPhysicalProperties, Font, FontStyle};

use super::{
    DataTypeResult, DatatypeError, LuaType, components, create_userdata, eq_pair, number_at,
    required_number, required_string,
};

/// Installs the `Font` and `PhysicalProperties` constructor tables.
pub(super) fn register(lua: &Lua) -> mlua::Result<()> {
    register_font(lua)?;
    register_physical_properties(lua)
}

fn font_host(lua: &Lua) -> Option<std::rc::Rc<std::cell::RefCell<crate::host::HostState>>> {
    lua.app_data_ref::<crate::instance_api::HostHandle>()
        .map(|handle| std::rc::Rc::clone(&handle.0))
}

impl UserData for LuaType<Font> {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(MetaMethod::Type, "Font");
        fields.add_field_method_get("Family", |_, font| Ok(font.family.clone()));
        fields.add_field_method_get("Weight", |lua, font| {
            match font_host(lua) {
                Some(host) => Ok(crate::input::enum_item_value(
                    lua,
                    &host,
                    "FontWeight",
                    u32::from(font.weight),
                )?),
                // The datatype unit tests run without a script host.
                None => Ok(Value::Integer(i64::from(font.weight))),
            }
        });
        fields.add_field_method_get("Style", |lua, font| {
            let style = match font.style {
                FontStyle::Normal => 0,
                FontStyle::Italic => 1,
            };
            match font_host(lua) {
                Some(host) => Ok(crate::input::enum_item_value(
                    lua,
                    &host,
                    "FontStyle",
                    style,
                )?),
                None => Ok(Value::String(lua.create_string(match font.style {
                    FontStyle::Normal => "Normal",
                    FontStyle::Italic => "Italic",
                })?)),
            }
        });
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, font, ()| {
            Ok(format!(
                "{}, {}, {}",
                font.family,
                font.weight,
                style_name(font.style)
            ))
        });
        methods.add_meta_function(MetaMethod::Eq, |_, (left, right): (Value, Value)| {
            Ok(eq_pair::<Font>(&left, &right))
        });
    }
}

impl UserData for LuaType<CustomPhysicalProperties> {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(MetaMethod::Type, "PhysicalProperties");
        fields.add_field_method_get("Density", |_, properties| Ok(properties.density));
        fields.add_field_method_get("Friction", |_, properties| Ok(properties.friction));
        fields.add_field_method_get("Elasticity", |_, properties| Ok(properties.elasticity));
        fields.add_field_method_get("FrictionWeight", |_, properties| {
            Ok(properties.friction_weight)
        });
        fields.add_field_method_get("ElasticityWeight", |_, properties| {
            Ok(properties.elasticity_weight)
        });
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, properties, ()| {
            Ok(components(&[
                properties.density,
                properties.friction,
                properties.elasticity,
                properties.friction_weight,
                properties.elasticity_weight,
            ]))
        });
        methods.add_meta_function(MetaMethod::Eq, |_, (left, right): (Value, Value)| {
            Ok(eq_pair::<CustomPhysicalProperties>(&left, &right))
        });
    }
}

fn style_name(style: FontStyle) -> &'static str {
    match style {
        FontStyle::Normal => "Normal",
        FontStyle::Italic => "Italic",
    }
}

fn enum_item(value: &Value, enumeration: &str) -> Option<u32> {
    let Value::UserData(userdata) = value else {
        return None;
    };
    let item = userdata.borrow::<crate::enum_api::EnumItemData>().ok()?;
    (item.enum_name == enumeration).then_some(item.value)
}

fn parse_style(value: &Value) -> DataTypeResult<FontStyle> {
    if let Some(value) = enum_item(value, "FontStyle") {
        return match value {
            0 => Ok(FontStyle::Normal),
            1 => Ok(FontStyle::Italic),
            other => Err(DatatypeError::InvalidArgument(format!(
                "unknown FontStyle value {other}"
            ))),
        };
    }
    match value {
        Value::Number(_) | Value::Integer(_) => match super::integer(value)? {
            0 => Ok(FontStyle::Normal),
            1 => Ok(FontStyle::Italic),
            other => Err(DatatypeError::InvalidArgument(format!(
                "unknown FontStyle value {other}"
            ))),
        },
        Value::String(_) => {
            let name = super::string(value)?;
            if name.eq_ignore_ascii_case("Normal") {
                Ok(FontStyle::Normal)
            } else if name.eq_ignore_ascii_case("Italic") {
                Ok(FontStyle::Italic)
            } else {
                Err(DatatypeError::InvalidArgument(format!(
                    "unknown FontStyle name {name:?}"
                )))
            }
        }
        other => Err(DatatypeError::UnexpectedType {
            expected: "a FontStyle name or number",
            found: other.type_name(),
        }),
    }
}

fn parse_weight(value: &Value) -> DataTypeResult<u16> {
    if let Some(weight) = enum_item(value, "FontWeight") {
        return u16::try_from(weight).map_err(|_| {
            DatatypeError::InvalidArgument("Font weight is outside 0..=65535".into())
        });
    }
    if let Value::String(_) = value {
        let name = super::string(value)?;
        let weight = match name.to_ascii_lowercase().as_str() {
            "thin" => 100,
            "extralight" => 200,
            "light" => 300,
            "regular" => 400,
            "medium" => 500,
            "semibold" => 600,
            "bold" => 700,
            "extrabold" => 800,
            "heavy" => 900,
            _ => {
                return Err(DatatypeError::InvalidArgument(format!(
                    "unknown FontWeight name {name:?}"
                )));
            }
        };
        return Ok(weight);
    }
    let weight = super::integer(value)?;
    u16::try_from(weight)
        .map_err(|_| DatatypeError::InvalidArgument("Font weight is outside 0..=65535".into()))
}

fn register_font(lua: &Lua) -> mlua::Result<()> {
    let table = lua.create_table()?;
    table.set(
        "new",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            let family = required_string(&args, 0, "Font.new")?;
            let weight = match args.get(1) {
                None | Some(Value::Nil) => 400,
                Some(value) => parse_weight(value)?,
            };
            let style = match args.get(2) {
                None | Some(Value::Nil) => FontStyle::Normal,
                Some(value) => parse_style(value)?,
            };
            create_userdata(
                lua,
                Font {
                    family,
                    weight,
                    style,
                    cached_face_id: None,
                },
            )
        })?,
    )?;
    table.set(
        "fromEnum",
        lua.create_function(|lua, value: Value| -> mlua::Result<AnyUserData> {
            let Value::UserData(userdata) = value else {
                return Err(mlua::Error::RuntimeError(
                    "Font.fromEnum expects an Enum.Font".to_owned(),
                ));
            };
            let item = userdata
                .borrow::<crate::enum_api::EnumItemData>()
                .map_err(|_| {
                    mlua::Error::RuntimeError("Font.fromEnum expects an Enum.Font".to_owned())
                })?;
            if item.enum_name != "Font" {
                return Err(mlua::Error::RuntimeError(
                    "Font.fromEnum expects an Enum.Font".to_owned(),
                ));
            }
            let family = format!("rbxasset://fonts/families/{}.json", item.item_name);
            create_userdata(
                lua,
                Font {
                    family,
                    weight: 400,
                    style: FontStyle::Normal,
                    cached_face_id: None,
                },
            )
        })?,
    )?;
    lua.globals().set("Font", table)
}

fn checked(name: &'static str, value: f32, minimum: f32, maximum: f32) -> DataTypeResult<f32> {
    if value.is_nan() || !(minimum..=maximum).contains(&value) {
        return Err(DatatypeError::InvalidArgument(format!(
            "PhysicalProperties {name} must be between {minimum} and {maximum}"
        )));
    }
    Ok(value)
}

fn register_physical_properties(lua: &Lua) -> mlua::Result<()> {
    let table = lua.create_table()?;
    table.set(
        "new",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            let density = checked(
                "density",
                required_number(&args, 0, "PhysicalProperties.new")?,
                0.01,
                100.0,
            )?;
            let friction = checked(
                "friction",
                required_number(&args, 1, "PhysicalProperties.new")?,
                0.0,
                2.0,
            )?;
            let elasticity = checked(
                "elasticity",
                required_number(&args, 2, "PhysicalProperties.new")?,
                0.0,
                1.0,
            )?;
            let friction_weight =
                checked("friction weight", number_at(&args, 3, 1.0)?, 0.0, 100.0)?;
            let elasticity_weight =
                checked("elasticity weight", number_at(&args, 4, 1.0)?, 0.0, 100.0)?;
            create_userdata(
                lua,
                CustomPhysicalProperties {
                    density,
                    friction,
                    elasticity,
                    friction_weight,
                    elasticity_weight,
                    // The acoustic field is not part of the public datatype;
                    // file-loaded values still carry whatever the file stores.
                    acoustic_absorption: 1.0,
                },
            )
        })?,
    )?;
    lua.globals().set("PhysicalProperties", table)
}
