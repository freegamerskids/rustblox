//! The script-visible `InputObject` userdata.
//!
//! An `InputObject` is a handle to one shared engine record. The userdata is
//! cached per live view, so the same logical input produces the same Lua
//! object in every phase. Properties are read from the engine record on
//! demand, which is what lets a deferred handler observe a later phase.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{
    AnyUserData, Function, Lua, MetaMethod, Table, UserData, UserDataFields, UserDataMethods, Value,
};
use rbx_math::Vector3;
use rbx_variant::Ref;

use crate::datatypes::LuaType;
use crate::enum_api::EnumItemData;
use crate::error::ScriptError;
use crate::host::HostState;
use crate::input::{self, InputObjectView};
use crate::signal_api::{self, HostSignal};

/// One `InputObject` userdata.
pub(crate) struct InputObjectData {
    /// The live engine view.
    pub(crate) object: Rc<dyn InputObjectView>,
    /// The owning script context.
    pub(crate) host: Rc<RefCell<HostState>>,
    /// The `UserInputService` identity that owns the signal names.
    pub(crate) service: Ref,
    /// The per-object signal name prefix.
    pub(crate) signal_base: String,
}

impl UserData for InputObjectData {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field("__type", "InputObject");
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::Index, |lua, this, key: Value| {
            let key = expect_string(&key, "InputObject")?;
            match key.as_str() {
                "UserInputType" => Ok(input::enum_item_value(
                    lua,
                    &this.host,
                    "UserInputType",
                    this.object.user_input_type(),
                )?),
                "KeyCode" => Ok(input::enum_item_value(
                    lua,
                    &this.host,
                    "KeyCode",
                    this.object.key_code(),
                )?),
                "UserInputState" => Ok(input::enum_item_value(
                    lua,
                    &this.host,
                    "UserInputState",
                    this.object.user_input_state(),
                )?),
                "Position" => Ok(Value::UserData(crate::datatypes::create_userdata(
                    lua,
                    this.object.position(),
                )?)),
                "Delta" => Ok(Value::UserData(crate::datatypes::create_userdata(
                    lua,
                    this.object.delta(),
                )?)),
                "Name" | "ClassName" => Ok(Value::String(lua.create_string("InputObject")?)),
                "Parent" => Ok(Value::Nil),
                "Changed" => this.signal_value(lua, "Changed"),
                "GetPropertyChangedSignal" => this.property_signal_function(lua),
                "IsModifierKeyDown" => this.modifier_function(lua),
                "IsA" => this.isa_function(lua),
                _ => Err(unknown_member(&key)),
            }
        });
        methods.add_meta_method(
            MetaMethod::NewIndex,
            |_, this, (key, value): (Value, Value)| {
                let key = expect_string(&key, "InputObject")?;
                this.write_property(&key, &value)
            },
        );
        methods.add_meta_method(MetaMethod::ToString, |_, _, ()| Ok("InputObject"));
    }
}

impl InputObjectData {
    fn signal_value(&self, lua: &Lua, suffix: &str) -> mlua::Result<Value> {
        let name = format!("{}.{}", self.signal_base, suffix);
        let signal = HostSignal::Named {
            instance: self.service,
            name,
        };
        let value = signal_api::signal_value(lua, &self.host, signal)?;
        Ok(Value::UserData(value))
    }

    fn property_signal_function(&self, lua: &Lua) -> mlua::Result<Value> {
        let host = Rc::clone(&self.host);
        let service = self.service;
        let base = self.signal_base.clone();
        let function: Function = lua.create_function(
            move |lua, (this, property): (AnyUserData, Value)| -> mlua::Result<Value> {
                let _ = this
                    .borrow::<InputObjectData>()
                    .map_err(|_| mlua::Error::RuntimeError("expected InputObject".to_owned()))?;
                let property = expect_string(&property, "InputObject")?;
                let signal = HostSignal::Named {
                    instance: service,
                    name: format!("{base}.{property}"),
                };
                let value = signal_api::signal_value(lua, &host, signal)?;
                Ok(Value::UserData(value))
            },
        )?;
        Ok(Value::Function(function))
    }

    fn modifier_function(&self, lua: &Lua) -> mlua::Result<Value> {
        let host = Rc::clone(&self.host);
        let function = lua.create_function(move |_, args: mlua::Variadic<Value>| {
            let modifier = args
                .get(1)
                .and_then(enum_item)
                .filter(|(name, _)| name == "ModifierKey")
                .map(|(_, value)| value)
                .ok_or_else(|| {
                    mlua::Error::from(ScriptError::InvalidArgument {
                        member: "IsModifierKeyDown",
                        position: 2,
                        expected: "Enum.ModifierKey",
                    })
                })?;
            input::is_modifier_key_down(&host, modifier).map_err(mlua::Error::from)
        })?;
        Ok(Value::Function(function))
    }

    fn isa_function(&self, lua: &Lua) -> mlua::Result<Value> {
        let function = lua.create_function(|_, args: mlua::Variadic<Value>| {
            let class = match args.get(1) {
                Some(Value::String(text)) => text
                    .to_str()
                    .map(|text| text.to_string())
                    .unwrap_or_default(),
                _ => String::new(),
            };
            Ok(matches!(
                class.as_str(),
                "InputObject" | "Instance" | "Object"
            ))
        })?;
        Ok(Value::Function(function))
    }

    fn write_property(&self, key: &str, value: &Value) -> mlua::Result<()> {
        match key {
            "UserInputType" => {
                let raw = enum_raw(value, "UserInputType", key)?;
                self.object.set_user_input_type(raw);
            }
            "KeyCode" => {
                let raw = enum_raw(value, "KeyCode", key)?;
                self.object.set_key_code(raw);
            }
            "UserInputState" => {
                let raw = enum_raw(value, "UserInputState", key)?;
                self.object.set_user_input_state(raw);
            }
            "Position" => {
                let position = vector3(value, key)?;
                self.object.set_position(position);
            }
            "Delta" => {
                let delta = vector3(value, key)?;
                self.object.set_delta(delta);
            }
            _ => return Err(unknown_member(key)),
        }
        Ok(())
    }
}

/// Returns the cached `InputObject` userdata for one live view.
pub(crate) fn userdata_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    object: Rc<dyn InputObjectView>,
) -> Result<AnyUserData, ScriptError> {
    let table = input_object_cache(lua, host)?;
    let key = Rc::as_ptr(&object) as *const () as usize;
    if let Some(Value::UserData(cached)) = table.raw_get::<Option<Value>>(key)? {
        return Ok(cached);
    }
    let service = input::input_service(host)?;
    let signal_base = input::input_signal_base(&object);
    let value = lua.create_userdata(InputObjectData {
        object,
        host: Rc::clone(host),
        service,
        signal_base,
    })?;
    table.raw_set(key, Value::UserData(value.clone()))?;
    Ok(value)
}

/// The weak-valued userdata cache, created on first use.
fn input_object_cache(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<Table, ScriptError> {
    if let Some(table) = host.borrow().input_objects.clone() {
        return Ok(table);
    }
    let table = lua.create_table()?;
    let meta = lua.create_table()?;
    meta.set("__mode", "v")?;
    table.set_metatable(Some(meta))?;
    host.borrow_mut().input_objects = Some(table.clone());
    Ok(table)
}

fn expect_string(value: &Value, class: &str) -> mlua::Result<String> {
    match value {
        Value::String(text) => text
            .to_str()
            .map(|text| text.to_string())
            .map_err(|error| mlua::Error::RuntimeError(error.to_string())),
        other => Err(mlua::Error::RuntimeError(format!(
            "attempt to index {class} with {}",
            other.type_name()
        ))),
    }
}

fn unknown_member(member: &str) -> mlua::Error {
    mlua::Error::RuntimeError(format!("{member} is not a valid member of InputObject"))
}

fn enum_item(value: &Value) -> Option<(String, u32)> {
    let Value::UserData(userdata) = value else {
        return None;
    };
    let item = userdata.borrow::<EnumItemData>().ok()?;
    Some((item.enum_name.clone(), item.value))
}

fn enum_raw(value: &Value, enum_name: &str, property: &str) -> mlua::Result<u32> {
    match enum_item(value) {
        Some((found, value)) if found == enum_name => Ok(value),
        _ => Err(mlua::Error::from(ScriptError::InvalidPropertyType {
            property: property.to_owned(),
            expected: "an enum item",
        })),
    }
}

fn vector3(value: &Value, property: &str) -> mlua::Result<Vector3> {
    match value {
        Value::UserData(userdata) if userdata.is::<LuaType<Vector3>>() => userdata
            .borrow::<LuaType<Vector3>>()
            .map(|value| value.0)
            .map_err(|error| mlua::Error::RuntimeError(error.to_string())),
        _ => Err(mlua::Error::from(ScriptError::InvalidPropertyType {
            property: property.to_owned(),
            expected: "a Vector3",
        })),
    }
}
