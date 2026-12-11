//! The `Camera` projection surface.
//!
//! `Camera:WorldToViewportPoint`, `WorldToScreenPoint`,
//! `ViewportPointToRay` and `ScreenPointToRay` follow
//! `docs/spec/rendering.md` §3.3.6 and reuse the projection math the
//! integration layer builds from `rbx-render`. The module itself owns only the
//! script surface: argument and return conversion, the per-instance default
//! values, and the field-of-view clamp.
//!
//! A context without an installed [`CameraProjection`] provider still exposes
//! the methods; calling one raises the documented missing-provider error.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, MultiValue, Value, Variadic};
use rbx_math::{CFrame, Ray, Vector2, Vector3};
use rbx_variant::{Ref, Variant};

use crate::datatypes;
use crate::error::ScriptError;
use crate::host::{self, HostState};
use crate::instance_api::InstanceData;

/// `Camera.FieldOfView`'s documented lower bound in degrees.
pub const MIN_FIELD_OF_VIEW: f32 = 1.0;
/// `Camera.FieldOfView`'s documented upper bound in degrees.
pub const MAX_FIELD_OF_VIEW: f32 = 120.0;

/// The client viewport a camera projects into.
///
/// `size` is the device-safe area exposed as `Camera.ViewportSize`; the
/// projection treats it as the fullscreen size because the client host has no
/// device cutout. `gui_inset` is the top-left `GuiService:GetGuiInset()`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraViewport {
    /// Viewport size in logical pixels.
    pub size: Vector2,
    /// Top-left GUI inset in logical pixels.
    pub gui_inset: Vector2,
}

/// A point projected by `Camera:WorldToViewportPoint` or
/// `Camera:WorldToScreenPoint`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProjectedCameraPoint {
    /// Horizontal pixel position.
    pub x: f32,
    /// Vertical pixel position, measured down.
    pub y: f32,
    /// View-space depth in studs.
    pub depth: f32,
    /// Whether the point is in front of the camera and inside the viewport.
    pub on_screen: bool,
}

/// Camera projection math installed by the integration layer.
///
/// The provider owns `rbx-render`'s projection rules; the script host owns
/// the Luau surface. Implementations read the camera's current properties
/// when the method runs, so a script write to `CFrame`, `FieldOfView` or the
/// projection properties is visible to the next call.
pub trait CameraProjection {
    /// Projects `point` through `camera`, in viewport (`screen = false`) or
    /// GUI (`screen = true`) coordinates.
    fn project(
        &self,
        camera: Ref,
        point: Vector3,
        viewport: CameraViewport,
        screen: bool,
    ) -> Option<ProjectedCameraPoint>;

    /// Builds the unit ray through a viewport or GUI pixel.
    fn ray(
        &self,
        camera: Ref,
        x: f32,
        y: f32,
        depth: f32,
        viewport: CameraViewport,
        screen: bool,
    ) -> Option<Ray>;
}

/// Creates the `Camera` projection functions.
pub(crate) fn member_function(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    key: &str,
) -> Option<Function> {
    let class = instance.class_name();
    let camera_class = {
        let metadata = host.borrow().metadata.clone();
        host::is_a(metadata.as_ref(), &class, "Camera")
    };
    if !camera_class {
        return None;
    }
    match key {
        "WorldToViewportPoint" | "WorldToScreenPoint" => {
            let screen = key == "WorldToScreenPoint";
            let method: &'static str = if screen {
                "WorldToScreenPoint"
            } else {
                "WorldToViewportPoint"
            };
            lua.create_function(
                move |lua, (this, point): (AnyUserData, Value)| -> mlua::Result<MultiValue> {
                    let (instance, host) = instance_self(&this)?;
                    let point =
                        datatypes::userdata::<Vector3>(&point, "Vector3").map_err(|error| {
                            mlua::Error::RuntimeError(format!(
                                "{method} expects a Vector3: {error}"
                            ))
                        })?;
                    let viewport = camera_viewport(&host, &instance);
                    let projected =
                        provider(&host)?.project(instance.referent(), point, viewport, screen);
                    let Some(projected) = projected else {
                        return Err(mlua::Error::RuntimeError(format!(
                            "{method} could not project through this camera"
                        )));
                    };
                    let value = datatypes::create_userdata(
                        lua,
                        Vector3::new(projected.x, projected.y, projected.depth),
                    )?;
                    Ok(MultiValue::from_vec(vec![
                        Value::UserData(value),
                        Value::Boolean(projected.on_screen),
                    ]))
                },
            )
            .ok()
        }
        "ViewportPointToRay" | "ScreenPointToRay" => {
            let screen = key == "ScreenPointToRay";
            let method: &'static str = if screen {
                "ScreenPointToRay"
            } else {
                "ViewportPointToRay"
            };
            lua.create_function(move |lua, args: Variadic<Value>| -> mlua::Result<Value> {
                let (this, args) = self_args(args, method)?;
                let (instance, host) = instance_self(&this)?;
                let x = number(&args, 0, method)?;
                let y = number(&args, 1, method)?;
                let depth = match args.get(2) {
                    None | Some(Value::Nil) => 0.0,
                    Some(value) => number_arg(value, method)?,
                };
                let viewport = camera_viewport(&host, &instance);
                let ray = provider(&host)?
                    .ray(instance.referent(), x, y, depth, viewport, screen)
                    .ok_or_else(|| {
                        mlua::Error::RuntimeError(format!(
                            "{method} could not build a ray for this camera"
                        ))
                    })?;
                let ray = datatypes::create_userdata(lua, ray)?;
                Ok(Value::UserData(ray))
            })
            .ok()
        }
        "GetRenderCFrame" => lua
            .create_function(move |lua, args: Variadic<Value>| -> mlua::Result<Value> {
                let (this, _) = self_args(args, "GetRenderCFrame")?;
                let (instance, _) = instance_self(&this)?;
                let cframe = camera_cframe(&instance);
                let cframe = datatypes::create_userdata(lua, cframe)?;
                Ok(Value::UserData(cframe))
            })
            .ok(),
        _ => None,
    }
}

/// The default values of the `Camera` properties the renderer derives.
///
/// Only a missing stored value is answered here; a value the renderer or a
/// script wrote is read through the ordinary property path.
pub(crate) fn special_property(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    class: &str,
    key: &str,
) -> Result<Option<Value>, ScriptError> {
    let metadata = host.borrow().metadata.clone();
    if !host::is_a(metadata.as_ref(), class, "Camera") {
        return Ok(None);
    }
    let missing = instance.get_property(key).is_none();
    if !missing {
        return Ok(None);
    }
    let value = match key {
        "ViewportSize" => {
            datatypes::create_userdata(lua, Vector2::new(1.0, 1.0)).map_err(ScriptError::from)?
        }
        "CFrame" => datatypes::create_userdata(
            lua,
            CFrame::look_at(Vector3::new(0.0, 20.0, 20.0), Vector3::ZERO),
        )
        .map_err(ScriptError::from)?,
        "Focus" => datatypes::create_userdata(lua, CFrame::new(0.0, 0.0, -5.0))
            .map_err(ScriptError::from)?,
        _ => return Ok(None),
    };
    Ok(Some(Value::UserData(value)))
}

/// Clamps a `Camera.FieldOfView` write to its documented range.
pub(crate) fn clamp_property_write(
    host: &Rc<RefCell<HostState>>,
    class: &str,
    name: &str,
    variant: Variant,
) -> Result<Variant, ScriptError> {
    if name != "FieldOfView" {
        return Ok(variant);
    }
    let metadata = host.borrow().metadata.clone();
    if !host::is_a(metadata.as_ref(), class, "Camera") {
        return Ok(variant);
    }
    let degrees = match &variant {
        Variant::Float32(value) => *value,
        Variant::Float64(value) => *value as f32,
        _ => return Ok(variant),
    };
    let clamped = if degrees.is_nan() {
        70.0
    } else {
        degrees.clamp(MIN_FIELD_OF_VIEW, MAX_FIELD_OF_VIEW)
    };
    Ok(Variant::Float32(clamped))
}

/// The `Camera.CFrame` value, including the documented default.
pub(crate) fn camera_cframe(instance: &rbx_dom::Instance) -> CFrame {
    match instance.get_property("CFrame") {
        Some(Variant::CFrame(cframe)) => cframe,
        _ => CFrame::look_at(Vector3::new(0.0, 20.0, 20.0), Vector3::ZERO),
    }
}

/// The client viewport used for this camera.
fn camera_viewport(host: &Rc<RefCell<HostState>>, instance: &rbx_dom::Instance) -> CameraViewport {
    let size = match instance.get_property("ViewportSize") {
        Some(Variant::Vector2(size)) if size.x.is_finite() && size.y.is_finite() => size,
        _ => Vector2::new(1.0, 1.0),
    };
    let gui_inset = crate::coregui_script::gui_inset(host);
    CameraViewport { size, gui_inset }
}

fn provider(host: &Rc<RefCell<HostState>>) -> mlua::Result<Rc<dyn CameraProjection>> {
    host.borrow().camera.clone().ok_or_else(|| {
        mlua::Error::RuntimeError(
            "camera projection is unavailable: the host installed no projection provider"
                .to_owned(),
        )
    })
}

fn instance_self(this: &AnyUserData) -> mlua::Result<(rbx_dom::Instance, Rc<RefCell<HostState>>)> {
    let data = this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError("expected an Instance".to_owned()))?;
    Ok((data.instance.clone(), Rc::clone(&data.host)))
}

/// Splits a method call into its receiver and the remaining arguments.
fn self_args(args: Variadic<Value>, member: &str) -> mlua::Result<(AnyUserData, Vec<Value>)> {
    let mut values: Vec<Value> = args.to_vec();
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
                datatypes::describe(&other)
            )));
        }
    };
    Ok((this, values))
}

fn number(args: &[Value], index: usize, member: &str) -> mlua::Result<f32> {
    match args.get(index) {
        Some(value) => number_arg(value, member),
        None => Err(mlua::Error::RuntimeError(format!(
            "{member} is missing argument #{}",
            index + 1
        ))),
    }
}

fn number_arg(value: &Value, member: &str) -> mlua::Result<f32> {
    datatypes::number(value)
        .map_err(|error| mlua::Error::RuntimeError(format!("{member} expects a number: {error}")))
}
