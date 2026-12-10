//! `Ray`, `Region3`, `Region3int16`, `Faces` and `Axes` bindings.

use mlua::{
    AnyUserData, Lua, MetaMethod, UserData, UserDataFields, UserDataMethods, Value, Variadic,
};
use rbx_math::{Axes, Faces, Ray, Region3, Region3int16, Vector3, Vector3int16};

use super::{DatatypeError, LuaType, components, create_userdata, eq_pair, number};

/// Installs the geometry constructor tables.
pub(super) fn register(lua: &Lua) -> mlua::Result<()> {
    register_ray(lua)?;
    register_region3(lua)?;
    register_region3int16(lua)?;
    register_faces(lua)?;
    register_axes(lua)
}

impl UserData for LuaType<Ray> {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(MetaMethod::Type, "Ray");
        fields.add_field_method_get("Origin", |_, ray| Ok(LuaType(ray.origin)));
        fields.add_field_method_get("Direction", |_, ray| Ok(LuaType(ray.direction)));
        fields.add_field_method_get("Unit", |_, ray| Ok(LuaType(ray.unit())));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, ray, ()| {
            Ok(format!(
                "{{{}}}, {{{}}}",
                components(&[ray.origin.x, ray.origin.y, ray.origin.z]),
                components(&[ray.direction.x, ray.direction.y, ray.direction.z])
            ))
        });
        methods.add_meta_function(MetaMethod::Eq, |_, (left, right): (Value, Value)| {
            Ok(eq_pair::<Ray>(&left, &right))
        });
        methods.add_method("ClosestPoint", |_, ray, point: Value| {
            Ok(LuaType(ray.closest_point(super::userdata::<Vector3>(
                &point, "Vector3",
            )?)))
        });
        methods.add_method("Distance", |_, ray, point: Value| {
            Ok(ray.distance(super::userdata::<Vector3>(&point, "Vector3")?))
        });
    }
}

impl UserData for LuaType<Region3> {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(MetaMethod::Type, "Region3");
        fields.add_field_method_get("CFrame", |_, region| Ok(LuaType(region.cframe())));
        fields.add_field_method_get("Size", |_, region| Ok(LuaType(region.size())));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, region, ()| {
            Ok(format!(
                "{{{}}}, {{{}}}",
                components(&[region.min.x, region.min.y, region.min.z]),
                components(&[region.max.x, region.max.y, region.max.z])
            ))
        });
        methods.add_meta_function(MetaMethod::Eq, |_, (left, right): (Value, Value)| {
            Ok(eq_pair::<Region3>(&left, &right))
        });
        methods.add_method("ExpandToGrid", |_, region, resolution: Value| {
            Ok(LuaType(region.expand_to_grid(number(&resolution)?)))
        });
    }
}

impl UserData for LuaType<Region3int16> {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(MetaMethod::Type, "Region3int16");
        fields.add_field_method_get("Min", |_, region| Ok(LuaType(region.min)));
        fields.add_field_method_get("Max", |_, region| Ok(LuaType(region.max)));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, region, ()| {
            Ok(format!(
                "{{{}}}, {{{}}}",
                int_components(&[region.min.x, region.min.y, region.min.z]),
                int_components(&[region.max.x, region.max.y, region.max.z])
            ))
        });
        methods.add_meta_function(MetaMethod::Eq, |_, (left, right): (Value, Value)| {
            Ok(eq_pair::<Region3int16>(&left, &right))
        });
    }
}

impl UserData for LuaType<Faces> {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(MetaMethod::Type, "Faces");
        fields.add_field_method_get("Right", |_, faces| Ok(faces.right));
        fields.add_field_method_get("Top", |_, faces| Ok(faces.top));
        fields.add_field_method_get("Back", |_, faces| Ok(faces.back));
        fields.add_field_method_get("Left", |_, faces| Ok(faces.left));
        fields.add_field_method_get("Bottom", |_, faces| Ok(faces.bottom));
        fields.add_field_method_get("Front", |_, faces| Ok(faces.front));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, faces, ()| {
            let mut names = Vec::new();
            if faces.right {
                names.push("Right");
            }
            if faces.top {
                names.push("Top");
            }
            if faces.back {
                names.push("Back");
            }
            if faces.left {
                names.push("Left");
            }
            if faces.bottom {
                names.push("Bottom");
            }
            if faces.front {
                names.push("Front");
            }
            Ok(names.join(", "))
        });
        methods.add_meta_function(MetaMethod::Eq, |_, (left, right): (Value, Value)| {
            Ok(eq_pair::<Faces>(&left, &right))
        });
    }
}

impl UserData for LuaType<Axes> {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(MetaMethod::Type, "Axes");
        fields.add_field_method_get("X", |_, axes| Ok(axes.x));
        fields.add_field_method_get("Y", |_, axes| Ok(axes.y));
        fields.add_field_method_get("Z", |_, axes| Ok(axes.z));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, axes, ()| {
            let mut names = Vec::new();
            if axes.x {
                names.push("X");
            }
            if axes.y {
                names.push("Y");
            }
            if axes.z {
                names.push("Z");
            }
            Ok(names.join(", "))
        });
        methods.add_meta_function(MetaMethod::Eq, |_, (left, right): (Value, Value)| {
            Ok(eq_pair::<Axes>(&left, &right))
        });
    }
}

fn int_components(values: &[i16]) -> String {
    let mut text = String::new();
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            text.push_str(", ");
        }
        text.push_str(&value.to_string());
    }
    text
}

fn register_ray(lua: &Lua) -> mlua::Result<()> {
    let table = lua.create_table()?;
    table.set(
        "new",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            let origin = match args.first() {
                None | Some(Value::Nil) => Vector3::ZERO,
                Some(value) => super::userdata::<Vector3>(value, "Vector3")?,
            };
            let direction = match args.get(1) {
                None | Some(Value::Nil) => Vector3::ZERO,
                Some(value) => super::userdata::<Vector3>(value, "Vector3")?,
            };
            create_userdata(lua, Ray::new(origin, direction))
        })?,
    )?;
    lua.globals().set("Ray", table)
}

fn register_region3(lua: &Lua) -> mlua::Result<()> {
    let table = lua.create_table()?;
    table.set(
        "new",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            let min = match args.first() {
                None | Some(Value::Nil) => Vector3::ZERO,
                Some(value) => super::userdata::<Vector3>(value, "Vector3")?,
            };
            let max = match args.get(1) {
                None | Some(Value::Nil) => min,
                Some(value) => super::userdata::<Vector3>(value, "Vector3")?,
            };
            create_userdata(lua, Region3::new(min, max))
        })?,
    )?;
    lua.globals().set("Region3", table)
}

fn register_region3int16(lua: &Lua) -> mlua::Result<()> {
    let table = lua.create_table()?;
    table.set(
        "new",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            let min = match args.first() {
                None | Some(Value::Nil) => Vector3int16::default(),
                Some(value) => super::userdata::<Vector3int16>(value, "Vector3int16")?,
            };
            let max = match args.get(1) {
                None | Some(Value::Nil) => min,
                Some(value) => super::userdata::<Vector3int16>(value, "Vector3int16")?,
            };
            create_userdata(lua, Region3int16::new(min, max))
        })?,
    )?;
    lua.globals().set("Region3int16", table)
}

fn register_faces(lua: &Lua) -> mlua::Result<()> {
    let table = lua.create_table()?;
    table.set(
        "new",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            let mut normals = Vec::with_capacity(args.len());
            for value in args.iter() {
                let name = super::string(value)?;
                normals.push(super::normal_id(&name).ok_or_else(|| {
                    DatatypeError::InvalidArgument(format!("unknown NormalId name {name:?}"))
                })?);
            }
            create_userdata(lua, Faces::new(normals))
        })?,
    )?;
    lua.globals().set("Faces", table)
}

fn register_axes(lua: &Lua) -> mlua::Result<()> {
    let table = lua.create_table()?;
    table.set(
        "new",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            let mut axes = Vec::with_capacity(args.len());
            for value in args.iter() {
                let name = super::string(value)?;
                if let Some(axis) = super::axis(&name) {
                    axes.push(axis);
                } else if let Some(normal) = super::normal_id(&name) {
                    axes.push(normal.axis());
                } else {
                    return Err(DatatypeError::InvalidArgument(format!(
                        "unknown Axis or NormalId name {name:?}"
                    ))
                    .into());
                }
            }
            create_userdata(lua, Axes::new(axes))
        })?,
    )?;
    lua.globals().set("Axes", table)
}
