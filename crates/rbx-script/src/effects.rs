//! Effect-instance methods: `ParticleEmitter:Emit`/`Clear`,
//! `Beam:SetTextureOffset` and `Trail:Clear`.
//!
//! The methods live on the effect classes but their visual state is owned by
//! the integration layer, so this module only converts arguments into typed
//! calls on the installed [`EffectService`]. `Explosion.Hit` is an ordinary
//! named event; the host fires it through `SignalEmission`.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, MultiValue, Value};
use rbx_variant::Ref;

use crate::host::HostState;

/// A typed failure of an effect method.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectApiError {
    message: String,
}

impl EffectApiError {
    /// Builds an error with a human-readable message.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// The message text.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for EffectApiError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for EffectApiError {}

/// The effect methods an installed host implements.
///
/// The integration layer installs one implementation on the [`ScriptContext`].
/// Every method must be safe to call at any scheduler point; a visual effect
/// observes the write at the next effects phase.
///
/// [`ScriptContext`]: crate::ScriptContext
pub trait EffectService {
    /// Implements `ParticleEmitter:Emit(particleCount = 16)`.
    fn emit_particles(&mut self, emitter: Ref, count: i32) -> Result<(), EffectApiError>;

    /// Implements `ParticleEmitter:Clear`.
    fn clear_particles(&mut self, emitter: Ref) -> Result<(), EffectApiError>;

    /// Implements `Beam:SetTextureOffset(offset = 0)`.
    fn set_beam_texture_offset(&mut self, beam: Ref, offset: f32) -> Result<(), EffectApiError>;

    /// Implements `Trail:Clear`.
    fn clear_trail(&mut self, trail: Ref) -> Result<(), EffectApiError>;
}

/// Returns the method function for `key` on an effect instance.
pub(crate) fn member_function(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    key: &str,
) -> Option<Function> {
    let referent = instance.referent();
    let class = instance.class_name();
    let known = matches!(
        (class, key),
        ("ParticleEmitter", "Emit" | "Clear") | ("Beam", "SetTextureOffset") | ("Trail", "Clear")
    );
    if !known {
        return None;
    }
    let host = Rc::clone(host);
    let name = key.to_owned();
    lua.create_function(move |_, (_this, args): (AnyUserData, MultiValue)| {
        call_method(&host, referent, &name, args)
    })
    .ok()
}

fn call_method(
    host: &Rc<RefCell<HostState>>,
    referent: Ref,
    method: &str,
    args: MultiValue,
) -> mlua::Result<()> {
    let service =
        host.borrow().effects.clone().ok_or_else(|| {
            mlua::Error::RuntimeError("this host has no effects service".to_owned())
        })?;
    let mut service = service.borrow_mut();
    match (method, service_kind(host, referent)) {
        ("Emit", Some(class)) if class == "ParticleEmitter" => {
            let count = optional_integer(args, 0, 16)?;
            service
                .emit_particles(referent, count)
                .map_err(effect_error)?;
        }
        ("Clear", Some(class)) if class == "ParticleEmitter" => {
            ensure_no_arguments(method, &args)?;
            service.clear_particles(referent).map_err(effect_error)?;
        }
        ("Clear", Some(class)) if class == "Trail" => {
            ensure_no_arguments(method, &args)?;
            service.clear_trail(referent).map_err(effect_error)?;
        }
        ("SetTextureOffset", Some(class)) if class == "Beam" => {
            let offset = optional_number(args, 0, 0.0)?;
            service
                .set_beam_texture_offset(referent, offset as f32)
                .map_err(effect_error)?;
        }
        _ => {
            return Err(mlua::Error::RuntimeError(format!(
                "{method} is not a valid member of this instance"
            )));
        }
    }
    Ok(())
}

/// The class name recorded for a referent, resolved through the host tree.
fn service_kind(host: &Rc<RefCell<HostState>>, referent: Ref) -> Option<String> {
    host.borrow()
        .instance(referent)
        .map(|instance| instance.class_name().to_owned())
}

fn effect_error(error: EffectApiError) -> mlua::Error {
    mlua::Error::RuntimeError(error.to_string())
}

fn ensure_no_arguments(method: &str, args: &MultiValue) -> mlua::Result<()> {
    if args.is_empty() {
        Ok(())
    } else {
        Err(mlua::Error::RuntimeError(format!(
            "{method} expects no arguments"
        )))
    }
}

fn optional_integer(args: MultiValue, index: usize, fallback: i32) -> mlua::Result<i32> {
    match args.get(index) {
        None | Some(Value::Nil) => Ok(fallback),
        Some(Value::Integer(value)) => i32::try_from(*value).map_err(|_| {
            mlua::Error::RuntimeError(format!("particleCount is out of range: {value}"))
        }),
        Some(Value::Number(value)) => {
            if value.is_finite() {
                Ok(*value as i32)
            } else {
                Err(mlua::Error::RuntimeError(
                    "particleCount must be finite".to_owned(),
                ))
            }
        }
        Some(other) => Err(mlua::Error::RuntimeError(format!(
            "particleCount must be a number, got {}",
            other.type_name()
        ))),
    }
}

fn optional_number(args: MultiValue, index: usize, fallback: f64) -> mlua::Result<f64> {
    match args.get(index) {
        None | Some(Value::Nil) => Ok(fallback),
        Some(Value::Integer(value)) => Ok(*value as f64),
        Some(Value::Number(value)) => Ok(*value),
        Some(other) => Err(mlua::Error::RuntimeError(format!(
            "offset must be a number, got {}",
            other.type_name()
        ))),
    }
}
