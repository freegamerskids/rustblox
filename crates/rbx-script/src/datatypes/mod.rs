//! Engine value datatypes exposed to Luau as userdata.
//!
//! The host registers a global constructor table for every datatype this
//! module owns. Values round-trip between [`rbx_variant::Variant`] and Lua
//! through [`variant_to_lua`] and [`lua_to_variant`].

pub(crate) mod animation;
mod cframe;
mod color;
mod convert;
mod datetime;
mod font;
mod geometry;
pub(crate) mod input_object;
pub(crate) mod path;
pub(crate) mod query;
mod random;
mod sequences;
pub(crate) mod terrain_region;
pub(crate) mod tween;
mod ui;
mod vectors;

#[cfg(test)]
mod tests;

use std::fmt;

use mlua::{AnyUserData, Lua, UserData, Value};
use rbx_math::{Axis, NormalId};

#[allow(unused_imports)]
pub(crate) use convert::{lua_to_variant, variant_to_lua};

/// Local wrapper that lets this crate implement `mlua::UserData` for value
/// types owned by `rbx-math` and `rbx-variant` without breaking the orphan
/// rule.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LuaType<T>(pub T);

impl<T> std::ops::Deref for LuaType<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T> std::ops::DerefMut for LuaType<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

/// Creates a datatype userdata from an owned value.
pub(crate) fn create_userdata<T: 'static>(lua: &Lua, value: T) -> mlua::Result<AnyUserData>
where
    LuaType<T>: UserData,
{
    lua.create_userdata(LuaType(value))
}

/// Creates a `DateTime` userdata from milliseconds since the Unix epoch.
///
/// Text-chat messages carry their timestamp this way: the property type is the
/// `DateTime` datatype, which has no `Variant` representation.
pub(crate) fn datetime_value(lua: &Lua, millis: i64) -> mlua::Result<Value> {
    Ok(Value::UserData(create_userdata(
        lua,
        datetime::DateTime { millis },
    )?))
}

/// Looks up an engine axis by its documented name, case-insensitively.
pub(super) fn axis(name: &str) -> Option<Axis> {
    if name.eq_ignore_ascii_case("X") {
        Some(Axis::X)
    } else if name.eq_ignore_ascii_case("Y") {
        Some(Axis::Y)
    } else if name.eq_ignore_ascii_case("Z") {
        Some(Axis::Z)
    } else {
        None
    }
}

/// Looks up a box face by its documented name, case-insensitively.
pub(super) fn normal_id(name: &str) -> Option<NormalId> {
    if name.eq_ignore_ascii_case("Right") {
        Some(NormalId::Right)
    } else if name.eq_ignore_ascii_case("Top") {
        Some(NormalId::Top)
    } else if name.eq_ignore_ascii_case("Back") {
        Some(NormalId::Back)
    } else if name.eq_ignore_ascii_case("Left") {
        Some(NormalId::Left)
    } else if name.eq_ignore_ascii_case("Bottom") {
        Some(NormalId::Bottom)
    } else if name.eq_ignore_ascii_case("Front") {
        Some(NormalId::Front)
    } else {
        None
    }
}

/// Why a Lua value could not be converted to or from an engine datatype.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum DatatypeError {
    /// A value did not have the required Lua type.
    UnexpectedType {
        /// What the conversion required, such as `"a number"`.
        expected: &'static str,
        /// The Lua type that was found.
        found: &'static str,
    },
    /// A userdata did not hold the required engine datatype.
    UnexpectedUserData {
        /// The datatype name the conversion required.
        expected: &'static str,
        /// The datatype or Lua type that was found.
        found: String,
    },
    /// A required argument was missing.
    MissingArgument {
        /// The call that required the argument.
        call: &'static str,
    },
    /// A constructor or method rejected its arguments.
    InvalidArgument(String),
    /// A variant has no Lua representation in this module.
    UnsupportedVariant(String),
    /// An arithmetic operation received an operand it cannot combine.
    UnsupportedOperand {
        /// The operation, such as `"Vector3 addition"`.
        operation: &'static str,
        /// The datatype or Lua type that was found.
        found: String,
    },
}

impl fmt::Display for DatatypeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedType { expected, found } => {
                write!(f, "expected {expected}, found {found}")
            }
            Self::UnexpectedUserData { expected, found } => {
                write!(f, "expected {expected}, found {found}")
            }
            Self::MissingArgument { call } => {
                write!(f, "{call} is missing a required argument")
            }
            Self::InvalidArgument(message) => f.write_str(message),
            Self::UnsupportedVariant(name) => {
                write!(f, "no Lua representation for the {name} variant")
            }
            Self::UnsupportedOperand { operation, found } => {
                write!(f, "{operation} does not support a {found} operand")
            }
        }
    }
}

impl std::error::Error for DatatypeError {}

impl From<DatatypeError> for mlua::Error {
    fn from(error: DatatypeError) -> Self {
        Self::RuntimeError(error.to_string())
    }
}

/// A result whose error explains which datatype conversion failed.
pub(super) type DataTypeResult<T> = Result<T, DatatypeError>;

/// Installs every datatype constructor table as a Lua global.
pub(crate) fn register(lua: &Lua) -> mlua::Result<()> {
    vectors::register(lua)?;
    cframe::register(lua)?;
    color::register(lua)?;
    datetime::register(lua)?;
    ui::register(lua)?;
    geometry::register(lua)?;
    path::register(lua)?;
    random::register(lua)?;
    query::register(lua)?;
    sequences::register(lua)?;
    font::register(lua)?;
    tween::register(lua)?;
    crate::curve_api::register(lua)?;
    Ok(())
}

/// Reads a number from a non-optional argument position.
pub(crate) fn number(value: &Value) -> DataTypeResult<f32> {
    match value {
        Value::Number(number) => Ok(*number as f32),
        Value::Integer(integer) => Ok(*integer as f32),
        other => Err(DatatypeError::UnexpectedType {
            expected: "a number",
            found: other.type_name(),
        }),
    }
}

/// Reads a number argument, using `default` when it is absent or `nil`.
pub(super) fn number_at(args: &[Value], index: usize, default: f32) -> DataTypeResult<f32> {
    match args.get(index) {
        None | Some(Value::Nil) => Ok(default),
        Some(value) => number(value),
    }
}

/// Reads a required number argument.
pub(super) fn required_number(
    args: &[Value],
    index: usize,
    call: &'static str,
) -> DataTypeResult<f32> {
    match args.get(index) {
        None | Some(Value::Nil) => Err(DatatypeError::MissingArgument { call }),
        Some(value) => number(value),
    }
}

/// Reads a value that must be a Lua string.
pub(super) fn string(value: &Value) -> DataTypeResult<String> {
    match value {
        Value::String(text) => text
            .to_str()
            .map(|text| text.to_string())
            .map_err(|_| DatatypeError::InvalidArgument("string is not valid UTF-8".into())),
        other => Err(DatatypeError::UnexpectedType {
            expected: "a string",
            found: other.type_name(),
        }),
    }
}

/// Reads a required string argument.
pub(super) fn required_string(
    args: &[Value],
    index: usize,
    call: &'static str,
) -> DataTypeResult<String> {
    match args.get(index) {
        None | Some(Value::Nil) => Err(DatatypeError::MissingArgument { call }),
        Some(value) => string(value),
    }
}

/// Reads a value that must be a userdata of datatype `T`.
pub(crate) fn userdata<T: Clone + 'static>(
    value: &Value,
    expected: &'static str,
) -> DataTypeResult<T> {
    match value {
        Value::UserData(userdata) if userdata.is::<LuaType<T>>() => userdata
            .borrow::<LuaType<T>>()
            .map(|value| value.0.clone())
            .map_err(|error| DatatypeError::InvalidArgument(error.to_string())),
        // Compiled application modules carry constants as Luau's native
        // `vector` type; accept them wherever a `Vector3` is expected.
        Value::Vector(vector)
            if std::any::TypeId::of::<T>() == std::any::TypeId::of::<rbx_math::Vector3>() =>
        {
            let vector = rbx_math::Vector3::new(vector.x(), vector.y(), vector.z());
            let boxed: Box<dyn std::any::Any> = Box::new(vector);
            match boxed.downcast::<T>() {
                Ok(value) => Ok(*value),
                Err(_) => Err(DatatypeError::UnexpectedUserData {
                    expected,
                    found: "vector".to_owned(),
                }),
            }
        }
        other => Err(DatatypeError::UnexpectedUserData {
            expected,
            found: describe(other),
        }),
    }
}

/// Reads a required userdata argument of datatype `T`.
pub(super) fn required_userdata<T: Clone + 'static>(
    args: &[Value],
    index: usize,
    expected: &'static str,
    call: &'static str,
) -> DataTypeResult<T> {
    match args.get(index) {
        None | Some(Value::Nil) => Err(DatatypeError::MissingArgument { call }),
        Some(value) => userdata(value, expected),
    }
}

/// Reads an optional userdata argument; `nil` and absence become `None`.
#[allow(dead_code)]
pub(super) fn optional_userdata<T: Clone + 'static>(
    args: &[Value],
    index: usize,
    expected: &'static str,
) -> DataTypeResult<Option<T>> {
    match args.get(index) {
        None | Some(Value::Nil) => Ok(None),
        Some(value) => userdata(value, expected).map(Some),
    }
}

/// Interprets an optional argument with Lua truthiness, where `nil` and
/// absence are false.
pub(super) fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Nil) => false,
        Some(Value::Boolean(boolean)) => *boolean,
        Some(_) => true,
    }
}

/// A human-readable name for a value, preferring its `__type` for userdata.
pub(crate) fn describe(value: &Value) -> String {
    match value {
        Value::UserData(userdata) => userdata
            .type_name()
            .map(|name| name.to_string_lossy())
            .unwrap_or_else(|_| "userdata".into()),
        other => other.type_name().to_string(),
    }
}

/// Compares two Lua values as userdata of datatype `T`.
pub(super) fn eq_pair<T: PartialEq + 'static>(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::UserData(left), Value::UserData(right))
            if left.is::<LuaType<T>>() && right.is::<LuaType<T>>() =>
        {
            match (left.borrow::<LuaType<T>>(), right.borrow::<LuaType<T>>()) {
                (Ok(left), Ok(right)) => left.0 == right.0,
                _ => false,
            }
        }
        _ => false,
    }
}

/// Formats a list of floats the way every component datatype's `tostring`
/// does: decimal components separated by `", "`.
pub(super) fn components(values: &[f32]) -> String {
    use std::fmt::Write as _;

    let mut text = String::new();
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            text.push_str(", ");
        }
        let _ = write!(text, "{value}");
    }
    text
}

/// Reads exactly `N` numbers, rejecting any other argument count.
pub(super) fn fixed_numbers<const N: usize>(
    args: &[Value],
    call: &'static str,
) -> DataTypeResult<[f32; N]> {
    if args.len() != N {
        return Err(DatatypeError::InvalidArgument(format!(
            "{call} expects {N} arguments, found {}",
            args.len()
        )));
    }
    let mut numbers = [0.0; N];
    for (index, slot) in numbers.iter_mut().enumerate() {
        *slot = number(&args[index])?;
    }
    Ok(numbers)
}

/// Parses an integer-valued number argument with Luau's saturating
/// number-to-integer conversion.
///
/// Finite numbers truncate toward zero. Values outside the 64-bit range and
/// the infinities saturate to `i64::MIN`/`i64::MAX`, and `NaN` becomes zero.
/// This is the conversion the client applies to a number assigned to an
/// integer property or passed to an integer parameter: `math.huge` is a
/// common way for scripts to ask for the largest int, for example a
/// `ScreenGui.DisplayOrder` that must stay above every other layer, and it
/// must not raise.
pub(super) fn integer(value: &Value) -> DataTypeResult<i64> {
    match value {
        Value::Integer(integer) => Ok(*integer),
        Value::Number(number) => Ok(number_to_integer(*number)),
        other => Err(DatatypeError::UnexpectedType {
            expected: "an integer",
            found: other.type_name(),
        }),
    }
}

/// The saturating 64-bit conversion behind [`integer`].
///
/// `i64::MAX as f64` rounds up to 2^63, so a value at or above it saturates
/// before the cast; a value exactly at `i64::MIN` is representable.
pub(super) fn number_to_integer(number: f64) -> i64 {
    if number.is_nan() {
        0
    } else if number >= 9_223_372_036_854_775_808.0 {
        i64::MAX
    } else if number <= -9_223_372_036_854_775_808.0 {
        i64::MIN
    } else {
        number.trunc() as i64
    }
}
