//! The `Enum` namespace and its immutable enum and enum-item objects.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{
    AnyUserData, Function, Lua, MetaMethod, UserData, UserDataFields, UserDataMethods, Value,
};

use crate::error::ScriptError;
use crate::host::HostState;

/// The `Enum` namespace userdata.
pub(crate) struct EnumRootData {
    pub(crate) host: Rc<RefCell<HostState>>,
}

/// One enum object, for example `Enum.Material`.
pub(crate) struct EnumData {
    pub(crate) name: String,
    pub(crate) host: Rc<RefCell<HostState>>,
}

/// One enum item, for example `Enum.Material.Plastic`.
pub(crate) struct EnumItemData {
    pub(crate) enum_name: String,
    pub(crate) item_name: String,
    pub(crate) value: u32,
    pub(crate) host: Rc<RefCell<HostState>>,
}

impl UserData for EnumRootData {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field("__type", "Enum");
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::Index, |lua, this, key: Value| {
            let name = expect_string(&key, "Enum")?;
            if name == "GetEnums" {
                let host = std::rc::Rc::clone(&this.host);
                let names = host.borrow().metadata.enum_names();
                return Ok(Value::Function(lua.create_function(
                    move |lua, _: ()| {
                        let array = lua.create_table()?;
                        for (index, name) in names.iter().enumerate() {
                            let value = enum_value(lua, &host, name)?;
                            array.raw_set(index + 1, Value::UserData(value))?;
                        }
                        Ok(array)
                    },
                )?));
            }
            let enum_value = enum_value(lua, &this.host, &name)?;
            Ok(Value::UserData(enum_value))
        });
    }
}

impl UserData for EnumData {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field("__type", "Enum");
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, this, ()| {
            Ok(format!("Enum.{}", this.name))
        });
        methods.add_meta_method(MetaMethod::Index, |lua, this, key: Value| {
            let key = expect_string(&key, "Enum")?;
            if key == "Name" {
                return Ok(Value::String(lua.create_string(&this.name)?));
            }
            if let Some(function) = this
                .host
                .borrow()
                .functions
                .enum_methods
                .get(key.as_str())
                .cloned()
            {
                return Ok(Value::Function(function));
            }
            let item = item_value(lua, &this.host, &this.name, &key)?;
            Ok(Value::UserData(item))
        });
    }
}

impl UserData for EnumItemData {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field("__type", "EnumItem");
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, this, ()| {
            Ok(format!("Enum.{}.{}", this.enum_name, this.item_name))
        });
        methods.add_meta_method(MetaMethod::Index, |lua, this, key: Value| {
            let key = expect_string(&key, "EnumItem")?;
            match key.as_str() {
                "Name" => Ok(Value::String(lua.create_string(&this.item_name)?)),
                "Value" => Ok(Value::Integer(i64::from(this.value))),
                "EnumType" => {
                    let enum_value = enum_value(lua, &this.host, &this.enum_name)?;
                    Ok(Value::UserData(enum_value))
                }
                _ => Err(unknown_member("EnumItem", &key)),
            }
        });
    }
}

fn expect_string(value: &Value, class: &str) -> mlua::Result<String> {
    match value {
        Value::String(text) => Ok(text
            .to_str()
            .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?
            .to_string()),
        other => Err(mlua::Error::RuntimeError(format!(
            "attempt to index {class} with {}",
            other.type_name()
        ))),
    }
}

fn unknown_member(class: &str, member: &str) -> mlua::Error {
    mlua::Error::RuntimeError(format!("{member} is not a valid member of {class}"))
}

/// The `Enum` namespace object for a context.
pub(crate) fn root_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
) -> Result<AnyUserData, ScriptError> {
    let root = host.borrow().functions.enum_root.clone();
    if let Some(root) = root {
        return Ok(root);
    }
    let root = lua.create_userdata(EnumRootData {
        host: Rc::clone(host),
    })?;
    host.borrow_mut().functions.enum_root = Some(root.clone());
    Ok(root)
}

/// The enum object named `name`.
pub(crate) fn enum_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    name: &str,
) -> Result<AnyUserData, ScriptError> {
    let cached = host.borrow().enum_objects.get(name).cloned();
    if let Some(cached) = cached {
        return Ok(cached);
    }
    let known = host.borrow().metadata.enum_items(name).is_some();
    if !known {
        return Err(ScriptError::UnknownMember {
            class: "Enum".to_owned(),
            member: name.to_owned(),
        });
    }
    let value = lua.create_userdata(EnumData {
        name: name.to_owned(),
        host: Rc::clone(host),
    })?;
    host.borrow_mut()
        .enum_objects
        .insert(name.to_owned(), value.clone());
    Ok(value)
}

/// The enum item `enum_name.item_name`.
pub(crate) fn item_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    enum_name: &str,
    item_name: &str,
) -> Result<AnyUserData, ScriptError> {
    let key = (enum_name.to_owned(), item_name.to_owned());
    let cached = host.borrow().enum_item_objects.get(&key).cloned();
    if let Some(cached) = cached {
        return Ok(cached);
    }
    let items = host
        .borrow()
        .metadata
        .enum_items(enum_name)
        .ok_or_else(|| ScriptError::UnknownMember {
            class: "Enum".to_owned(),
            member: enum_name.to_owned(),
        })?;
    let value = items
        .iter()
        .find(|(name, _)| name == item_name)
        .map(|(_, value)| *value)
        .unwrap_or(0);
    let item = lua.create_userdata(EnumItemData {
        enum_name: enum_name.to_owned(),
        item_name: item_name.to_owned(),
        value,
        host: Rc::clone(host),
    })?;
    host.borrow_mut()
        .enum_item_objects
        .insert(key, item.clone());
    Ok(item)
}

/// The enum item carrying a stored value, searching the declared enums.
pub(crate) fn item_by_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    value: u32,
) -> Result<Value, ScriptError> {
    let names = host.borrow().metadata.enum_names();
    for name in names {
        let Some(items) = host.borrow().metadata.enum_items(&name) else {
            continue;
        };
        if let Some((item_name, _)) = items.iter().find(|(_, item)| *item == value) {
            let item = item_value(lua, host, &name, item_name)?;
            return Ok(Value::UserData(item));
        }
    }
    Err(ScriptError::UnsupportedValue(format!("enum value {value}")))
}

/// Installs the enum namespace's member functions into the context.
pub(crate) fn install(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let get_items = lua.create_function(|lua, this: AnyUserData| {
        let (name, host) = enum_self(&this)?;
        let items = host.borrow().metadata.enum_items(&name).unwrap_or_default();
        let table = lua.create_table()?;
        for (index, (item_name, _)) in items.iter().enumerate() {
            let item = item_value(lua, &host, &name, item_name)?;
            table.raw_set(index + 1, Value::UserData(item))?;
        }
        Ok(table)
    })?;
    let from_name = lua.create_function(|lua, (this, name): (AnyUserData, String)| {
        let (enum_name, host) = enum_self(&this)?;
        let items = host
            .borrow()
            .metadata
            .enum_items(&enum_name)
            .unwrap_or_default();
        if !items.iter().any(|(item, _)| item == &name) {
            return Ok(Value::Nil);
        }
        let item = item_value(lua, &host, &enum_name, &name)?;
        Ok(Value::UserData(item))
    })?;
    let from_value = lua.create_function(|lua, (this, value): (AnyUserData, f64)| {
        let (enum_name, host) = enum_self(&this)?;
        let value = value.max(0.0) as u32;
        let items = host
            .borrow()
            .metadata
            .enum_items(&enum_name)
            .unwrap_or_default();
        let Some((item_name, _)) = items.iter().find(|(_, item)| *item == value) else {
            return Ok(Value::Nil);
        };
        let item = item_value(lua, &host, &enum_name, item_name)?;
        Ok(Value::UserData(item))
    })?;
    let mut state = host.borrow_mut();
    let methods = &mut state.functions.enum_methods;
    methods.insert("GetEnumItems", get_items);
    methods.insert("FromName", from_name);
    methods.insert("FromValue", from_value);
    Ok(())
}

fn enum_self(this: &AnyUserData) -> mlua::Result<(String, Rc<RefCell<HostState>>)> {
    let data = this
        .borrow::<EnumData>()
        .map_err(|_| mlua::Error::RuntimeError("expected an Enum".to_owned()))?;
    Ok((data.name.clone(), Rc::clone(&data.host)))
}

/// Keeps the [`Function`] type in this module's public surface for installers.
#[allow(dead_code)]
fn function_type_anchor(function: Function) -> Function {
    function
}
