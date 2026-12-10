//! `NumberRange`, number sequences and colour sequences.

use mlua::{
    AnyUserData, Lua, MetaMethod, Table, UserData, UserDataFields, UserDataMethods, Value, Variadic,
};
use rbx_math::{
    Color3, ColorSequence, ColorSequenceKeypoint, NumberRange, NumberSequence,
    NumberSequenceKeypoint, SequenceError,
};

use super::{
    DataTypeResult, DatatypeError, LuaType, components, create_userdata, eq_pair, number,
    required_number,
};

/// Installs the range and sequence constructor tables.
pub(super) fn register(lua: &Lua) -> mlua::Result<()> {
    register_number_range(lua)?;
    register_number_keypoint(lua)?;
    register_number_sequence(lua)?;
    register_color_keypoint(lua)?;
    register_color_sequence(lua)?;
    Ok(())
}

impl UserData for LuaType<NumberRange> {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(MetaMethod::Type, "NumberRange");
        fields.add_field_method_get("Min", |_, range| Ok(range.min()));
        fields.add_field_method_get("Max", |_, range| Ok(range.max()));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, range, ()| {
            Ok(components(&[range.min(), range.max()]))
        });
        methods.add_meta_function(MetaMethod::Eq, |_, (left, right): (Value, Value)| {
            Ok(eq_pair::<NumberRange>(&left, &right))
        });
    }
}

impl UserData for LuaType<NumberSequenceKeypoint> {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(MetaMethod::Type, "NumberSequenceKeypoint");
        fields.add_field_method_get("Time", |_, keypoint| Ok(keypoint.time()));
        fields.add_field_method_get("Value", |_, keypoint| Ok(keypoint.value()));
        fields.add_field_method_get("Envelope", |_, keypoint| Ok(keypoint.envelope()));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, keypoint, ()| {
            Ok(components(&[
                keypoint.time(),
                keypoint.value(),
                keypoint.envelope(),
            ]))
        });
        methods.add_meta_function(MetaMethod::Eq, |_, (left, right): (Value, Value)| {
            Ok(eq_pair::<NumberSequenceKeypoint>(&left, &right))
        });
    }
}

impl UserData for LuaType<NumberSequence> {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(MetaMethod::Type, "NumberSequence");
        fields.add_field_method_get("Keypoints", |lua, sequence| {
            let table = lua.create_table()?;
            for (index, keypoint) in sequence.keypoints().iter().enumerate() {
                table.set(index as i64 + 1, create_userdata(lua, *keypoint)?)?;
            }
            Ok(table)
        });
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, sequence, ()| {
            Ok(sequence
                .keypoints()
                .iter()
                .map(|keypoint| {
                    format!(
                        "{} {} {}",
                        keypoint.time(),
                        keypoint.value(),
                        keypoint.envelope()
                    )
                })
                .collect::<Vec<_>>()
                .join("; "))
        });
        methods.add_meta_function(MetaMethod::Eq, |_, (left, right): (Value, Value)| {
            Ok(eq_pair::<NumberSequence>(&left, &right))
        });
    }
}

impl UserData for LuaType<ColorSequenceKeypoint> {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(MetaMethod::Type, "ColorSequenceKeypoint");
        fields.add_field_method_get("Time", |_, keypoint| Ok(keypoint.time()));
        fields.add_field_method_get("Value", |lua, keypoint| {
            create_userdata(lua, keypoint.value())
        });
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, keypoint, ()| {
            let color = keypoint.value();
            Ok(format!(
                "{}, {}",
                keypoint.time(),
                components(&[color.r, color.g, color.b])
            ))
        });
        methods.add_meta_function(MetaMethod::Eq, |_, (left, right): (Value, Value)| {
            Ok(eq_pair::<ColorSequenceKeypoint>(&left, &right))
        });
    }
}

impl UserData for LuaType<ColorSequence> {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field(MetaMethod::Type, "ColorSequence");
        fields.add_field_method_get("Keypoints", |lua, sequence| {
            let table = lua.create_table()?;
            for (index, keypoint) in sequence.keypoints().iter().enumerate() {
                table.set(index as i64 + 1, create_userdata(lua, *keypoint)?)?;
            }
            Ok(table)
        });
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, sequence, ()| {
            Ok(sequence
                .keypoints()
                .iter()
                .map(|keypoint| {
                    let color = keypoint.value();
                    format!("{} {} {} {}", keypoint.time(), color.r, color.g, color.b)
                })
                .collect::<Vec<_>>()
                .join("; "))
        });
        methods.add_meta_function(MetaMethod::Eq, |_, (left, right): (Value, Value)| {
            Ok(eq_pair::<ColorSequence>(&left, &right))
        });
    }
}

fn register_number_range(lua: &Lua) -> mlua::Result<()> {
    let table = lua.create_table()?;
    table.set(
        "new",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            let range = match args.len() {
                1 => NumberRange::new(number(&args[0])?),
                2 => NumberRange::try_new(number(&args[0])?, number(&args[1])?)
                    .map_err(|error| DatatypeError::InvalidArgument(error.to_string()))?,
                count => {
                    return Err(DatatypeError::InvalidArgument(format!(
                        "NumberRange.new expects one or two arguments, found {count}"
                    ))
                    .into());
                }
            };
            create_userdata(lua, range)
        })?,
    )?;
    lua.globals().set("NumberRange", table)
}

fn register_number_keypoint(lua: &Lua) -> mlua::Result<()> {
    let table = lua.create_table()?;
    table.set(
        "new",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            let time = required_number(&args, 0, "NumberSequenceKeypoint.new")?;
            let value = required_number(&args, 1, "NumberSequenceKeypoint.new")?;
            let keypoint = match args.get(2) {
                None | Some(Value::Nil) => NumberSequenceKeypoint::new(time, value),
                Some(envelope) => {
                    NumberSequenceKeypoint::new_with_envelope(time, value, number(envelope)?)
                        .map_err(|error| DatatypeError::InvalidArgument(error.to_string()))?
                }
            };
            create_userdata(lua, keypoint)
        })?,
    )?;
    lua.globals().set("NumberSequenceKeypoint", table)
}

fn number_keypoints(table: &Table) -> DataTypeResult<Vec<NumberSequenceKeypoint>> {
    let mut keypoints = Vec::new();
    for value in table.sequence_values::<Value>() {
        let value = value.map_err(|error| DatatypeError::InvalidArgument(error.to_string()))?;
        keypoints.push(super::userdata::<NumberSequenceKeypoint>(
            &value,
            "NumberSequenceKeypoint",
        )?);
    }
    Ok(keypoints)
}

fn color_keypoints(table: &Table) -> DataTypeResult<Vec<ColorSequenceKeypoint>> {
    let mut keypoints = Vec::new();
    for value in table.sequence_values::<Value>() {
        let value = value.map_err(|error| DatatypeError::InvalidArgument(error.to_string()))?;
        keypoints.push(super::userdata::<ColorSequenceKeypoint>(
            &value,
            "ColorSequenceKeypoint",
        )?);
    }
    Ok(keypoints)
}

fn sequence_error(error: SequenceError) -> DatatypeError {
    DatatypeError::InvalidArgument(error.to_string())
}

fn register_number_sequence(lua: &Lua) -> mlua::Result<()> {
    let table = lua.create_table()?;
    table.set(
        "new",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            let sequence = match args.len() {
                0 => {
                    return Err(DatatypeError::InvalidArgument(
                        "NumberSequence.new requires at least one argument".into(),
                    )
                    .into());
                }
                1 => match &args[0] {
                    Value::Table(table) => NumberSequence::from_keypoints(number_keypoints(table)?)
                        .map_err(sequence_error)?,
                    value => NumberSequence::constant(number(value)?),
                },
                2 => {
                    if is_number_keypoint(&args[0]) && is_number_keypoint(&args[1]) {
                        NumberSequence::from_keypoints(vec![
                            super::userdata::<NumberSequenceKeypoint>(
                                &args[0],
                                "NumberSequenceKeypoint",
                            )?,
                            super::userdata::<NumberSequenceKeypoint>(
                                &args[1],
                                "NumberSequenceKeypoint",
                            )?,
                        ])
                        .map_err(sequence_error)?
                    } else {
                        NumberSequence::linear(number(&args[0])?, number(&args[1])?)
                    }
                }
                _ => {
                    let mut keypoints = Vec::with_capacity(args.len());
                    for value in args.iter() {
                        keypoints.push(super::userdata::<NumberSequenceKeypoint>(
                            value,
                            "NumberSequenceKeypoint",
                        )?);
                    }
                    NumberSequence::from_keypoints(keypoints).map_err(sequence_error)?
                }
            };
            create_userdata(lua, sequence)
        })?,
    )?;
    lua.globals().set("NumberSequence", table)
}

fn is_number_keypoint(value: &Value) -> bool {
    matches!(value, Value::UserData(userdata) if userdata.is::<LuaType<NumberSequenceKeypoint>>())
}

fn register_color_keypoint(lua: &Lua) -> mlua::Result<()> {
    let table = lua.create_table()?;
    table.set(
        "new",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            let time = required_number(&args, 0, "ColorSequenceKeypoint.new")?;
            let color = super::required_userdata::<Color3>(
                &args,
                1,
                "Color3",
                "ColorSequenceKeypoint.new",
            )?;
            let keypoint = ColorSequenceKeypoint::new(time, color)
                .map_err(|error| DatatypeError::InvalidArgument(error.to_string()))?;
            create_userdata(lua, keypoint)
        })?,
    )?;
    lua.globals().set("ColorSequenceKeypoint", table)
}

fn register_color_sequence(lua: &Lua) -> mlua::Result<()> {
    let table = lua.create_table()?;
    table.set(
        "new",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            let sequence = match args.len() {
                0 => {
                    return Err(DatatypeError::InvalidArgument(
                        "ColorSequence.new requires at least one argument".into(),
                    )
                    .into());
                }
                1 => match &args[0] {
                    Value::Table(table) => ColorSequence::from_keypoints(color_keypoints(table)?)
                        .map_err(sequence_error)?,
                    value => {
                        let color = super::userdata::<Color3>(value, "Color3")?;
                        ColorSequence::constant(color).map_err(sequence_error)?
                    }
                },
                2 => {
                    if is_color_keypoint(&args[0]) && is_color_keypoint(&args[1]) {
                        ColorSequence::from_keypoints(vec![
                            super::userdata::<ColorSequenceKeypoint>(
                                &args[0],
                                "ColorSequenceKeypoint",
                            )?,
                            super::userdata::<ColorSequenceKeypoint>(
                                &args[1],
                                "ColorSequenceKeypoint",
                            )?,
                        ])
                        .map_err(sequence_error)?
                    } else {
                        let start = super::userdata::<Color3>(&args[0], "Color3")?;
                        let end = super::userdata::<Color3>(&args[1], "Color3")?;
                        ColorSequence::linear(start, end).map_err(sequence_error)?
                    }
                }
                _ => {
                    let mut keypoints = Vec::with_capacity(args.len());
                    for value in args.iter() {
                        keypoints.push(super::userdata::<ColorSequenceKeypoint>(
                            value,
                            "ColorSequenceKeypoint",
                        )?);
                    }
                    ColorSequence::from_keypoints(keypoints).map_err(sequence_error)?
                }
            };
            create_userdata(lua, sequence)
        })?,
    )?;
    lua.globals().set("ColorSequence", table)
}

fn is_color_keypoint(value: &Value) -> bool {
    matches!(value, Value::UserData(userdata) if userdata.is::<LuaType<ColorSequenceKeypoint>>())
}
