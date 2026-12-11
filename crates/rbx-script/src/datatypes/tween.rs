//! `TweenInfo` and `Tween` bindings.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{
    AnyUserData, Lua, MetaMethod, UserData, UserDataFields, UserDataMethods, Value, Variadic,
};
use rbx_variant::Ref;

use crate::anim::TweenInfoSpec;
use crate::anim_api;
use crate::enum_api::EnumItemData;
use crate::host::HostState;

/// A `TweenInfo` value; the fields are immutable after construction.
pub(crate) struct TweenInfoValue {
    pub(crate) spec: TweenInfoSpec,
    pub(crate) host: Rc<RefCell<HostState>>,
}

impl UserData for TweenInfoValue {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field("__type", "TweenInfo");
        fields.add_field_method_get("Time", |_, this| Ok(this.spec.time));
        fields.add_field_method_get("EasingStyle", |lua, this| {
            anim_api::enum_item_for_value(lua, &this.host, "EasingStyle", this.spec.easing_style)
        });
        fields.add_field_method_get("EasingDirection", |lua, this| {
            anim_api::enum_item_for_value(
                lua,
                &this.host,
                "EasingDirection",
                this.spec.easing_direction,
            )
        });
        fields.add_field_method_get("RepeatCount", |_, this| Ok(this.spec.repeat_count));
        fields.add_field_method_get("Reverses", |_, this| Ok(this.spec.reverses));
        fields.add_field_method_get("DelayTime", |_, this| Ok(this.spec.delay_time));
        for name in [
            "Time",
            "EasingStyle",
            "EasingDirection",
            "RepeatCount",
            "Reverses",
            "DelayTime",
        ] {
            fields.add_field_method_set(name, move |_, _, _: Value| {
                Err(mlua::Error::RuntimeError(format!(
                    "TweenInfo.{name} is read-only"
                )))
            });
        }
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, this, ()| {
            Ok(format!(
                "TweenInfo(Time:{} DelayTime:{} RepeatCount:{} Reverses:{} \
                 EasingDirection:{} EasingStyle:{})",
                this.spec.time,
                this.spec.delay_time,
                this.spec.repeat_count,
                this.spec.reverses,
                this.spec.easing_direction,
                this.spec.easing_style
            ))
        });
        methods.add_meta_function(MetaMethod::Eq, |_, (left, right): (Value, Value)| {
            Ok(tween_info_spec(&left)
                .zip(tween_info_spec(&right))
                .is_some_and(|(left, right)| left == right))
        });
    }
}

/// One `Tween` instance created by `TweenService:Create`.
pub(crate) struct TweenData {
    pub(crate) handle: u64,
    pub(crate) target: Ref,
    pub(crate) info: TweenInfoSpec,
    pub(crate) host: Rc<RefCell<HostState>>,
}

impl UserData for TweenData {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field("__type", "Tween");
        fields.add_field_method_get("PlaybackState", |lua, this| {
            anim_api::tween_state_value(lua, &this.host, this.handle)
        });
        fields.add_field_method_get("Instance", |lua, this| {
            let instance = {
                let host = this.host.borrow();
                host.instance(this.target)
            };
            match instance {
                Some(instance) => Ok(Value::UserData(crate::instance_api::instance_value(
                    lua, &this.host, &instance,
                )?)),
                None => Ok(Value::Nil),
            }
        });
        fields.add_field_method_get("TweenInfo", |lua, this| {
            tween_info_value(lua, &this.host, this.info)
        });
        fields.add_field_method_get("Completed", |lua, this| {
            anim_api::tween_signal(lua, &this.host, this.handle, "Completed")
        });
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("Play", |lua, this, ()| {
            anim_api::play_tween(lua, &this.host, this.handle)
        });
        methods.add_method("Pause", |_, this, ()| {
            anim_api::pause_tween(&this.host, this.handle)
        });
        methods.add_method("Cancel", |lua, this, ()| {
            anim_api::cancel_tween(lua, &this.host, this.handle)
        });
    }
}

/// Installs the `TweenInfo` constructor table.
pub(super) fn register(lua: &Lua) -> mlua::Result<()> {
    let table = lua.create_table()?;
    table.set(
        "new",
        lua.create_function(|lua, args: Variadic<Value>| -> mlua::Result<AnyUserData> {
            let spec = parse_args(&args)?;
            let host = crate::instance_api::host_from_lua(lua)?;
            tween_info_value(lua, &host, spec)
        })?,
    )?;
    lua.globals().set("TweenInfo", table)?;
    Ok(())
}

/// Creates a `TweenInfo` userdata over `spec`.
pub(crate) fn tween_info_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    spec: TweenInfoSpec,
) -> mlua::Result<AnyUserData> {
    lua.create_userdata(TweenInfoValue {
        spec,
        host: Rc::clone(host),
    })
}

/// Creates a `Tween` userdata.
pub(crate) fn tween_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    handle: u64,
    target: Ref,
    info: TweenInfoSpec,
) -> mlua::Result<AnyUserData> {
    lua.create_userdata(TweenData {
        handle,
        target,
        info,
        host: Rc::clone(host),
    })
}

/// Extracts a `TweenInfo` value's settings.
pub(crate) fn expect_tween_info(value: &Value) -> mlua::Result<TweenInfoSpec> {
    tween_info_spec(value).ok_or_else(|| {
        mlua::Error::RuntimeError(format!("expected a TweenInfo, got {}", value.type_name()))
    })
}

fn tween_info_spec(value: &Value) -> Option<TweenInfoSpec> {
    let Value::UserData(userdata) = value else {
        return None;
    };
    let data = userdata.borrow::<TweenInfoValue>().ok()?;
    Some(data.spec)
}

/// Parses the `TweenInfo.new` argument list.
///
/// Omitted arguments take their defaults; an explicitly supplied `nil` is an
/// argument error. Negative `time` and `delayTime` clamp to zero and `NaN` is
/// rejected. The easing styles `Bezier` and `Spring` have no tween curve.
fn parse_args(args: &[Value]) -> mlua::Result<TweenInfoSpec> {
    if args.len() > 6 {
        return Err(mlua::Error::RuntimeError(
            "invalid number of arguments to 'TweenInfo.new' (at most 6 expected)".to_owned(),
        ));
    }
    let mut spec = TweenInfoSpec::default();
    if let Some(value) = args.first() {
        spec.time = time_argument(value, "Time")?;
    }
    if let Some(value) = args.get(1) {
        let style = enum_argument(value, "EasingStyle")?;
        if !matches!(style, 0..=10) {
            return Err(mlua::Error::RuntimeError(
                "invalid argument #2 to 'TweenInfo.new' (this easing style has no tween curve)"
                    .to_owned(),
            ));
        }
        spec.easing_style = style;
    }
    if let Some(value) = args.get(2) {
        spec.easing_direction = enum_argument(value, "EasingDirection")?;
        if spec.easing_direction > 2 {
            return Err(mlua::Error::RuntimeError(
                "invalid argument #3 to 'TweenInfo.new' (unknown EasingDirection)".to_owned(),
            ));
        }
    }
    if let Some(value) = args.get(3) {
        spec.repeat_count = repeat_count_argument(value)?;
    }
    if let Some(value) = args.get(4) {
        spec.reverses = boolean_argument(value, "Reverses")?;
    }
    if let Some(value) = args.get(5) {
        spec.delay_time = time_argument(value, "DelayTime")?;
    }
    Ok(spec)
}

fn explicit_nil(value: &Value, field: &str) -> mlua::Result<()> {
    if matches!(value, Value::Nil) {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument for 'TweenInfo.new' ({field} cannot be nil)"
        )));
    }
    Ok(())
}

fn number_argument(value: &Value, field: &str) -> mlua::Result<f64> {
    match value {
        Value::Number(number) => Ok(*number),
        Value::Integer(integer) => Ok(*integer as f64),
        other => Err(mlua::Error::RuntimeError(format!(
            "invalid argument for 'TweenInfo.new' ({field} must be a number, got {})",
            other.type_name()
        ))),
    }
}

fn time_argument(value: &Value, field: &str) -> mlua::Result<f64> {
    explicit_nil(value, field)?;
    let number = number_argument(value, field)?;
    if number.is_nan() {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument for 'TweenInfo.new' ({field} cannot be NaN)"
        )));
    }
    Ok(number.max(0.0))
}

fn repeat_count_argument(value: &Value) -> mlua::Result<i32> {
    explicit_nil(value, "RepeatCount")?;
    let number = number_argument(value, "RepeatCount")?;
    Ok(if number.is_nan() {
        0
    } else if number >= f64::from(i32::MAX) {
        i32::MAX
    } else if number <= f64::from(i32::MIN) {
        i32::MIN
    } else {
        number.trunc() as i32
    })
}

fn boolean_argument(value: &Value, field: &str) -> mlua::Result<bool> {
    explicit_nil(value, field)?;
    match value {
        Value::Boolean(boolean) => Ok(*boolean),
        other => Err(mlua::Error::RuntimeError(format!(
            "invalid argument for 'TweenInfo.new' ({field} must be a boolean, got {})",
            other.type_name()
        ))),
    }
}

fn enum_argument(value: &Value, enum_name: &str) -> mlua::Result<u32> {
    explicit_nil(value, enum_name)?;
    let Value::UserData(userdata) = value else {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument for 'TweenInfo.new' (an {enum_name} item expected)"
        )));
    };
    let item = userdata.borrow::<EnumItemData>().map_err(|_| {
        mlua::Error::RuntimeError(format!(
            "invalid argument for 'TweenInfo.new' (an {enum_name} item expected)"
        ))
    })?;
    if item.enum_name != enum_name {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument for 'TweenInfo.new' (an {enum_name} item expected, got {})",
            item.enum_name
        )));
    }
    Ok(item.value)
}
