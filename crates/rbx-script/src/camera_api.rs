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

use mlua::{AnyUserData, Function, Lua, MultiValue, Table, Value, Variadic};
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
        host::is_a(metadata.as_ref(), class, "Camera")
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
                let (instance, host) = instance_self(&this)?;
                let mut cframe = camera_cframe(&instance);
                let roll = {
                    let state = host.borrow();
                    state
                        .content_state
                        .cameras
                        .get(&instance.referent())
                        .map(|camera| camera.roll)
                        .unwrap_or(0.0)
                };
                if roll != 0.0 {
                    cframe = cframe * CFrame::from_axis_angle(Vector3::Z_AXIS, roll);
                }
                let cframe = datatypes::create_userdata(lua, cframe)?;
                Ok(Value::UserData(cframe))
            })
            .ok(),
        // The deprecated pose helpers. Their documented arguments, units and
        // return shapes are in the Creator Hub `Camera` reference; the two
        // speed getters are documented as nonfunctional and answer zero.
        "GetPanSpeed" | "GetTiltSpeed" => lua
            .create_function(move |_, this: AnyUserData| {
                let _ = instance_self(&this)?;
                Ok(0.0_f32)
            })
            .ok(),
        "GetRoll" => lua
            .create_function(move |_, this: AnyUserData| {
                let (instance, host) = instance_self(&this)?;
                let roll = host
                    .borrow()
                    .content_state
                    .cameras
                    .get(&instance.referent())
                    .map(|camera| camera.roll)
                    .unwrap_or(0.0);
                Ok(roll)
            })
            .ok(),
        "SetRoll" => lua
            .create_function(move |_, (this, roll): (AnyUserData, Value)| {
                let (instance, host) = instance_self(&this)?;
                let roll = number_arg(&roll, "SetRoll")?;
                // The reference restricts the roll to `Scriptable` cameras and
                // drops it when the camera leaves that type.
                if camera_type_value(&instance) != 6 {
                    return Ok(());
                }
                host.borrow_mut()
                    .content_state
                    .camera(instance.referent())
                    .roll = roll;
                Ok(())
            })
            .ok(),
        "SetCameraPanMode" => lua
            .create_function(move |_, args: Variadic<Value>| {
                let (this, args) = self_args(args, "SetCameraPanMode")?;
                let (instance, host) = instance_self(&this)?;
                let mode = match args.first() {
                    None | Some(Value::Nil) => 0,
                    Some(value) => enum_number(value).ok_or_else(|| {
                        mlua::Error::RuntimeError(
                            "invalid argument #1 to 'SetCameraPanMode' (CameraPanMode expected)"
                                .to_owned(),
                        )
                    })?,
                };
                if mode > 1 {
                    return Err(mlua::Error::RuntimeError(
                        "invalid argument #1 to 'SetCameraPanMode' (CameraPanMode expected)"
                            .to_owned(),
                    ));
                }
                host.borrow_mut()
                    .content_state
                    .camera(instance.referent())
                    .pan_mode = mode;
                Ok(())
            })
            .ok(),
        "Interpolate" => lua
            .create_function(
                move |_,
                      (this, end_cframe, end_focus, duration): (
                    AnyUserData,
                    Value,
                    Value,
                    Value,
                )| {
                    let (instance, host) = instance_self(&this)?;
                    if camera_type_value(&instance) != 6 {
                        return Err(mlua::Error::RuntimeError(
                            "Interpolate is only available on a Scriptable camera".to_owned(),
                        ));
                    }
                    let end_cframe =
                        datatypes::userdata::<CFrame>(&end_cframe, "CFrame").map_err(|error| {
                            mlua::Error::RuntimeError(format!(
                                "invalid argument #1 to 'Interpolate' ({error})"
                            ))
                        })?;
                    let end_focus =
                        datatypes::userdata::<CFrame>(&end_focus, "CFrame").map_err(|error| {
                            mlua::Error::RuntimeError(format!(
                                "invalid argument #2 to 'Interpolate' ({error})"
                            ))
                        })?;
                    let duration = number_arg(&duration, "Interpolate")?.max(0.0) as f64;
                    let start_cframe = camera_cframe(&instance);
                    let start_focus = match instance.get_property("Focus") {
                        Some(Variant::CFrame(focus)) => focus,
                        _ => CFrame::new(0.0, 0.0, -5.0),
                    };
                    let mut state = host.borrow_mut();
                    let camera = state.content_state.camera(instance.referent());
                    camera.interpolation = Some(crate::content_state::CameraInterpolation {
                        start_cframe,
                        end_cframe,
                        start_focus,
                        end_focus,
                        elapsed: 0.0,
                        duration,
                    });
                    Ok(())
                },
            )
            .ok(),
        "PanUnits" => lua
            .create_function(move |_, (this, units): (AnyUserData, Value)| {
                let (instance, host) = instance_self(&this)?;
                let units = number_arg(&units, "PanUnits")?;
                let angle = units * 45.0_f32.to_radians();
                orbit_camera(&instance, &host, angle, None);
                Ok(())
            })
            .ok(),
        "TiltUnits" => lua
            .create_function(move |_, (this, units): (AnyUserData, Value)| {
                let (instance, host) = instance_self(&this)?;
                let units = number_arg(&units, "TiltUnits")?;
                let angle = units * 10.0_f32.to_radians();
                let constrained = orbit_camera(&instance, &host, 0.0, Some(angle));
                Ok(constrained)
            })
            .ok(),
        "ZoomToExtents" => lua
            .create_function(
                move |_, (this, cframe, size): (AnyUserData, Value, Value)| {
                    let (instance, _) = instance_self(&this)?;
                    let bounding =
                        datatypes::userdata::<CFrame>(&cframe, "CFrame").map_err(|error| {
                            mlua::Error::RuntimeError(format!(
                                "invalid argument #1 to 'ZoomToExtents' ({error})"
                            ))
                        })?;
                    let size =
                        datatypes::userdata::<Vector3>(&size, "Vector3").map_err(|error| {
                            mlua::Error::RuntimeError(format!(
                                "invalid argument #2 to 'ZoomToExtents' ({error})"
                            ))
                        })?;
                    zoom_to_extents(&instance, bounding, size);
                    Ok(())
                },
            )
            .ok(),
        "GetPartsObscuringTarget" => lua
            .create_function(
                move |lua, (this, points, ignore): (AnyUserData, Table, Value)| {
                    let (instance, host) = instance_self(&this)?;
                    let origin = camera_cframe(&instance).position();
                    let ignore = ignore_list(&ignore, "GetPartsObscuringTarget")?;
                    let mut hit_refs: Vec<Ref> = Vec::new();
                    for point in points.sequence_values::<Value>() {
                        let point = datatypes::userdata::<Vector3>(&point?, "Vector3").map_err(
                            |error| {
                                mlua::Error::RuntimeError(format!(
                                    "invalid cast point in 'GetPartsObscuringTarget' ({error})"
                                ))
                            },
                        )?;
                        if let Some(hit) = raycast(&host, origin, point, &ignore)?
                            && !hit_refs.contains(&hit)
                        {
                            hit_refs.push(hit);
                        }
                    }
                    let table = lua.create_table()?;
                    let mut index = 1;
                    for referent in hit_refs {
                        let Some(part) = host.borrow().instance(referent) else {
                            continue;
                        };
                        if part.class_name() == "Terrain" {
                            continue;
                        }
                        table.raw_set(
                            index,
                            Value::UserData(crate::instance_api::instance_value(
                                lua, &host, &part,
                            )?),
                        )?;
                        index += 1;
                    }
                    Ok(Value::Table(table))
                },
            )
            .ok(),
        "GetLargestCutoffDistance" => lua
            .create_function(move |_, (this, ignore): (AnyUserData, Value)| {
                let (instance, host) = instance_self(&this)?;
                let ignore = ignore_list(&ignore, "GetLargestCutoffDistance")?;
                let camera = camera_cframe(&instance).position();
                let focus = match instance.get_property("Focus") {
                    Some(Variant::CFrame(focus)) => focus.position(),
                    _ => Vector3::new(0.0, 0.0, -5.0),
                };
                let distance = (camera - focus).magnitude();
                let Some(hit) = raycast(&host, focus, camera, &ignore)? else {
                    return Ok(0.0_f32);
                };
                let hit_distance = {
                    let world = host.borrow().world.clone();
                    let Some(world) = world else {
                        return Ok(0.0_f32);
                    };
                    let result = world.borrow_mut().raycast(
                        focus,
                        camera - focus,
                        &rbx_script_raycast_query(&ignore),
                    );
                    match result {
                        Ok(Some(hit)) => hit.distance,
                        _ => 0.0,
                    }
                };
                let _ = hit;
                Ok((distance - hit_distance).max(0.0))
            })
            .ok(),
        _ => None,
    }
}

/// Reads an enum item or number.
fn enum_number(value: &Value) -> Option<u32> {
    match value {
        Value::UserData(userdata) if userdata.is::<crate::enum_api::EnumItemData>() => userdata
            .borrow::<crate::enum_api::EnumItemData>()
            .ok()
            .map(|item| item.value),
        Value::Integer(value) => u32::try_from(*value).ok(),
        Value::Number(value) if value.is_finite() && *value >= 0.0 => Some(*value as u32),
        _ => None,
    }
}

/// Reads `Camera.CameraType` as its enum value.
fn camera_type_value(instance: &rbx_dom::Instance) -> u32 {
    match instance.get_property("CameraType") {
        Some(Variant::Enum(value)) => value.0,
        _ => 0,
    }
}

/// Parses an `Instances` ignore list into referents.
fn ignore_list(value: &Value, member: &str) -> mlua::Result<Vec<Ref>> {
    let Value::Table(table) = value else {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{member}' (array of Instances expected)"
        )));
    };
    let mut refs = Vec::new();
    for instance in table.clone().sequence_values::<AnyUserData>() {
        let instance = instance?;
        refs.push(
            instance
                .borrow::<InstanceData>()
                .map_err(|_| {
                    mlua::Error::RuntimeError(format!(
                        "invalid argument to '{member}' (array of Instances expected)"
                    ))
                })?
                .instance
                .referent(),
        );
    }
    Ok(refs)
}

/// A raycast query excluding `ignore`.
fn rbx_script_raycast_query(ignore: &[Ref]) -> crate::world::RaycastQuery {
    let mut query = crate::world::RaycastQuery::default();
    query.filter.exclude = ignore.to_vec();
    query
}

/// Casts from `origin` toward `target`, returning the hit instance.
fn raycast(
    host: &Rc<RefCell<HostState>>,
    origin: Vector3,
    target: Vector3,
    ignore: &[Ref],
) -> mlua::Result<Option<Ref>> {
    let direction = target - origin;
    let length = direction.magnitude();
    if length <= f32::EPSILON {
        return Ok(None);
    }
    let world = host.borrow().world.clone().ok_or_else(|| {
        mlua::Error::RuntimeError(
            "camera obscuring queries need a physics provider, and this host has none".to_owned(),
        )
    })?;
    // `WorldQueries::raycast` takes a direction whose magnitude is the cast
    // distance, like `Workspace:Raycast`.
    let result = world
        .borrow_mut()
        .raycast(origin, direction, &rbx_script_raycast_query(ignore))
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    Ok(result
        .filter(|hit| hit.distance <= length)
        .map(|hit| hit.instance))
}

/// Orbits the camera around its `Focus`.
///
/// `yaw` rotates about the world Y axis (the documented `PanUnits` movement);
/// `tilt` rotates about the camera's right vector and clamps the resulting
/// pitch to ±81.05°. Returns whether the tilt was constrained.
fn orbit_camera(
    instance: &rbx_dom::Instance,
    _host: &Rc<RefCell<HostState>>,
    yaw: f32,
    tilt: Option<f32>,
) -> bool {
    let camera = camera_cframe(instance);
    let focus = match instance.get_property("Focus") {
        Some(Variant::CFrame(focus)) => focus.position(),
        _ => Vector3::new(0.0, 0.0, -5.0),
    };
    let pivot = CFrame::from_position(focus);
    let mut rotated = if yaw != 0.0 {
        pivot * CFrame::from_axis_angle(Vector3::Y_AXIS, yaw) * pivot.inverse() * camera
    } else {
        camera
    };
    let mut constrained = false;
    if let Some(tilt) = tilt {
        // The camera looks at `focus`; its elevation there is the tilt the
        // clamp applies to. Rebuilding the orbit from the clamped elevation
        // keeps the distance and the look-at relation.
        let to_focus = focus - rotated.position();
        let distance = to_focus.magnitude();
        let horizontal = Vector3::new(to_focus.x, 0.0, to_focus.z);
        let horizontal_length = horizontal.magnitude();
        if distance > 1e-5 && horizontal_length > 1e-5 {
            let elevation = (to_focus.y / distance).clamp(-1.0, 1.0).asin();
            let limit = 81.05_f32.to_radians();
            let mut candidate = elevation + tilt;
            if candidate.abs() > limit {
                candidate = candidate.clamp(-limit, limit);
                constrained = true;
            }
            let horizontal_dir = horizontal * (1.0 / horizontal_length);
            let direction = horizontal_dir * candidate.cos() + Vector3::Y_AXIS * candidate.sin();
            let position = focus - direction * distance;
            rotated = CFrame::look_at(position, focus);
        }
    }
    let _ = instance.set_property("CFrame", Variant::CFrame(rotated));
    constrained
}

/// Zooms the camera so an oriented box fits inside the viewport.
///
/// The fit uses the box's bounding sphere, which always keeps the box
/// uncropped; the exact oriented-box solve the reference uses is not
/// documented.
fn zoom_to_extents(instance: &rbx_dom::Instance, bounding: CFrame, size: Vector3) {
    let radius = size.magnitude() * 0.5;
    let camera = camera_cframe(instance);
    let viewport = match instance.get_property("ViewportSize") {
        Some(Variant::Vector2(size)) if size.x > 0.0 && size.y > 0.0 => size,
        _ => Vector2::new(1.0, 1.0),
    };
    let fov = match instance.get_property("FieldOfView") {
        Some(Variant::Float32(value)) => value.clamp(MIN_FIELD_OF_VIEW, MAX_FIELD_OF_VIEW),
        _ => 70.0,
    };
    let vertical = fov.to_radians() * 0.5;
    let horizontal = (vertical.tan() * (viewport.x / viewport.y)).atan();
    let half = vertical.min(horizontal);
    let distance = if radius <= 0.0 {
        0.0
    } else {
        radius / half.sin()
    };
    let position = bounding.position() - camera.look_vector() * distance;
    let adjusted = CFrame::from_matrix(position, camera.right_vector(), camera.up_vector());
    let _ = instance.set_property("CFrame", Variant::CFrame(adjusted));
}

/// Advances every running `Camera:Interpolate` tween by one frame.
pub(crate) fn advance(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    frame_delta: f64,
) -> Result<(), ScriptError> {
    let running: Vec<(Ref, crate::content_state::CameraInterpolation)> = host
        .borrow()
        .content_state
        .cameras
        .iter()
        .filter_map(|(referent, camera)| {
            camera
                .interpolation
                .map(|interpolation| (*referent, interpolation))
        })
        .collect();
    for (referent, interpolation) in running {
        let elapsed = interpolation.elapsed + frame_delta;
        let t = if interpolation.duration <= 0.0 {
            1.0
        } else {
            (elapsed / interpolation.duration).clamp(0.0, 1.0)
        };
        if let Some(instance) = host.borrow().instance(referent) {
            instance
                .set_property(
                    "CFrame",
                    Variant::CFrame(
                        interpolation
                            .start_cframe
                            .lerp(interpolation.end_cframe, t as f32),
                    ),
                )
                .map_err(|error| ScriptError::Lua(error.to_string()))?;
            instance
                .set_property(
                    "Focus",
                    Variant::CFrame(
                        interpolation
                            .start_focus
                            .lerp(interpolation.end_focus, t as f32),
                    ),
                )
                .map_err(|error| ScriptError::Lua(error.to_string()))?;
        }
        if t >= 1.0 {
            if let Some(camera) = host.borrow_mut().content_state.cameras.get_mut(&referent) {
                camera.interpolation = None;
            }
            crate::signal_api::fire_named(
                lua,
                host,
                referent,
                "InterpolationFinished",
                Vec::new(),
            )?;
        } else if let Some(camera) = host.borrow_mut().content_state.cameras.get_mut(&referent)
            && let Some(running) = &mut camera.interpolation
        {
            running.elapsed = elapsed;
        }
    }
    Ok(())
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
