//! Conversion between [`rbx_variant::Variant`] and Luau values.
//!
//! Primitive variants become plain Lua values. Every datatype this module
//! registers becomes a userdata with the matching `__type`. Instance
//! references cannot be represented here; the core owns the `Instance`
//! userdata and the `Ref` property path.

use mlua::{Lua, Value};
use rbx_math::Color3;
use rbx_variant::{
    Color3uint8, Content, ContentId, CustomPhysicalProperties, EnumValue, ProtectedString,
    SecurityCapabilities, SharedString, Variant, VariantType,
};

use super::{DataTypeResult, DatatypeError};

/// Converts a variant into the Lua value scripts see.
pub(crate) fn variant_to_lua(lua: &Lua, variant: &Variant) -> mlua::Result<Value> {
    Ok(match variant {
        Variant::Bool(value) => Value::Boolean(*value),
        Variant::Int32(value) => Value::Integer(i64::from(*value)),
        Variant::Int64(value) => Value::Integer(*value),
        Variant::Float32(value) => Value::Number(f64::from(*value)),
        Variant::Float64(value) => Value::Number(*value),
        Variant::String(value) => Value::String(lua.create_string(value)?),
        Variant::BinaryString(value) => Value::String(lua.create_string(value)?),
        Variant::ProtectedString(value) => Value::String(lua.create_string(&value.0)?),
        Variant::ContentId(value) => Value::String(lua.create_string(&value.0)?),
        Variant::SharedString(value) => Value::String(lua.create_string(value.as_bytes())?),
        Variant::Content(Content::None) => Value::Nil,
        Variant::Content(Content::Uri(uri)) => Value::String(lua.create_string(uri)?),
        Variant::Content(Content::Object(_)) => {
            return Err(unsupported("Content::Object"));
        }
        Variant::Enum(value) => Value::Integer(i64::from(value.0)),
        Variant::SecurityCapabilities(value) => Value::Integer(value.0 as i64),
        Variant::Color3uint8(value) => Value::UserData(super::create_userdata(
            lua,
            Color3::new(
                f32::from(value.r) / 255.0,
                f32::from(value.g) / 255.0,
                f32::from(value.b) / 255.0,
            ),
        )?),
        Variant::Axes(value) => Value::UserData(super::create_userdata(lua, *value)?),
        Variant::Faces(value) => Value::UserData(super::create_userdata(lua, *value)?),
        Variant::BrickColor(value) => Value::UserData(super::create_userdata(lua, *value)?),
        Variant::CFrame(value) => Value::UserData(super::create_userdata(lua, *value)?),
        Variant::OptionalCFrame(Some(value)) => {
            Value::UserData(super::create_userdata(lua, *value)?)
        }
        Variant::OptionalCFrame(None) => Value::Nil,
        Variant::Color3(value) => Value::UserData(super::create_userdata(lua, *value)?),
        Variant::ColorSequence(value) => {
            Value::UserData(super::create_userdata(lua, value.clone())?)
        }
        Variant::NumberSequence(value) => {
            Value::UserData(super::create_userdata(lua, value.clone())?)
        }
        Variant::NumberRange(value) => Value::UserData(super::create_userdata(lua, *value)?),
        Variant::Font(value) => Value::UserData(super::create_userdata(lua, value.clone())?),
        Variant::PhysicalProperties(Some(value)) => {
            Value::UserData(super::create_userdata(lua, *value)?)
        }
        Variant::PhysicalProperties(None) => Value::Nil,
        Variant::Ray(value) => Value::UserData(super::create_userdata(lua, *value)?),
        Variant::Rect(value) => Value::UserData(super::create_userdata(lua, *value)?),
        Variant::Ref(None) => Value::Nil,
        Variant::Ref(Some(_)) => return Err(unsupported("a non-nil Ref")),
        Variant::Region3(value) => Value::UserData(super::create_userdata(lua, *value)?),
        Variant::Region3int16(value) => Value::UserData(super::create_userdata(lua, *value)?),
        Variant::UDim(value) => Value::UserData(super::create_userdata(lua, *value)?),
        Variant::UDim2(value) => Value::UserData(super::create_userdata(lua, *value)?),
        Variant::Vector2(value) => Value::UserData(super::create_userdata(lua, *value)?),
        Variant::Vector2int16(value) => Value::UserData(super::create_userdata(lua, *value)?),
        Variant::Vector3(value) => Value::UserData(super::create_userdata(lua, *value)?),
        Variant::Vector3int16(value) => Value::UserData(super::create_userdata(lua, *value)?),
        other => {
            return Err(unsupported(&format!("{:?}", other.ty())));
        }
    })
}

fn unsupported(name: &str) -> mlua::Error {
    DatatypeError::UnsupportedVariant(name.to_string()).into()
}

/// Extracts the numeric input of an integer property, accepting the engine's
/// `DateTime` datatype as its millisecond value.
///
/// The chat packages place a `TextChatMessage.Timestamp` (`DateTime`) in a
/// `LayoutOrder`; the native property setter coerces it to the millisecond
/// count rather than rejecting the write.
fn numeric_input(value: &Value) -> DataTypeResult<i64> {
    if let Value::UserData(userdata) = value
        && let Ok(date_time) = userdata.borrow::<super::LuaType<super::datetime::DateTime>>()
    {
        return Ok(date_time.0.millis);
    }
    super::integer(value)
}

/// Converts a Lua value into the variant type a property expects.
pub(crate) fn lua_to_variant(
    value: &Value,
    expected: VariantType,
) -> Result<Variant, DatatypeError> {
    Ok(match expected {
        VariantType::Bool => Variant::Bool(boolean(value)?),
        VariantType::Int32 => {
            // A number assigned to an int property saturates at the property's
            // width instead of raising: `math.huge` asks for the largest int.
            let integer = numeric_input(value)?;
            Variant::Int32(integer.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32)
        }
        VariantType::Int64 => Variant::Int64(numeric_input(value)?),
        VariantType::Float32 => Variant::Float32(super::number(value)?),
        VariantType::Float64 => Variant::Float64(float64(value)?),
        VariantType::String => Variant::String(super::string(value)?),
        VariantType::BinaryString => Variant::BinaryString(bytes(value)?),
        VariantType::ProtectedString => {
            Variant::ProtectedString(ProtectedString(super::string(value)?))
        }
        VariantType::ContentId => Variant::ContentId(ContentId(super::string(value)?)),
        VariantType::SharedString => Variant::SharedString(SharedString::new(bytes(value)?)),
        VariantType::Content => match value {
            Value::Nil => Variant::Content(Content::None),
            Value::String(_) => Variant::Content(Content::Uri(super::string(value)?)),
            other => {
                return Err(DatatypeError::UnexpectedType {
                    expected: "nil or a content string",
                    found: other.type_name(),
                });
            }
        },
        VariantType::Enum => {
            let integer = super::integer(value)?;
            Variant::Enum(EnumValue(u32::try_from(integer).map_err(|_| {
                DatatypeError::InvalidArgument("enum value is outside 0..=u32::MAX".into())
            })?))
        }
        VariantType::SecurityCapabilities => {
            let integer = super::integer(value)?;
            Variant::SecurityCapabilities(SecurityCapabilities(integer as u64))
        }
        VariantType::Color3uint8 => {
            let color = super::userdata::<Color3>(value, "Color3")?;
            Variant::Color3uint8(Color3uint8 {
                r: channel_byte(color.r),
                g: channel_byte(color.g),
                b: channel_byte(color.b),
            })
        }
        VariantType::Axes => Variant::Axes(super::userdata(value, "Axes")?),
        VariantType::Faces => Variant::Faces(super::userdata(value, "Faces")?),
        VariantType::BrickColor => Variant::BrickColor(super::userdata(value, "BrickColor")?),
        VariantType::CFrame => Variant::CFrame(super::userdata(value, "CFrame")?),
        VariantType::OptionalCFrame => match value {
            Value::Nil => Variant::OptionalCFrame(None),
            _ => Variant::OptionalCFrame(Some(super::userdata(value, "CFrame")?)),
        },
        VariantType::Color3 => Variant::Color3(super::userdata(value, "Color3")?),
        VariantType::ColorSequence => {
            Variant::ColorSequence(super::userdata(value, "ColorSequence")?)
        }
        VariantType::NumberSequence => {
            Variant::NumberSequence(super::userdata(value, "NumberSequence")?)
        }
        VariantType::NumberRange => Variant::NumberRange(super::userdata(value, "NumberRange")?),
        VariantType::Font => Variant::Font(super::userdata(value, "Font")?),
        VariantType::PhysicalProperties => match value {
            Value::Nil => Variant::PhysicalProperties(None),
            _ => Variant::PhysicalProperties(Some(super::userdata::<CustomPhysicalProperties>(
                value,
                "PhysicalProperties",
            )?)),
        },
        VariantType::Ray => Variant::Ray(super::userdata(value, "Ray")?),
        VariantType::Rect => Variant::Rect(super::userdata(value, "Rect")?),
        VariantType::Ref => match value {
            Value::Nil => Variant::Ref(None),
            _ => {
                return Err(DatatypeError::UnexpectedType {
                    expected: "nil (instance references are owned by the core)",
                    found: value.type_name(),
                });
            }
        },
        VariantType::Region3 => Variant::Region3(super::userdata(value, "Region3")?),
        VariantType::Region3int16 => Variant::Region3int16(super::userdata(value, "Region3int16")?),
        VariantType::UDim => Variant::UDim(super::userdata(value, "UDim")?),
        VariantType::UDim2 => Variant::UDim2(super::userdata(value, "UDim2")?),
        VariantType::Vector2 => Variant::Vector2(super::userdata(value, "Vector2")?),
        VariantType::Vector2int16 => Variant::Vector2int16(super::userdata(value, "Vector2int16")?),
        VariantType::Vector3 => Variant::Vector3(super::userdata(value, "Vector3")?),
        VariantType::Vector3int16 => Variant::Vector3int16(super::userdata(value, "Vector3int16")?),
        other => {
            return Err(DatatypeError::UnsupportedVariant(format!("{other:?}")));
        }
    })
}

fn boolean(value: &Value) -> DataTypeResult<bool> {
    match value {
        Value::Boolean(boolean) => Ok(*boolean),
        other => Err(DatatypeError::UnexpectedType {
            expected: "a boolean",
            found: other.type_name(),
        }),
    }
}

fn float64(value: &Value) -> DataTypeResult<f64> {
    match value {
        Value::Number(number) => Ok(*number),
        Value::Integer(integer) => Ok(*integer as f64),
        other => Err(DatatypeError::UnexpectedType {
            expected: "a number",
            found: other.type_name(),
        }),
    }
}

fn bytes(value: &Value) -> DataTypeResult<Vec<u8>> {
    match value {
        Value::String(text) => Ok(text.as_bytes().to_vec()),
        other => Err(DatatypeError::UnexpectedType {
            expected: "a string",
            found: other.type_name(),
        }),
    }
}

fn channel_byte(channel: f32) -> u8 {
    (channel.clamp(0.0, 1.0) * 255.0).round() as u8
}
