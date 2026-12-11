//! Conversion between [`Variant`] property values and Luau values.
//!
//! Primitives, instance references and enum items are bridged here. Every
//! other variant type is delegated to [`crate::datatypes`], which owns the
//! constructor tables and the value arithmetic. The Lua-to-variant direction
//! needs the declared property type when one is known; otherwise it infers
//! the datatype from the userdata's `__type`.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{Lua, Value};
use rbx_variant::{EnumValue, Variant, VariantType};

use crate::datatypes;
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
            Some(referent) => {
                let instance = host.borrow().instance(*referent);
                match instance {
                    Some(instance) => Ok(Value::UserData(instance_api::instance_value(
                        lua, host, &instance,
                    )?)),
                    None => Ok(Value::Nil),
                }
            }
            None => Ok(Value::Nil),
        },
        Variant::Enum(EnumValue(value)) => enum_api::item_by_value(lua, host, *value),
        other => datatypes::variant_to_lua(lua, other).map_err(ScriptError::from),
    }
}

/// Converts a Luau value into a stored variant.
///
/// `expected` is the declared type of the destination property or attribute.
/// With `None`, primitives are converted directly and datatype userdata is
/// recognised by its `__type` name.
pub(crate) fn lua_to_variant(
    _lua: &Lua,
    _host: &Rc<RefCell<HostState>>,
    value: &Value,
    expected: Option<VariantType>,
) -> Result<Variant, ScriptError> {
    if let Value::UserData(userdata) = value {
        if userdata.is::<InstanceData>() {
            let instance = userdata
                .borrow::<InstanceData>()
                .map_err(|error| ScriptError::Lua(error.to_string()))?
                .instance
                .clone();
            return Ok(Variant::Ref(Some(instance.referent())));
        }
        if userdata.is::<EnumItemData>() {
            let item = userdata
                .borrow::<EnumItemData>()
                .map_err(|error| ScriptError::Lua(error.to_string()))?;
            return Ok(Variant::Enum(EnumValue(item.value)));
        }
    }
    match expected {
        Some(VariantType::Ref) => match value {
            Value::Nil => Ok(Variant::Ref(None)),
            other => Err(ScriptError::UnsupportedValue(format!(
                "{} for an instance reference",
                other.type_name()
            ))),
        },
        Some(VariantType::Enum) => match value {
            Value::Integer(number) => Ok(Variant::Enum(EnumValue(
                u32::try_from(*number)
                    .map_err(|_| ScriptError::UnsupportedValue("enum value".to_owned()))?,
            ))),
            Value::Number(number) if number.is_finite() && *number >= 0.0 => {
                Ok(Variant::Enum(EnumValue(*number as u32)))
            }
            other => Err(ScriptError::UnsupportedValue(format!(
                "{} for an enum",
                other.type_name()
            ))),
        },
        Some(VariantType::String) => match value {
            Value::String(text) => Ok(Variant::String(
                text.to_str()
                    .map_err(|error| ScriptError::Lua(error.to_string()))?
                    .to_string(),
            )),
            Value::Integer(number) => Ok(Variant::String(number.to_string())),
            Value::Number(number) => Ok(Variant::String(number.to_string())),
            Value::Boolean(value) => Ok(Variant::String(value.to_string())),
            other => Err(ScriptError::UnsupportedValue(format!(
                "{} for a string property",
                other.type_name()
            ))),
        },
        Some(expected) => datatypes::lua_to_variant(value, expected)
            .map_err(|error| ScriptError::Lua(error.to_string())),
        None => match value {
            Value::Nil => Err(ScriptError::UnsupportedValue("nil".to_owned())),
            Value::Boolean(value) => Ok(Variant::Bool(*value)),
            Value::Integer(value) => Ok(Variant::Float64(*value as f64)),
            Value::Number(value) => Ok(Variant::Float64(*value)),
            Value::Vector(vector) => Ok(Variant::Vector3(rbx_math::Vector3::new(
                vector.x(),
                vector.y(),
                vector.z(),
            ))),
            Value::String(value) => Ok(Variant::String(
                value
                    .to_str()
                    .map_err(|error| ScriptError::Lua(error.to_string()))?
                    .to_string(),
            )),
            Value::UserData(userdata) => {
                let name = userdata
                    .type_name()
                    .map_err(|error| ScriptError::Lua(error.to_string()))?
                    .to_string_lossy();
                let expected = datatype_variant_type(&name)
                    .ok_or_else(|| ScriptError::DatatypeNotBridged(name.clone()))?;
                datatypes::lua_to_variant(value, expected)
                    .map_err(|error| ScriptError::Lua(error.to_string()))
            }
            other => Err(ScriptError::UnsupportedValue(other.type_name().to_owned())),
        },
    }
}

/// Maps a script-visible datatype name to its variant type.
fn datatype_variant_type(name: &str) -> Option<VariantType> {
    Some(match name {
        "Vector2" => VariantType::Vector2,
        "Vector3" => VariantType::Vector3,
        "Vector2int16" => VariantType::Vector2int16,
        "Vector3int16" => VariantType::Vector3int16,
        "CFrame" => VariantType::CFrame,
        "Color3" => VariantType::Color3,
        "UDim" => VariantType::UDim,
        "UDim2" => VariantType::UDim2,
        "Rect" => VariantType::Rect,
        "NumberRange" => VariantType::NumberRange,
        "NumberSequence" => VariantType::NumberSequence,
        "ColorSequence" => VariantType::ColorSequence,
        "Ray" => VariantType::Ray,
        "Region3" => VariantType::Region3,
        "Region3int16" => VariantType::Region3int16,
        "Faces" => VariantType::Faces,
        "Axes" => VariantType::Axes,
        "BrickColor" => VariantType::BrickColor,
        "Font" => VariantType::Font,
        "PhysicalProperties" => VariantType::PhysicalProperties,
        "Content" => VariantType::Content,
        "SharedString" => VariantType::SharedString,
        "UniqueId" => VariantType::UniqueId,
        _ => return None,
    })
}
