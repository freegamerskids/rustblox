//! Conversion between [`Variant`] property values and Luau values.
//!
//! Only the primitive value types are bridged here: nil, booleans, numbers,
//! strings, instance references and enum items. Every other variant type is
//! reported through one typed error so the datatype bridge can replace this
//! function wholesale when it lands.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{Lua, Value};
use rbx_variant::{EnumValue, Variant};

use crate::enum_api::{self, EnumItemData};
use crate::error::ScriptError;
use crate::host::HostState;
use crate::instance_api::{self, InstanceData};

/// Converts a stored variant into its script-visible Luau value.
pub(crate) fn variant_to_lua(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    variant: &Variant,
) -> Result<Value, ScriptError> {
    match variant {
        Variant::Bool(value) => Ok(Value::Boolean(*value)),
        Variant::Int32(value) => Ok(Value::Number(f64::from(*value))),
        Variant::Int64(value) => Ok(Value::Number(*value as f64)),
        Variant::Float32(value) => Ok(Value::Number(f64::from(*value))),
        Variant::Float64(value) => Ok(Value::Number(*value)),
        Variant::String(value) => Ok(Value::String(lua.create_string(value)?)),
        Variant::ProtectedString(value) => Ok(Value::String(lua.create_string(&value.0)?)),
        Variant::ContentId(value) => Ok(Value::String(lua.create_string(&value.0)?)),
        Variant::Ref(referent) => match referent {
            Some(referent) => match host.borrow().instance(*referent) {
                Some(instance) => Ok(Value::UserData(instance_api::instance_value(
                    lua, host, &instance,
                )?)),
                None => Ok(Value::Nil),
            },
            None => Ok(Value::Nil),
        },
        Variant::Enum(EnumValue(value)) => enum_api::item_by_value(lua, host, *value),
        other => Err(ScriptError::DatatypeNotBridged(variant_name(other))),
    }
}

/// Converts a Luau value into a stored variant.
pub(crate) fn lua_to_variant(
    _lua: &Lua,
    _host: &Rc<RefCell<HostState>>,
    value: &Value,
) -> Result<Variant, ScriptError> {
    match value {
        Value::Nil => Err(ScriptError::UnsupportedValue("nil".to_owned())),
        Value::Boolean(value) => Ok(Variant::Bool(*value)),
        Value::Integer(value) => Ok(Variant::Float64(*value as f64)),
        Value::Number(value) => Ok(Variant::Float64(*value)),
        Value::String(value) => Ok(Variant::String(
            value
                .to_str()
                .map_err(|error| ScriptError::Lua(error.to_string()))?
                .to_string(),
        )),
        Value::UserData(userdata) if userdata.is::<InstanceData>() => {
            let instance = userdata
                .borrow::<InstanceData>()
                .map_err(|error| ScriptError::Lua(error.to_string()))?
                .instance
                .clone();
            Ok(Variant::Ref(Some(instance.referent())))
        }
        Value::UserData(userdata) if userdata.is::<EnumItemData>() => {
            let item = userdata
                .borrow::<EnumItemData>()
                .map_err(|error| ScriptError::Lua(error.to_string()))?;
            Ok(Variant::Enum(EnumValue(item.value)))
        }
        other => Err(ScriptError::UnsupportedValue(other.type_name().to_owned())),
    }
}

/// The script-visible name of a variant type, for the bridge error.
fn variant_name(variant: &Variant) -> &'static str {
    match variant {
        Variant::BinaryString(_) => "BinaryString",
        Variant::Content(_) => "Content",
        Variant::Axes(_) => "Axes",
        Variant::Faces(_) => "Faces",
        Variant::BrickColor(_) => "BrickColor",
        Variant::CFrame(_) => "CFrame",
        Variant::OptionalCFrame(_) => "CFrame",
        Variant::Color3(_) => "Color3",
        Variant::Color3uint8(_) => "Color3",
        Variant::ColorSequence(_) => "ColorSequence",
        Variant::NumberSequence(_) => "NumberSequence",
        Variant::NumberRange(_) => "NumberRange",
        Variant::Font(_) => "Font",
        Variant::PhysicalProperties(_) => "PhysicalProperties",
        Variant::Ray(_) => "Ray",
        Variant::Rect(_) => "Rect",
        Variant::Region3(_) => "Region3",
        Variant::Region3int16(_) => "Region3int16",
        Variant::SharedString(_) => "SharedString",
        Variant::UDim(_) => "UDim",
        Variant::UDim2(_) => "UDim2",
        Variant::UniqueId(_) => "UniqueId",
        Variant::Vector2(_) => "Vector2",
        Variant::Vector2int16(_) => "Vector2int16",
        Variant::Vector3(_) => "Vector3",
        Variant::Vector3int16(_) => "Vector3int16",
        Variant::SecurityCapabilities(_) => "SecurityCapabilities",
        Variant::Tags(_) => "Tags",
        Variant::Attributes(_) => "Attributes",
        _ => "value",
    }
}
