//! `FloatCurve`, `ValueCurve`, `RotationCurve`, `EulerRotationCurve`,
//! `Vector3Curve`, `CompositeValueCurve` and `MarkerCurve`, plus the three
//! key datatypes.
//!
//! The key lists are host state, not instance properties: the reflected
//! surface has no per-key properties, only `Length` and (for `ValueCurve`)
//! `ValueType`. Keys are held per curve instance in
//! [`HostState::curves`](crate::host::HostState) and re-exposed as fresh key
//! objects by the getters, matching the documented "copy" contract.
//!
//! Semantics follow the Creator Hub reference (2026-12-12 snapshot):
//!
//! - indices are one-based and key times are seconds;
//! - `GetKeyIndicesAtTime` returns `{before, after}`, `{0, 0}` when empty;
//! - `GetValueAtTime` uses the earlier key's `Interpolation`, holds the
//!   endpoint value outside the key range and returns `nil` for an empty
//!   numeric curve (a `RotationCurve` returns the identity `CFrame`);
//! - `InsertKey`/`InsertKeyValue`/`SetKeys` return `{added, index}` or a count,
//!   sort ascending and replace a key at an equal time;
//! - `ValueCurve` rejects a value whose type differs from the curve's type;
//! - the component curves of `EulerRotationCurve`, `Vector3Curve` and
//!   `CompositeValueCurve` are child `FloatCurve`s, created on demand.
//!
//! Cubic rotation segments are evaluated as a spherical interpolation of the
//! two rotations; the scalar tangents of a `RotationCurveKey` do not reshape
//! that segment. This is a documented limitation: the reference does not
//! define how a scalar tangent maps to a rotation, and nothing in this host
//! produces cubic rotation curves.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use mlua::{
    AnyUserData, Function, Lua, MetaMethod, Table, UserData, UserDataFields, UserDataMethods,
    Value, Variadic,
};
use rbx_dom::Instance;
use rbx_math::{CFrame, Color3, Vector2, Vector3};
use rbx_variant::{NumberRange, Rect, Ref, UDim, UDim2, Variant, VariantType};

use crate::convert::{lua_to_variant, variant_to_lua};
use crate::datatypes;
use crate::enum_api;
use crate::error::ScriptError;
use crate::host::HostState;
use crate::instance_api::InstanceData;

/// `KeyInterpolationMode.Cubic`.
pub(crate) const INTERPOLATION_CUBIC: u32 = 2;

/// One stored key. The value shape depends on the curve class.
#[derive(Debug, Clone, PartialEq)]
struct StoredKey {
    time: f64,
    value: CurveValue,
    interpolation: u32,
    left_tangent: Option<f64>,
    right_tangent: Option<f64>,
}

/// The per-curve storage behind one instance.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct CurveData {
    keys: Vec<StoredKey>,
    /// The `ValueCurveKey.Value` type of a `ValueCurve`'s keys, once known.
    value_type: Option<VariantType>,
}

/// A key value by curve kind.
#[derive(Debug, Clone, PartialEq)]
enum CurveValue {
    Float(f64),
    Variant(Variant),
    Rotation(CFrame),
    Marker(String),
}

/// The curve keys of one context, keyed by instance.
pub(crate) type CurveStates = HashMap<Ref, CurveData>;

impl CurveValue {
    fn as_float(&self) -> Option<f64> {
        match self {
            Self::Float(value) => Some(*value),
            _ => None,
        }
    }
}

/// The stored curve behind an instance, creating an empty one on demand.
fn curve_state(host: &Rc<RefCell<HostState>>, referent: Ref) -> CurveData {
    host.borrow()
        .curves
        .get(&referent)
        .cloned()
        .unwrap_or_default()
}

/// Replaces the stored curve behind an instance.
fn store_curve(host: &Rc<RefCell<HostState>>, referent: Ref, data: &CurveData) {
    host.borrow_mut().curves.insert(referent, data.clone());
}

/// Drops the stored keys of a destroyed instance.
pub(crate) fn instance_destroyed(host: &Rc<RefCell<HostState>>, referent: rbx_variant::Ref) {
    host.borrow_mut().curves.remove(&referent);
}

/// Creates the `FloatCurveKey`, `RotationCurveKey` and `ValueCurveKey`
/// constructor tables.
pub(crate) fn register(lua: &Lua) -> mlua::Result<()> {
    let globals = lua.globals();
    globals.set("FloatCurveKey", float_key_table(lua)?)?;
    globals.set("RotationCurveKey", rotation_key_table(lua)?)?;
    globals.set("ValueCurveKey", value_key_table(lua)?)?;
    Ok(())
}

/// The interpolation enum item for a numeric value.
fn interpolation_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    value: u32,
) -> mlua::Result<Value> {
    let items = {
        let state = host.borrow();
        state
            .metadata
            .enum_items("KeyInterpolationMode")
            .unwrap_or_default()
    };
    if let Some((name, _)) = items.iter().find(|(_, item)| *item == value) {
        let item = enum_api::item_value(lua, host, "KeyInterpolationMode", name)
            .map_err(mlua::Error::from)?;
        return Ok(Value::UserData(item));
    }
    Ok(Value::Integer(i64::from(value)))
}

/// Reads a `KeyInterpolationMode` argument or defaults it.
fn interpolation_arg(value: Option<&Value>, default: u32, call: &str) -> mlua::Result<u32> {
    let Some(value) = value else {
        return Ok(default);
    };
    if matches!(value, Value::Nil) {
        return Ok(default);
    }
    let number = match value {
        Value::UserData(userdata) if userdata.is::<enum_api::EnumItemData>() => userdata
            .borrow::<enum_api::EnumItemData>()
            .map(|item| item.value)
            .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?,
        Value::Integer(number) if (0..=2).contains(number) => *number as u32,
        Value::Number(number) if (0.0..=2.0).contains(number) => *number as u32,
        other => {
            return Err(mlua::Error::RuntimeError(format!(
                "invalid argument to '{call}' (KeyInterpolationMode expected, got {})",
                other.type_name()
            )));
        }
    };
    if number > 2 {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{call}' (KeyInterpolationMode expected)"
        )));
    }
    Ok(number)
}

/// Checks that a tangent is only read on a key whose segment can use it.
fn check_right_tangent(interpolation: u32) -> mlua::Result<()> {
    if interpolation == INTERPOLATION_CUBIC {
        Ok(())
    } else {
        Err(mlua::Error::RuntimeError(
            "RightTangent can only be set on a key with Cubic interpolation".to_owned(),
        ))
    }
}

/// A `FloatCurveKey` value.
pub(crate) struct FloatCurveKeyValue {
    time: f64,
    value: f64,
    interpolation: u32,
    left_tangent: Option<f64>,
    right_tangent: Option<f64>,
    host: Rc<RefCell<HostState>>,
}

impl UserData for FloatCurveKeyValue {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field("__type", "FloatCurveKey");
        fields.add_field_method_get("Time", |_, this| Ok(this.time));
        fields.add_field_method_set("Time", |_, this, value: Value| {
            this.time = number(&value, "FloatCurveKey.Time")?;
            Ok(())
        });
        fields.add_field_method_get("Value", |_, this| Ok(this.value));
        fields.add_field_method_set("Value", |_, this, value: Value| {
            this.value = number(&value, "FloatCurveKey.Value")?;
            Ok(())
        });
        fields.add_field_method_get("Interpolation", |lua, this| {
            interpolation_value(lua, &this.host, this.interpolation)
        });
        fields.add_field_method_set("Interpolation", |_, this, value: Value| {
            let interpolation =
                interpolation_arg(Some(&value), INTERPOLATION_CUBIC, "Interpolation")?;
            this.interpolation = interpolation;
            if interpolation != INTERPOLATION_CUBIC {
                this.right_tangent = None;
            }
            Ok(())
        });
        fields.add_field_method_get("LeftTangent", |_, this| Ok(this.left_tangent));
        fields.add_field_method_set("LeftTangent", |_, this, value: Value| {
            this.left_tangent = optional_number(&value, "FloatCurveKey.LeftTangent")?;
            Ok(())
        });
        fields.add_field_method_get("RightTangent", |_, this| Ok(this.right_tangent));
        fields.add_field_method_set("RightTangent", |_, this, value: Value| {
            check_right_tangent(this.interpolation)?;
            this.right_tangent = optional_number(&value, "FloatCurveKey.RightTangent")?;
            Ok(())
        });
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, this, ()| {
            Ok(format!(
                "FloatCurveKey(Time:{} Value:{} Interpolation:{})",
                this.time, this.value, this.interpolation
            ))
        });
        methods.add_meta_function(MetaMethod::Eq, |_, (left, right): (Value, Value)| {
            Ok(float_key(&left)
                .zip(float_key(&right))
                .is_some_and(|(left, right)| left == right))
        });
    }
}

impl Clone for FloatCurveKeyValue {
    fn clone(&self) -> Self {
        Self {
            time: self.time,
            value: self.value,
            interpolation: self.interpolation,
            left_tangent: self.left_tangent,
            right_tangent: self.right_tangent,
            host: Rc::clone(&self.host),
        }
    }
}

impl PartialEq for FloatCurveKeyValue {
    fn eq(&self, other: &Self) -> bool {
        self.time == other.time
            && self.value == other.value
            && self.interpolation == other.interpolation
            && self.left_tangent == other.left_tangent
            && self.right_tangent == other.right_tangent
    }
}

/// A `RotationCurveKey` value.
pub(crate) struct RotationCurveKeyValue {
    time: f64,
    value: CFrame,
    interpolation: u32,
    left_tangent: Option<f64>,
    right_tangent: Option<f64>,
    host: Rc<RefCell<HostState>>,
}

impl UserData for RotationCurveKeyValue {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field("__type", "RotationCurveKey");
        fields.add_field_method_get("Time", |_, this| Ok(this.time));
        fields.add_field_method_set("Time", |_, this, value: Value| {
            this.time = number(&value, "RotationCurveKey.Time")?;
            Ok(())
        });
        fields.add_field_method_get("Value", |lua, this| {
            Ok(Value::UserData(datatypes::create_userdata(
                lua, this.value,
            )?))
        });
        fields.add_field_method_set("Value", |_, this, value: Value| {
            this.value =
                datatypes::userdata::<CFrame>(&value, "CFrame").map_err(mlua::Error::from)?;
            Ok(())
        });
        fields.add_field_method_get("Interpolation", |lua, this| {
            interpolation_value(lua, &this.host, this.interpolation)
        });
        fields.add_field_method_set("Interpolation", |_, this, value: Value| {
            let interpolation =
                interpolation_arg(Some(&value), INTERPOLATION_CUBIC, "Interpolation")?;
            this.interpolation = interpolation;
            if interpolation != INTERPOLATION_CUBIC {
                this.right_tangent = None;
            }
            Ok(())
        });
        fields.add_field_method_get("LeftTangent", |_, this| Ok(this.left_tangent));
        fields.add_field_method_set("LeftTangent", |_, this, value: Value| {
            this.left_tangent = optional_number(&value, "RotationCurveKey.LeftTangent")?;
            Ok(())
        });
        fields.add_field_method_get("RightTangent", |_, this| Ok(this.right_tangent));
        fields.add_field_method_set("RightTangent", |_, this, value: Value| {
            check_right_tangent(this.interpolation)?;
            this.right_tangent = optional_number(&value, "RotationCurveKey.RightTangent")?;
            Ok(())
        });
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, this, ()| {
            Ok(format!(
                "RotationCurveKey(Time:{} Interpolation:{})",
                this.time, this.interpolation
            ))
        });
    }
}

impl Clone for RotationCurveKeyValue {
    fn clone(&self) -> Self {
        Self {
            time: self.time,
            value: self.value,
            interpolation: self.interpolation,
            left_tangent: self.left_tangent,
            right_tangent: self.right_tangent,
            host: Rc::clone(&self.host),
        }
    }
}

/// A `ValueCurveKey` value.
pub(crate) struct ValueCurveKeyValue {
    time: f64,
    value: Variant,
    interpolation: u32,
    left_tangent: Option<f64>,
    right_tangent: Option<f64>,
    host: Rc<RefCell<HostState>>,
}

impl UserData for ValueCurveKeyValue {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field("__type", "ValueCurveKey");
        fields.add_field_method_get("Time", |_, this| Ok(this.time));
        fields.add_field_method_set("Time", |_, this, value: Value| {
            this.time = number(&value, "ValueCurveKey.Time")?;
            Ok(())
        });
        fields.add_field_method_get("Value", |lua, this| {
            variant_to_lua(lua, &this.host, &this.value).map_err(mlua::Error::from)
        });
        fields.add_field_method_set("Value", |lua, this, value: Value| {
            this.value =
                lua_to_variant(lua, &this.host, &value, None).map_err(mlua::Error::from)?;
            Ok(())
        });
        fields.add_field_method_get("Interpolation", |lua, this| {
            interpolation_value(lua, &this.host, this.interpolation)
        });
        fields.add_field_method_set("Interpolation", |_, this, value: Value| {
            let interpolation = interpolation_arg(Some(&value), 0, "Interpolation")?;
            this.interpolation = interpolation;
            if interpolation != INTERPOLATION_CUBIC {
                this.right_tangent = None;
            }
            Ok(())
        });
        fields.add_field_method_get("LeftTangent", |_, this| Ok(this.left_tangent));
        fields.add_field_method_set("LeftTangent", |_, this, value: Value| {
            this.left_tangent = optional_number(&value, "ValueCurveKey.LeftTangent")?;
            Ok(())
        });
        fields.add_field_method_get("RightTangent", |_, this| Ok(this.right_tangent));
        fields.add_field_method_set("RightTangent", |_, this, value: Value| {
            check_right_tangent(this.interpolation)?;
            this.right_tangent = optional_number(&value, "ValueCurveKey.RightTangent")?;
            Ok(())
        });
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, this, ()| {
            Ok(format!(
                "ValueCurveKey(Time:{} Interpolation:{})",
                this.time, this.interpolation
            ))
        });
    }
}

impl Clone for ValueCurveKeyValue {
    fn clone(&self) -> Self {
        Self {
            time: self.time,
            value: self.value.clone(),
            interpolation: self.interpolation,
            left_tangent: self.left_tangent,
            right_tangent: self.right_tangent,
            host: Rc::clone(&self.host),
        }
    }
}

/// Creates a `FloatCurveKey` userdata for a host-owned waveform.
pub(crate) fn float_key_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    time: f64,
    value: f64,
    interpolation: u32,
) -> mlua::Result<AnyUserData> {
    lua.create_userdata(FloatCurveKeyValue {
        time,
        value,
        interpolation,
        left_tangent: None,
        right_tangent: None,
        host: Rc::clone(host),
    })
}

/// Extracts `(time, value, interpolation)` from a `FloatCurveKey` value.
pub(crate) fn extract_float_key(value: &Value) -> Option<(f64, f64, u32)> {
    match value {
        Value::UserData(userdata) if userdata.is::<FloatCurveKeyValue>() => {
            let key = userdata.borrow::<FloatCurveKeyValue>().ok()?;
            Some((key.time, key.value, key.interpolation))
        }
        _ => None,
    }
}

/// Builds one key constructor table.
fn key_table(lua: &Lua, constructor: Function) -> mlua::Result<Table> {
    let table: Table = lua.create_table()?;
    table.set("new", constructor)?;
    Ok(table)
}

fn float_key_table(lua: &Lua) -> mlua::Result<Table> {
    let constructor = lua.create_function(|lua, args: Variadic<Value>| {
        let time = number(args.first().unwrap_or(&Value::Nil), "FloatCurveKey.new")?;
        let value = number(args.get(1).unwrap_or(&Value::Nil), "FloatCurveKey.new")?;
        let interpolation =
            interpolation_arg(args.get(2), INTERPOLATION_CUBIC, "FloatCurveKey.new")?;
        let host = crate::instance_api::host_from_lua(lua)?;
        Ok(Value::UserData(lua.create_userdata(
            FloatCurveKeyValue {
                time,
                value,
                interpolation,
                left_tangent: None,
                right_tangent: None,
                host,
            },
        )?))
    })?;
    key_table(lua, constructor)
}

fn rotation_key_table(lua: &Lua) -> mlua::Result<Table> {
    let constructor = lua.create_function(|lua, args: Variadic<Value>| {
        let time = number(args.first().unwrap_or(&Value::Nil), "RotationCurveKey.new")?;
        let value = datatypes::userdata::<CFrame>(args.get(1).unwrap_or(&Value::Nil), "CFrame")
            .map_err(mlua::Error::from)?;
        let interpolation =
            interpolation_arg(args.get(2), INTERPOLATION_CUBIC, "RotationCurveKey.new")?;
        let host = crate::instance_api::host_from_lua(lua)?;
        Ok(Value::UserData(lua.create_userdata(
            RotationCurveKeyValue {
                time,
                value,
                interpolation,
                left_tangent: None,
                right_tangent: None,
                host,
            },
        )?))
    })?;
    key_table(lua, constructor)
}

fn value_key_table(lua: &Lua) -> mlua::Result<Table> {
    let constructor = lua.create_function(|lua, args: Variadic<Value>| {
        let host = crate::instance_api::host_from_lua(lua)?;
        let time = number(args.first().unwrap_or(&Value::Nil), "ValueCurveKey.new")?;
        let value = lua_to_variant(lua, &host, args.get(1).unwrap_or(&Value::Nil), None)
            .map_err(mlua::Error::from)?;
        let interpolation = interpolation_arg(args.get(2), 0, "ValueCurveKey.new")?;
        Ok(Value::UserData(lua.create_userdata(
            ValueCurveKeyValue {
                time,
                value,
                interpolation,
                left_tangent: None,
                right_tangent: None,
                host,
            },
        )?))
    })?;
    key_table(lua, constructor)
}

/// Reads a key userdata of any of the three key datatypes.
fn float_key(value: &Value) -> Option<StoredKey> {
    match value {
        Value::UserData(userdata) if userdata.is::<FloatCurveKeyValue>() => {
            let key = userdata.borrow::<FloatCurveKeyValue>().ok()?;
            Some(StoredKey {
                time: key.time,
                value: CurveValue::Float(key.value),
                interpolation: key.interpolation,
                left_tangent: key.left_tangent,
                right_tangent: key.right_tangent,
            })
        }
        _ => None,
    }
}

fn rotation_key(value: &Value) -> Option<StoredKey> {
    match value {
        Value::UserData(userdata) if userdata.is::<RotationCurveKeyValue>() => {
            let key = userdata.borrow::<RotationCurveKeyValue>().ok()?;
            Some(StoredKey {
                time: key.time,
                value: CurveValue::Rotation(key.value),
                interpolation: key.interpolation,
                left_tangent: key.left_tangent,
                right_tangent: key.right_tangent,
            })
        }
        _ => None,
    }
}

fn value_key(value: &Value) -> Option<StoredKey> {
    match value {
        Value::UserData(userdata) if userdata.is::<ValueCurveKeyValue>() => {
            let key = userdata.borrow::<ValueCurveKeyValue>().ok()?;
            Some(StoredKey {
                time: key.time,
                value: CurveValue::Variant(key.value.clone()),
                interpolation: key.interpolation,
                left_tangent: key.left_tangent,
                right_tangent: key.right_tangent,
            })
        }
        _ => None,
    }
}

fn number(value: &Value, call: &str) -> mlua::Result<f64> {
    match value {
        Value::Number(number) => Ok(*number),
        Value::Integer(number) => Ok(*number as f64),
        other => Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{call}' (number expected, got {})",
            other.type_name()
        ))),
    }
}

fn optional_number(value: &Value, call: &str) -> mlua::Result<Option<f64>> {
    match value {
        Value::Nil => Ok(None),
        value => number(value, call).map(Some),
    }
}

/// The curve class of an instance, when this module owns it.
fn curve_class(instance: &Instance) -> Option<&'static str> {
    Some(match instance.class_name() {
        "FloatCurve" => "FloatCurve",
        "ValueCurve" => "ValueCurve",
        "RotationCurve" => "RotationCurve",
        "EulerRotationCurve" => "EulerRotationCurve",
        "Vector3Curve" => "Vector3Curve",
        "CompositeValueCurve" => "CompositeValueCurve",
        "MarkerCurve" => "MarkerCurve",
        _ => return None,
    })
}

/// The curve method for `instance` and `key`, when this module owns it.
pub(crate) fn member_function(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    key: &str,
) -> Option<Function> {
    let class = curve_class(instance)?;
    match (class, key) {
        ("FloatCurve", "GetKeyAtIndex") => lua
            .create_function(move |lua, (this, index): (AnyUserData, Value)| {
                let (host, curve) = curve_self(&this)?;
                let index = index_of(&index, "GetKeyAtIndex")?;
                let data = curve_state(&host, curve.referent());
                let Some(stored) = data.keys.get(index - 1) else {
                    return Err(mlua::Error::RuntimeError(format!(
                        "index {index} is out of range for FloatCurve with {} keys",
                        data.keys.len()
                    )));
                };
                let Some(value) = stored.value.as_float() else {
                    return Ok(Value::Nil);
                };
                let value = lua.create_userdata(FloatCurveKeyValue {
                    time: stored.time,
                    value,
                    interpolation: stored.interpolation,
                    left_tangent: stored.left_tangent,
                    right_tangent: stored.right_tangent,
                    host: Rc::clone(&host),
                })?;
                Ok(Value::UserData(value))
            })
            .ok(),
        ("FloatCurve", "GetKeyIndicesAtTime") => lua
            .create_function(move |lua, (this, time): (AnyUserData, Value)| {
                let (host, curve) = curve_self(&this)?;
                let time = number(&time, "GetKeyIndicesAtTime")?;
                let data = curve_state(&host, curve.referent());
                let (before, after) = key_indices(&data.keys, time);
                let table = lua.create_table()?;
                table.raw_set(1, before)?;
                table.raw_set(2, after)?;
                Ok(table)
            })
            .ok(),
        ("FloatCurve", "GetKeys") => lua
            .create_function(move |lua, this: AnyUserData| {
                let (host, curve) = curve_self(&this)?;
                let data = curve_state(&host, curve.referent());
                let table = lua.create_table()?;
                for (index, stored) in data.keys.iter().enumerate() {
                    let Some(value) = stored.value.as_float() else {
                        continue;
                    };
                    let key = lua.create_userdata(FloatCurveKeyValue {
                        time: stored.time,
                        value,
                        interpolation: stored.interpolation,
                        left_tangent: stored.left_tangent,
                        right_tangent: stored.right_tangent,
                        host: Rc::clone(&host),
                    })?;
                    table.raw_set(index + 1, Value::UserData(key))?;
                }
                Ok(table)
            })
            .ok(),
        ("FloatCurve", "GetValueAtTime") => lua
            .create_function(move |_, (this, time): (AnyUserData, Value)| {
                let (host, curve) = curve_self(&this)?;
                let time = number(&time, "GetValueAtTime")?;
                let data = curve_state(&host, curve.referent());
                Ok(sample_float(&data.keys, time)
                    .map(Value::Number)
                    .unwrap_or(Value::Nil))
            })
            .ok(),
        ("FloatCurve", "InsertKey") => lua
            .create_function(move |lua, (this, key): (AnyUserData, Value)| {
                let (host, curve) = curve_self(&this)?;
                let Some(stored) = float_key(&key) else {
                    return Err(mlua::Error::RuntimeError(
                        "invalid argument #1 to 'InsertKey' (FloatCurveKey expected)".to_owned(),
                    ));
                };
                insert_key(lua, &host, &curve, stored, CurveKind::Float)
            })
            .ok(),
        ("FloatCurve", "RemoveKeyAtIndex") => lua
            .create_function(move |_, args: Variadic<Value>| {
                let (this, args) = self_args(args, "RemoveKeyAtIndex")?;
                let (host, curve) = curve_self(&this)?;
                let start = index_of(args.first().unwrap_or(&Value::Nil), "RemoveKeyAtIndex")?;
                let count = match args.get(1) {
                    None | Some(Value::Nil) => 1,
                    Some(value) => index_of(value, "RemoveKeyAtIndex")?,
                };
                remove_keys(&host, &curve, start, count)
            })
            .ok(),
        ("FloatCurve", "SetKeys") => lua
            .create_function(move |lua, (this, keys): (AnyUserData, Table)| {
                let (host, curve) = curve_self(&this)?;
                let mut stored = Vec::new();
                for key in keys.sequence_values::<Value>() {
                    let key = key?;
                    let Some(key) = float_key(&key) else {
                        return Err(mlua::Error::RuntimeError(
                            "invalid argument to 'SetKeys' (an array of FloatCurveKey expected)"
                                .to_owned(),
                        ));
                    };
                    stored.push(key);
                }
                set_keys(lua, &host, &curve, stored, CurveKind::Float)
            })
            .ok(),
        ("ValueCurve", "GetKeyAtIndex") => lua
            .create_function(move |lua, (this, index): (AnyUserData, Value)| {
                let (host, curve) = curve_self(&this)?;
                let index = index_of(&index, "GetKeyAtIndex")?;
                let data = curve_state(&host, curve.referent());
                let Some(stored) = data.keys.get(index - 1) else {
                    return Err(mlua::Error::RuntimeError(format!(
                        "index {index} is out of range for ValueCurve with {} keys",
                        data.keys.len()
                    )));
                };
                let CurveValue::Variant(value) = &stored.value else {
                    return Ok(Value::Nil);
                };
                let value = lua.create_userdata(ValueCurveKeyValue {
                    time: stored.time,
                    value: value.clone(),
                    interpolation: stored.interpolation,
                    left_tangent: stored.left_tangent,
                    right_tangent: stored.right_tangent,
                    host: Rc::clone(&host),
                })?;
                Ok(Value::UserData(value))
            })
            .ok(),
        ("ValueCurve", "GetKeyIndicesAtTime") => lua
            .create_function(move |lua, (this, time): (AnyUserData, Value)| {
                let (host, curve) = curve_self(&this)?;
                let time = number(&time, "GetKeyIndicesAtTime")?;
                let data = curve_state(&host, curve.referent());
                let (before, after) = key_indices(&data.keys, time);
                let table = lua.create_table()?;
                table.raw_set(1, before)?;
                table.raw_set(2, after)?;
                Ok(table)
            })
            .ok(),
        ("ValueCurve", "GetKeys") => lua
            .create_function(move |lua, this: AnyUserData| {
                let (host, curve) = curve_self(&this)?;
                let data = curve_state(&host, curve.referent());
                let table = lua.create_table()?;
                for (index, stored) in data.keys.iter().enumerate() {
                    let CurveValue::Variant(value) = &stored.value else {
                        continue;
                    };
                    let key = lua.create_userdata(ValueCurveKeyValue {
                        time: stored.time,
                        value: value.clone(),
                        interpolation: stored.interpolation,
                        left_tangent: stored.left_tangent,
                        right_tangent: stored.right_tangent,
                        host: Rc::clone(&host),
                    })?;
                    table.raw_set(index + 1, Value::UserData(key))?;
                }
                Ok(table)
            })
            .ok(),
        ("ValueCurve", "GetValueAtTime") => lua
            .create_function(move |lua, (this, time): (AnyUserData, Value)| {
                let (host, curve) = curve_self(&this)?;
                let time = number(&time, "GetValueAtTime")?;
                let data = curve_state(&host, curve.referent());
                match sample_value(&data.keys, time) {
                    Some(value) => variant_to_lua(lua, &host, &value).map_err(mlua::Error::from),
                    None => Ok(Value::Nil),
                }
            })
            .ok(),
        ("ValueCurve", "InsertKey") => lua
            .create_function(move |lua, (this, key): (AnyUserData, Value)| {
                let (host, curve) = curve_self(&this)?;
                let Some(stored) = value_key(&key) else {
                    return Err(mlua::Error::RuntimeError(
                        "invalid argument #1 to 'InsertKey' (ValueCurveKey expected)".to_owned(),
                    ));
                };
                insert_key(lua, &host, &curve, stored, CurveKind::Value)
            })
            .ok(),
        ("ValueCurve", "InsertKeyValue") => lua
            .create_function(move |lua, args: Variadic<Value>| {
                let (this, args) = self_args(args, "InsertKeyValue")?;
                let (host, curve) = curve_self(&this)?;
                let time = number(args.first().unwrap_or(&Value::Nil), "InsertKeyValue")?;
                let value = lua_to_variant(lua, &host, args.get(1).unwrap_or(&Value::Nil), None)
                    .map_err(mlua::Error::from)?;
                let interpolation = interpolation_arg(args.get(2), 0, "InsertKeyValue")?;
                let stored = StoredKey {
                    time,
                    value: CurveValue::Variant(value),
                    interpolation,
                    left_tangent: None,
                    right_tangent: None,
                };
                insert_key(lua, &host, &curve, stored, CurveKind::Value)
            })
            .ok(),
        ("ValueCurve", "RemoveKeyAtIndex") => lua
            .create_function(move |_, args: Variadic<Value>| {
                let (this, args) = self_args(args, "RemoveKeyAtIndex")?;
                let (host, curve) = curve_self(&this)?;
                let start = index_of(args.first().unwrap_or(&Value::Nil), "RemoveKeyAtIndex")?;
                let count = match args.get(1) {
                    None | Some(Value::Nil) => 1,
                    Some(value) => index_of(value, "RemoveKeyAtIndex")?,
                };
                remove_keys(&host, &curve, start, count)
            })
            .ok(),
        ("ValueCurve", "SetKeys") => lua
            .create_function(move |lua, (this, keys): (AnyUserData, Table)| {
                let (host, curve) = curve_self(&this)?;
                let mut stored = Vec::new();
                for key in keys.sequence_values::<Value>() {
                    let key = key?;
                    let Some(key) = value_key(&key) else {
                        return Err(mlua::Error::RuntimeError(
                            "invalid argument to 'SetKeys' (an array of ValueCurveKey expected)"
                                .to_owned(),
                        ));
                    };
                    stored.push(key);
                }
                set_keys(lua, &host, &curve, stored, CurveKind::Value)
            })
            .ok(),
        ("RotationCurve", "GetKeyAtIndex") => lua
            .create_function(move |lua, (this, index): (AnyUserData, Value)| {
                let (host, curve) = curve_self(&this)?;
                let index = index_of(&index, "GetKeyAtIndex")?;
                let data = curve_state(&host, curve.referent());
                let Some(stored) = data.keys.get(index - 1) else {
                    return Err(mlua::Error::RuntimeError(format!(
                        "index {index} is out of range for RotationCurve with {} keys",
                        data.keys.len()
                    )));
                };
                let CurveValue::Rotation(value) = stored.value else {
                    return Ok(Value::Nil);
                };
                let value = lua.create_userdata(RotationCurveKeyValue {
                    time: stored.time,
                    value,
                    interpolation: stored.interpolation,
                    left_tangent: stored.left_tangent,
                    right_tangent: stored.right_tangent,
                    host: Rc::clone(&host),
                })?;
                Ok(Value::UserData(value))
            })
            .ok(),
        ("RotationCurve", "GetKeyIndicesAtTime") => lua
            .create_function(move |lua, (this, time): (AnyUserData, Value)| {
                let (host, curve) = curve_self(&this)?;
                let time = number(&time, "GetKeyIndicesAtTime")?;
                let data = curve_state(&host, curve.referent());
                let (before, after) = key_indices(&data.keys, time);
                let table = lua.create_table()?;
                table.raw_set(1, before)?;
                table.raw_set(2, after)?;
                Ok(table)
            })
            .ok(),
        ("RotationCurve", "GetKeys") => lua
            .create_function(move |lua, this: AnyUserData| {
                let (host, curve) = curve_self(&this)?;
                let data = curve_state(&host, curve.referent());
                let table = lua.create_table()?;
                for (index, stored) in data.keys.iter().enumerate() {
                    let CurveValue::Rotation(value) = stored.value else {
                        continue;
                    };
                    let key = lua.create_userdata(RotationCurveKeyValue {
                        time: stored.time,
                        value,
                        interpolation: stored.interpolation,
                        left_tangent: stored.left_tangent,
                        right_tangent: stored.right_tangent,
                        host: Rc::clone(&host),
                    })?;
                    table.raw_set(index + 1, Value::UserData(key))?;
                }
                Ok(table)
            })
            .ok(),
        ("RotationCurve", "GetValueAtTime") => lua
            .create_function(move |lua, (this, time): (AnyUserData, Value)| {
                let (host, curve) = curve_self(&this)?;
                let time = number(&time, "GetValueAtTime")?;
                let data = curve_state(&host, curve.referent());
                let value = sample_rotation(&data.keys, time);
                Ok(Value::UserData(datatypes::create_userdata(lua, value)?))
            })
            .ok(),
        ("RotationCurve", "InsertKey") => lua
            .create_function(move |lua, (this, key): (AnyUserData, Value)| {
                let (host, curve) = curve_self(&this)?;
                let Some(stored) = rotation_key(&key) else {
                    return Err(mlua::Error::RuntimeError(
                        "invalid argument #1 to 'InsertKey' (RotationCurveKey expected)".to_owned(),
                    ));
                };
                insert_key(lua, &host, &curve, stored, CurveKind::Rotation)
            })
            .ok(),
        ("RotationCurve", "RemoveKeyAtIndex") => lua
            .create_function(move |_, args: Variadic<Value>| {
                let (this, args) = self_args(args, "RemoveKeyAtIndex")?;
                let (host, curve) = curve_self(&this)?;
                let start = index_of(args.first().unwrap_or(&Value::Nil), "RemoveKeyAtIndex")?;
                let count = match args.get(1) {
                    None | Some(Value::Nil) => 1,
                    Some(value) => index_of(value, "RemoveKeyAtIndex")?,
                };
                remove_keys(&host, &curve, start, count)
            })
            .ok(),
        ("RotationCurve", "SetKeys") => lua
            .create_function(move |lua, (this, keys): (AnyUserData, Table)| {
                let (host, curve) = curve_self(&this)?;
                let mut stored = Vec::new();
                for key in keys.sequence_values::<Value>() {
                    let key = key?;
                    let Some(key) = rotation_key(&key) else {
                        return Err(mlua::Error::RuntimeError(
                            "invalid argument to 'SetKeys' (an array of RotationCurveKey expected)"
                                .to_owned(),
                        ));
                    };
                    stored.push(key);
                }
                set_keys(lua, &host, &curve, stored, CurveKind::Rotation)
            })
            .ok(),
        ("MarkerCurve", "GetMarkerAtIndex") => lua
            .create_function(move |lua, (this, index): (AnyUserData, Value)| {
                let (host, curve) = curve_self(&this)?;
                let index = index_of(&index, "GetMarkerAtIndex")?;
                let data = curve_state(&host, curve.referent());
                let Some(stored) = data.keys.get(index - 1) else {
                    return Err(mlua::Error::RuntimeError(format!(
                        "index {index} is out of range for MarkerCurve with {} markers",
                        data.keys.len()
                    )));
                };
                let CurveValue::Marker(value) = &stored.value else {
                    return Ok(Value::Nil);
                };
                Ok(Value::Table(marker_table(lua, stored.time, value)?))
            })
            .ok(),
        ("MarkerCurve", "GetMarkers") => lua
            .create_function(move |lua, this: AnyUserData| {
                let (host, curve) = curve_self(&this)?;
                let data = curve_state(&host, curve.referent());
                let table = lua.create_table()?;
                let mut index = 1;
                for stored in &data.keys {
                    if let CurveValue::Marker(value) = &stored.value {
                        table
                            .raw_set(index, Value::Table(marker_table(lua, stored.time, value)?))?;
                        index += 1;
                    }
                }
                Ok(table)
            })
            .ok(),
        ("MarkerCurve", "InsertMarkerAtTime") => lua
            .create_function(
                move |lua, (this, time, marker): (AnyUserData, Value, String)| {
                    let (host, curve) = curve_self(&this)?;
                    let time = number(&time, "InsertMarkerAtTime")?;
                    if marker.chars().count() > 64 || !marker.chars().all(|c| !c.is_control()) {
                        return Err(mlua::Error::RuntimeError(
                            "marker must be at most 64 printable characters".to_owned(),
                        ));
                    }
                    let (index, replaced) = insert_raw(
                        &host,
                        curve.referent(),
                        StoredKey {
                            time,
                            value: CurveValue::Marker(marker),
                            interpolation: 0,
                            left_tangent: None,
                            right_tangent: None,
                        },
                    );
                    let table = lua.create_table()?;
                    table.raw_set(1, !replaced)?;
                    table.raw_set(2, index as i64 + 1)?;
                    Ok(Value::Table(table))
                },
            )
            .ok(),
        ("MarkerCurve", "RemoveMarkerAtIndex") => lua
            .create_function(move |_, args: Variadic<Value>| {
                let (this, args) = self_args(args, "RemoveMarkerAtIndex")?;
                let (host, curve) = curve_self(&this)?;
                let start = index_of(args.first().unwrap_or(&Value::Nil), "RemoveMarkerAtIndex")?;
                let count = match args.get(1) {
                    None | Some(Value::Nil) => 1,
                    Some(value) => index_of(value, "RemoveMarkerAtIndex")?,
                };
                remove_keys(&host, &curve, start, count)
            })
            .ok(),
        ("EulerRotationCurve" | "Vector3Curve", "X") => channel_function(lua, host, instance, "X"),
        ("EulerRotationCurve" | "Vector3Curve", "Y") => channel_function(lua, host, instance, "Y"),
        ("EulerRotationCurve" | "Vector3Curve", "Z") => channel_function(lua, host, instance, "Z"),
        ("EulerRotationCurve", "GetAnglesAtTime") => lua
            .create_function(move |lua, (this, time): (AnyUserData, Value)| {
                let (host, curve) = curve_self(&this)?;
                let time = number(&time, "GetAnglesAtTime")?;
                let table = lua.create_table()?;
                for (index, name) in ["X", "Y", "Z"].iter().enumerate() {
                    let value = channel_sample(&host, &curve, name, time);
                    let value = match value {
                        Some(value) => Value::Number(value),
                        None => Value::Nil,
                    };
                    table.raw_set(index + 1, value)?;
                }
                Ok(table)
            })
            .ok(),
        ("EulerRotationCurve", "GetRotationAtTime") => lua
            .create_function(move |lua, (this, time): (AnyUserData, Value)| {
                let (host, curve) = curve_self(&this)?;
                let time = number(&time, "GetRotationAtTime")?;
                let angles = [
                    channel_sample(&host, &curve, "X", time).unwrap_or(0.0) as f32,
                    channel_sample(&host, &curve, "Y", time).unwrap_or(0.0) as f32,
                    channel_sample(&host, &curve, "Z", time).unwrap_or(0.0) as f32,
                ];
                let order = match curve.get_property("RotationOrder") {
                    Some(Variant::Enum(value)) => value.0,
                    _ => 0,
                };
                let rotation = euler_cframe(angles, order);
                Ok(Value::UserData(datatypes::create_userdata(lua, rotation)?))
            })
            .ok(),
        ("Vector3Curve", "GetValueAtTime") => lua
            .create_function(move |lua, (this, time): (AnyUserData, Value)| {
                let (host, curve) = curve_self(&this)?;
                let time = number(&time, "GetValueAtTime")?;
                let table = lua.create_table()?;
                for (index, name) in ["X", "Y", "Z"].iter().enumerate() {
                    let value = channel_sample(&host, &curve, name, time);
                    let value = match value {
                        Some(value) => Value::Number(value),
                        None => Value::Nil,
                    };
                    table.raw_set(index + 1, value)?;
                }
                Ok(table)
            })
            .ok(),
        ("CompositeValueCurve", "GetComponentCurves") => lua
            .create_function(move |lua, this: AnyUserData| {
                let (host, curve) = curve_self(&this)?;
                let names = composite_names(composite_type(&curve));
                let table = lua.create_table()?;
                for (index, name) in names.iter().enumerate() {
                    let channel = ensure_channel(&host, &curve, name)?;
                    table.raw_set(
                        index + 1,
                        Value::UserData(crate::instance_api::instance_value(lua, &host, &channel)?),
                    )?;
                }
                Ok(table)
            })
            .ok(),
        ("CompositeValueCurve", "GetValueAtTime") => lua
            .create_function(move |lua, (this, time): (AnyUserData, Value)| {
                let (host, curve) = curve_self(&this)?;
                let time = number(&time, "GetValueAtTime")?;
                let kind = composite_type(&curve);
                let names = composite_names(kind);
                let mut values = [0.0_f32; 8];
                for (index, name) in names.iter().enumerate() {
                    values[index] = channel_sample(&host, &curve, name, time).unwrap_or(0.0) as f32;
                }
                let value = composite_value(kind, &values);
                variant_to_lua(lua, &host, &value).map_err(mlua::Error::from)
            })
            .ok(),
        _ => {
            let _ = host;
            None
        }
    }
}

/// The composite component names of one `CompositeValueCurveType`.
fn composite_names(kind: u32) -> &'static [&'static str] {
    match kind {
        0 => &["R", "G", "B"],
        1 => &["H", "S", "V"],
        3 => &["MinX", "MaxX", "MinY", "MaxY"],
        4 => &["Scale", "Offset"],
        5 => &["ScaleX", "OffsetX", "ScaleY", "OffsetY"],
        6 => &["X", "Y"],
        7 => &["X", "Y", "Z"],
        _ => &["Min", "Max"],
    }
}

/// The declared `CompositeValueCurveType` of an instance, defaulting to
/// `NumberRange`.
fn composite_type(curve: &Instance) -> u32 {
    match curve.get_property("CurveType") {
        Some(Variant::Enum(value)) => value.0,
        _ => 2,
    }
}

/// Builds the `GetValueAtTime` result of a composite curve from its channels.
fn composite_value(kind: u32, values: &[f32; 8]) -> Variant {
    let [a, b, c, d, _e, _f, _g, _h] = *values;
    match kind {
        0 => Variant::Color3(Color3::new(a, b, c)),
        1 => Variant::Color3(Color3::from_hsv(a, b, c)),
        3 => Variant::Rect(Rect::new(Vector2::new(a, c), Vector2::new(b, d))),
        4 => Variant::UDim(UDim::new(a, b)),
        5 => Variant::UDim2(UDim2::new(a, b, c, d)),
        6 => Variant::Vector2(Vector2::new(a, b)),
        7 => Variant::Vector3(Vector3::new(a, b, c)),
        _ => {
            let (min, max) = if a <= b { (a, b) } else { (b, a) };
            Variant::NumberRange(NumberRange::try_new(min, max).unwrap_or(NumberRange::new(a)))
        }
    }
}

/// The `CFrame` for three Euler angles in `RotationOrder` order. Angles are
/// radians.
fn euler_cframe(angles: [f32; 3], order: u32) -> CFrame {
    let [x, y, z] = angles;
    match order {
        0 => CFrame::from_euler_angles_xyz(x, y, z),
        3 => CFrame::from_euler_angles_yxz(x, y, z),
        1 => {
            CFrame::from_axis_angle(Vector3::X_AXIS, x)
                * CFrame::from_axis_angle(Vector3::Z_AXIS, z)
                * CFrame::from_axis_angle(Vector3::Y_AXIS, y)
        }
        2 => {
            CFrame::from_axis_angle(Vector3::Y_AXIS, y)
                * CFrame::from_axis_angle(Vector3::Z_AXIS, z)
                * CFrame::from_axis_angle(Vector3::X_AXIS, x)
        }
        4 => {
            CFrame::from_axis_angle(Vector3::Z_AXIS, z)
                * CFrame::from_axis_angle(Vector3::X_AXIS, x)
                * CFrame::from_axis_angle(Vector3::Y_AXIS, y)
        }
        5 => {
            CFrame::from_axis_angle(Vector3::Z_AXIS, z)
                * CFrame::from_axis_angle(Vector3::Y_AXIS, y)
                * CFrame::from_axis_angle(Vector3::X_AXIS, x)
        }
        _ => CFrame::from_euler_angles_xyz(x, y, z),
    }
}

/// The child `FloatCurve` named `name`, created and parented when missing.
fn ensure_channel(
    host: &Rc<RefCell<HostState>>,
    parent: &Instance,
    name: &str,
) -> Result<Instance, ScriptError> {
    if let Some(child) = parent
        .children()
        .into_iter()
        .find(|child| child.name() == name && child.class_name() == "FloatCurve")
    {
        return Ok(child);
    }
    let dom = host.borrow().dom.clone();
    let channel = dom
        .new_instance_with_parent("FloatCurve", Some(parent))
        .map_err(ScriptError::from)?;
    channel.set_name(name).map_err(ScriptError::from)?;
    Ok(channel)
}

/// The sampled value of a named child `FloatCurve`, if the channel exists and
/// has keys.
fn channel_sample(
    host: &Rc<RefCell<HostState>>,
    parent: &Instance,
    name: &str,
    time: f64,
) -> Option<f64> {
    let channel = parent
        .children()
        .into_iter()
        .find(|child| child.name() == name && child.class_name() == "FloatCurve")?;
    let data = curve_state(host, channel.referent());
    sample_float(&data.keys, time)
}

/// A zero-argument-ish channel getter that returns the child curve instance.
fn channel_function(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    name: &'static str,
) -> Option<Function> {
    let parent = instance.clone();
    let host = Rc::clone(host);
    lua.create_function(move |lua, this: AnyUserData| {
        let data = this
            .borrow::<InstanceData>()
            .map_err(|_| mlua::Error::RuntimeError("expected an Instance".to_owned()))?;
        let _ = &data.instance;
        drop(data);
        let channel = ensure_channel(&host, &parent, name).map_err(mlua::Error::from)?;
        Ok(Value::UserData(crate::instance_api::instance_value(
            lua, &host, &channel,
        )?))
    })
    .ok()
}

/// The `Length` and `ValueType` properties of a curve instance.
pub(crate) fn special_property(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    key: &str,
) -> Result<Option<Value>, ScriptError> {
    let Some(class) = curve_class(instance) else {
        return Ok(None);
    };
    if key == "Length" {
        let data = curve_state(host, instance.referent());
        return Ok(Some(Value::Integer(data.keys.len() as i64)));
    }
    if key == "ValueType" && class == "ValueCurve" {
        let data = curve_state(host, instance.referent());
        let name = data.value_type.map(value_type_name).unwrap_or("Nil");
        return Ok(Some(Value::String(lua.create_string(name)?)));
    }
    Ok(None)
}

/// One component of a key's value. Used by the linear and cubic samplers.
fn key_components(value: &CurveValue) -> Option<Vec<f64>> {
    match value {
        CurveValue::Float(value) => Some(vec![*value]),
        CurveValue::Variant(variant) => match variant {
            Variant::Float32(value) => Some(vec![f64::from(*value)]),
            Variant::Float64(value) => Some(vec![*value]),
            Variant::Int32(value) => Some(vec![f64::from(*value)]),
            Variant::Int64(value) => Some(vec![*value as f64]),
            Variant::Vector2(value) => Some(vec![f64::from(value.x), f64::from(value.y)]),
            Variant::Vector3(value) => Some(vec![
                f64::from(value.x),
                f64::from(value.y),
                f64::from(value.z),
            ]),
            _ => None,
        },
        CurveValue::Rotation(_) | CurveValue::Marker(_) => None,
    }
}

/// Rebuilds a variant of the same type as `value` from components.
fn variant_from_components(value: &Variant, components: &[f64]) -> Option<Variant> {
    Some(match value {
        Variant::Float32(_) => Variant::Float32(components[0] as f32),
        Variant::Float64(_) => Variant::Float64(components[0]),
        Variant::Int32(_) => Variant::Int32(components[0] as i32),
        Variant::Int64(_) => Variant::Int64(components[0] as i64),
        Variant::Vector2(_) => {
            Variant::Vector2(Vector2::new(components[0] as f32, components[1] as f32))
        }
        Variant::Vector3(_) => Variant::Vector3(Vector3::new(
            components[0] as f32,
            components[1] as f32,
            components[2] as f32,
        )),
        _ => return None,
    })
}

/// The `ValueType` name of a variant type.
fn value_type_name(value_type: VariantType) -> &'static str {
    match value_type {
        VariantType::Bool => "boolean",
        VariantType::Int32 | VariantType::Int64 => "number",
        VariantType::Float32 | VariantType::Float64 => "number",
        VariantType::String => "string",
        VariantType::CFrame | VariantType::OptionalCFrame => "CFrame",
        VariantType::Color3 | VariantType::Color3uint8 => "Color3",
        VariantType::Vector2 => "Vector2",
        VariantType::Vector3 => "Vector3",
        VariantType::UDim => "UDim",
        VariantType::UDim2 => "UDim2",
        VariantType::NumberRange => "NumberRange",
        VariantType::NumberSequence => "NumberSequence",
        VariantType::ColorSequence => "ColorSequence",
        VariantType::Rect => "Rect",
        VariantType::Enum => "EnumItem",
        VariantType::BrickColor => "BrickColor",
        VariantType::Ray => "Ray",
        VariantType::Region3 => "Region3",
        VariantType::Region3int16 => "Region3int16",
        VariantType::Axes => "Axes",
        VariantType::Faces => "Faces",
        _ => "Nil",
    }
}

/// A stable insertion position for `time`: the index of an equal key, or
/// where the new key belongs.
fn insertion_index(keys: &[StoredKey], time: f64) -> (usize, bool) {
    let mut low = 0;
    let mut high = keys.len();
    while low < high {
        let middle = (low + high) / 2;
        if keys[middle].time < time {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    let replaced = keys.get(low).is_some_and(|key| key.time == time);
    (low, replaced)
}

/// Inserts one key into a curve instance, returning its zero-based position
/// and whether it replaced a key at the same time.
fn insert_raw(host: &Rc<RefCell<HostState>>, referent: Ref, key: StoredKey) -> (usize, bool) {
    let mut data = curve_state(host, referent);
    let (index, replaced) = insertion_index(&data.keys, key.time);
    if replaced {
        data.keys[index] = key;
    } else {
        data.keys.insert(index, key);
    }
    store_curve(host, referent, &data);
    (index, replaced)
}

/// The two one-based indices bracketing `time`, clamped to the key range.
fn key_indices(keys: &[StoredKey], time: f64) -> (i64, i64) {
    if keys.is_empty() {
        return (0, 0);
    }
    let last = keys.len() as i64;
    if time <= keys[0].time {
        return (1, 1);
    }
    if time >= keys[keys.len() - 1].time {
        return (last, last);
    }
    // A key at exactly `time` answers `{i, i}`.
    let mut before = 1;
    let mut after = last;
    for (index, key) in keys.iter().enumerate() {
        let position = index as i64 + 1;
        if key.time < time {
            before = position;
            after = position + 1;
        } else if key.time == time {
            return (position, position);
        } else {
            break;
        }
    }
    (before, after)
}

/// Locates the segment containing `time`: the index used for evaluation.
fn segment(keys: &[StoredKey], time: f64) -> usize {
    if keys.is_empty() {
        return 0;
    }
    if time <= keys[0].time {
        return 0;
    }
    let last = keys.len() - 1;
    if time >= keys[last].time {
        return last;
    }
    let mut index = 0;
    while index + 1 < keys.len() && keys[index + 1].time <= time {
        index += 1;
    }
    index
}

/// The Hermite basis for a cubic segment.
fn hermite(value0: f64, slope0: f64, value1: f64, slope1: f64, t: f64, dt: f64) -> f64 {
    let t2 = t * t;
    let t3 = t2 * t;
    (2.0 * t3 - 3.0 * t2 + 1.0) * value0
        + (t3 - 2.0 * t2 + t) * slope0 * dt
        + (-2.0 * t3 + 3.0 * t2) * value1
        + (t3 - t2) * slope1 * dt
}

/// Samples a numeric curve.
fn sample_float(keys: &[StoredKey], time: f64) -> Option<f64> {
    if keys.is_empty() {
        return None;
    }
    let index = segment(keys, time);
    let key = &keys[index];
    let value = key.value.as_float()?;
    if index + 1 >= keys.len() || time <= key.time {
        return Some(value);
    }
    let next = &keys[index + 1];
    let Some(next_value) = next.value.as_float() else {
        return Some(value);
    };
    let dt = next.time - key.time;
    if dt <= 0.0 {
        return Some(next_value);
    }
    let t = ((time - key.time) / dt).clamp(0.0, 1.0);
    Some(match key.interpolation {
        1 => value + (next_value - value) * t,
        INTERPOLATION_CUBIC => hermite(
            value,
            key.right_tangent.unwrap_or(0.0),
            next_value,
            next.left_tangent.unwrap_or(0.0),
            t,
            dt,
        ),
        _ => value,
    })
}

/// Samples a `ValueCurve`.
fn sample_value(keys: &[StoredKey], time: f64) -> Option<Variant> {
    if keys.is_empty() {
        return None;
    }
    let index = segment(keys, time);
    let key = &keys[index];
    let CurveValue::Variant(value) = &key.value else {
        return None;
    };
    if index + 1 >= keys.len() || time <= key.time {
        return Some(value.clone());
    }
    let next = &keys[index + 1];
    let CurveValue::Variant(next_value) = &next.value else {
        return Some(value.clone());
    };
    let dt = next.time - key.time;
    let components = key_components(&CurveValue::Variant(value.clone()));
    let next_components = key_components(&CurveValue::Variant(next_value.clone()));
    let (Some(components), Some(next_components)) = (components, next_components) else {
        return Some(value.clone());
    };
    if components.len() != next_components.len() || dt <= 0.0 {
        return Some(next_value.clone());
    }
    let t = ((time - key.time) / dt).clamp(0.0, 1.0);
    let sampled: Vec<f64> = components
        .iter()
        .zip(&next_components)
        .map(|(from, to)| match key.interpolation {
            1 => from + (to - from) * t,
            INTERPOLATION_CUBIC => hermite(
                *from,
                key.right_tangent.unwrap_or(0.0),
                *to,
                next.left_tangent.unwrap_or(0.0),
                t,
                dt,
            ),
            _ => *from,
        })
        .collect();
    variant_from_components(value, &sampled).or_else(|| Some(value.clone()))
}

/// Samples a `RotationCurve`; empty curves answer the identity.
fn sample_rotation(keys: &[StoredKey], time: f64) -> CFrame {
    if keys.is_empty() {
        return CFrame::IDENTITY;
    }
    let index = segment(keys, time);
    let CurveValue::Rotation(value) = &keys[index].value else {
        return CFrame::IDENTITY;
    };
    if index + 1 >= keys.len() || time <= keys[index].time {
        return *value;
    }
    let next = &keys[index + 1];
    let CurveValue::Rotation(next_value) = &next.value else {
        return *value;
    };
    let dt = next.time - keys[index].time;
    if dt <= 0.0 || keys[index].interpolation == 0 {
        return if time >= next.time {
            *next_value
        } else {
            *value
        };
    }
    let t = ((time - keys[index].time) / dt).clamp(0.0, 1.0) as f32;
    value.rotation().lerp(next_value.rotation(), t)
}

/// The kind of a curve, which decides the accepted key type.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CurveKind {
    Float,
    Value,
    Rotation,
}

/// Inserts one key and returns the documented `{added, index}` table.
fn insert_key(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    curve: &Instance,
    key: StoredKey,
    kind: CurveKind,
) -> mlua::Result<Table> {
    let referent = curve.referent();
    if kind == CurveKind::Value {
        let CurveValue::Variant(value) = &key.value else {
            return Err(mlua::Error::RuntimeError(
                "invalid ValueCurve key".to_owned(),
            ));
        };
        let mut data = curve_state(host, referent);
        match data.value_type {
            None => data.value_type = Some(value.ty()),
            Some(value_type) if value_type == value.ty() => {}
            Some(_) => {
                let table = lua.create_table()?;
                table.raw_set(1, false)?;
                table.raw_set(2, -1)?;
                return Ok(table);
            }
        }
        store_curve(host, referent, &data);
        let (index, replaced) = insert_raw(host, referent, key);
        let table = lua.create_table()?;
        table.raw_set(1, !replaced)?;
        table.raw_set(2, index as i64 + 1)?;
        return Ok(table);
    }
    let (index, replaced) = insert_raw(host, referent, key);
    let table = lua.create_table()?;
    table.raw_set(1, !replaced)?;
    table.raw_set(2, index as i64 + 1)?;
    Ok(table)
}

/// Replaces a curve's key list and returns the inserted count.
fn set_keys(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    curve: &Instance,
    mut keys: Vec<StoredKey>,
    kind: CurveKind,
) -> mlua::Result<Value> {
    let _ = lua;
    keys.sort_by(|left, right| {
        left.time
            .partial_cmp(&right.time)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    // Equal times are de-duplicated stably: the first key in the supplied
    // order survives, matching the documented ascending sort.
    keys.dedup_by(|later, earlier| later.time == earlier.time);
    if kind == CurveKind::Value {
        let mut value_type = None;
        for key in &keys {
            let CurveValue::Variant(value) = &key.value else {
                continue;
            };
            match value_type {
                None => value_type = Some(value.ty()),
                Some(existing) if existing == value.ty() => {}
                Some(_) => return Ok(Value::Integer(0)),
            }
        }
        let mut data = curve_state(host, curve.referent());
        data.keys = keys.clone();
        if let Some(value_type) = value_type {
            data.value_type = Some(value_type);
        }
        store_curve(host, curve.referent(), &data);
        return Ok(Value::Integer(keys.len() as i64));
    }
    let data = CurveData {
        keys: keys.clone(),
        value_type: None,
    };
    store_curve(host, curve.referent(), &data);
    Ok(Value::Integer(keys.len() as i64))
}

/// Removes `count` keys from the one-based `start` and returns how many went.
fn remove_keys(
    host: &Rc<RefCell<HostState>>,
    curve: &Instance,
    start: usize,
    count: usize,
) -> mlua::Result<i64> {
    let mut data = curve_state(host, curve.referent());
    let length = data.keys.len();
    if start == 0 || start > length || count == 0 {
        return Ok(0);
    }
    let begin = start - 1;
    let end = (begin + count).min(length);
    data.keys.drain(begin..end);
    let removed = end - begin;
    store_curve(host, curve.referent(), &data);
    Ok(removed as i64)
}

/// Reads a one-based index argument.
fn index_of(value: &Value, call: &str) -> mlua::Result<usize> {
    let number = match value {
        Value::Integer(number) => *number,
        Value::Number(number) if number.fract() == 0.0 => *number as i64,
        other => {
            return Err(mlua::Error::RuntimeError(format!(
                "invalid argument to '{call}' (number expected, got {})",
                other.type_name()
            )));
        }
    };
    if number < 0 {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{call}' (index must not be negative)"
        )));
    }
    Ok(number as usize)
}

/// Splits a method call into its receiver and the remaining arguments.
fn self_args(args: Variadic<Value>, member: &str) -> mlua::Result<(AnyUserData, Vec<Value>)> {
    let mut values = args.to_vec();
    if values.is_empty() {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} expects an Instance receiver"
        )));
    }
    let this = match values.remove(0) {
        Value::UserData(userdata) => userdata,
        other => {
            return Err(mlua::Error::RuntimeError(format!(
                "{member} expects an Instance receiver, got {}",
                other.type_name()
            )));
        }
    };
    Ok((this, values))
}

/// Borrows the host and curve instance behind a receiver.
fn curve_self(this: &AnyUserData) -> mlua::Result<(Rc<RefCell<HostState>>, Instance)> {
    let data = this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError("expected an Instance".to_owned()))?;
    Ok((Rc::clone(&data.host), data.instance.clone()))
}

/// Builds a `{Time, Value}` marker table.
fn marker_table(lua: &Lua, time: f64, value: &str) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    table.raw_set("Time", time)?;
    table.raw_set("Value", lua.create_string(value)?)?;
    Ok(table)
}
