//! `Player:GetMouse()` and the `PlayerMouse` object.
//!
//! The mouse reads its position from the installed input provider and its
//! target from the current camera plus the world query provider, so `X`,
//! `Y`, `Hit` and `Target` agree with the frame the player sees. Movement,
//! button and wheel signals are fired by the input pipeline as those inputs
//! are dispatched. Without a camera or world provider (a server context) the
//! properties still answer: position and view size are zero and the target
//! is nil.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use mlua::{AnyUserData, Lua, UserData, UserDataFields, Value};
use rbx_math::{CFrame, Ray, Vector2, Vector3};
use rbx_variant::Ref;

use crate::camera_api::CameraViewport;
use crate::error::ScriptError;
use crate::host::HostState;
use crate::instance_api::{self, InstanceData};
use crate::signal_api::{self, HostSignal};
use crate::world::{QueryFilter, RaycastQuery};

/// The distance a `PlayerMouse` ray reaches, in studs.
pub(crate) const MOUSE_RAY_LENGTH: f32 = 1000.0;

/// The mutable script-side state of one mouse.
#[derive(Debug, Default)]
struct MouseState {
    target_filter: Option<Ref>,
    icon: String,
}

/// The `PlayerMouse` userdata handed out by `Player:GetMouse()`.
pub(crate) struct PlayerMouseData {
    host: Rc<RefCell<HostState>>,
    player: Ref,
    state: RefCell<MouseState>,
}

impl fmt::Debug for PlayerMouseData {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PlayerMouse")
            .field("player", &self.player)
            .finish_non_exhaustive()
    }
}

impl PlayerMouseData {
    fn mouse_position(&self) -> Vector2 {
        let host = self.host.borrow();
        let Some(input) = &host.input else {
            return Vector2::ZERO;
        };
        let location = input.get_mouse_location();
        drop(host);
        let inset = crate::coregui_script::gui_inset(&self.host);
        Vector2::new(location.x - inset.x, location.y - inset.y)
    }

    fn view_size(&self) -> Vector2 {
        camera_viewport(&self.host)
            .map(|viewport| viewport.size)
            .unwrap_or(Vector2::new(1.0, 1.0))
    }

    fn unit_ray(&self, position: Vector2) -> Ray {
        let (provider, referent) = {
            let host = self.host.borrow();
            let Some(workspace) = &host.workspace else {
                return Ray::new(Vector3::ZERO, Vector3::ZERO);
            };
            let Some(camera) =
                workspace
                    .get_property("CurrentCamera")
                    .and_then(|value| match value {
                        rbx_variant::Variant::Ref(Some(referent)) => host.instance(referent),
                        _ => None,
                    })
            else {
                return Ray::new(Vector3::ZERO, Vector3::ZERO);
            };
            let Some(provider) = host.camera.clone() else {
                return Ray::new(Vector3::ZERO, Vector3::ZERO);
            };
            (provider, camera.referent())
        };
        let Some(viewport) = camera_viewport(&self.host) else {
            return Ray::new(Vector3::ZERO, Vector3::ZERO);
        };
        provider
            .ray(referent, position.x, position.y, 0.0, viewport, false)
            .unwrap_or_else(|| Ray::new(Vector3::ZERO, Vector3::ZERO))
    }

    fn hit_and_target(&self) -> (CFrame, Option<Ref>) {
        let position = self.mouse_position();
        let ray = self.unit_ray(position);
        let reach = ray.direction.unit() * MOUSE_RAY_LENGTH;
        let filter = self.state.borrow().target_filter;
        let hit = {
            let host = self.host.borrow();
            let provider = host.world.clone();
            drop(host);
            provider.and_then(|provider| {
                let params = RaycastQuery {
                    filter: QueryFilter {
                        exclude: filter.into_iter().collect(),
                        ..QueryFilter::default()
                    },
                    ..RaycastQuery::default()
                };
                provider
                    .borrow_mut()
                    .raycast(ray.origin, reach, &params)
                    .ok()
                    .flatten()
            })
        };
        match hit {
            Some(result) => {
                let direction = ray.direction.unit();
                let point = result.position;
                let hit_cframe = if direction == Vector3::ZERO {
                    CFrame::new(point.x, point.y, point.z)
                } else {
                    CFrame::look_at(point, point + direction)
                };
                (hit_cframe, Some(result.instance))
            }
            None => {
                let point = ray.origin + reach;
                let direction = ray.direction.unit();
                let cframe = if direction == Vector3::ZERO {
                    CFrame::new(point.x, point.y, point.z)
                } else {
                    CFrame::look_at(point, point + direction)
                };
                (cframe, None)
            }
        }
    }

    fn signal(&self, lua: &Lua, name: &str) -> mlua::Result<Value> {
        let value = signal_api::signal_value(
            lua,
            &self.host,
            HostSignal::Named {
                instance: self.player,
                name: name.to_owned(),
            },
        )?;
        Ok(Value::UserData(value))
    }
}

impl UserData for PlayerMouseData {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        // `Mouse` is an engine class; `typeof` reports "Instance" and the
        // class name is readable like any other engine object.
        fields.add_meta_field("__type", "Instance");
        fields.add_field_method_get("ClassName", |_, _| Ok("Mouse"));
        fields.add_field_method_get("X", |_, this| Ok(f64::from(this.mouse_position().x)));
        fields.add_field_method_get("Y", |_, this| Ok(f64::from(this.mouse_position().y)));
        fields.add_field_method_get("ViewSizeX", |_, this| Ok(f64::from(this.view_size().x)));
        fields.add_field_method_get("ViewSizeY", |_, this| Ok(f64::from(this.view_size().y)));
        fields.add_field_method_get("Target", |lua, this| {
            let (_, target) = this.hit_and_target();
            let Some(target) = target else {
                return Ok(Value::Nil);
            };
            let host = this.host.borrow();
            let Some(instance) = host.instance(target) else {
                return Ok(Value::Nil);
            };
            drop(host);
            Ok(Value::UserData(instance_api::instance_value(
                lua, &this.host, &instance,
            )?))
        });
        fields.add_field_method_get("Hit", |lua, this| {
            let (hit, _) = this.hit_and_target();
            Ok(Value::UserData(crate::datatypes::create_userdata(
                lua, hit,
            )?))
        });
        fields.add_field_method_get("UnitRay", |lua, this| {
            let ray = this.unit_ray(this.mouse_position());
            Ok(Value::UserData(crate::datatypes::create_userdata(
                lua, ray,
            )?))
        });
        fields.add_field_method_get("TargetFilter", |lua, this| {
            let filter = this.state.borrow().target_filter;
            let Some(filter) = filter else {
                return Ok(Value::Nil);
            };
            let host = this.host.borrow();
            let Some(instance) = host.instance(filter) else {
                return Ok(Value::Nil);
            };
            drop(host);
            Ok(Value::UserData(instance_api::instance_value(
                lua, &this.host, &instance,
            )?))
        });
        fields.add_field_method_set("TargetFilter", |_, this, value: Value| {
            let filter = match value {
                Value::Nil => None,
                Value::UserData(userdata) if userdata.is::<InstanceData>() => {
                    Some(userdata.borrow::<InstanceData>()?.instance.referent())
                }
                _ => {
                    return Err(mlua::Error::RuntimeError(
                        "Mouse.TargetFilter expects an Instance or nil".to_owned(),
                    ));
                }
            };
            this.state.borrow_mut().target_filter = filter;
            Ok(())
        });
        fields.add_field_method_get("Icon", |_, this| {
            let provider = this.host.borrow().input.clone();
            if let Some(provider) = provider {
                return Ok(provider.player_mouse_icon());
            }
            Ok(this.state.borrow().icon.clone())
        });
        fields.add_field_method_set("Icon", |_, this, value: Value| {
            let icon = match value {
                Value::String(text) => text
                    .to_str()
                    .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?
                    .to_string(),
                _ => {
                    return Err(mlua::Error::RuntimeError(
                        "Mouse.Icon expects a string".to_owned(),
                    ));
                }
            };
            this.state.borrow_mut().icon = icon.clone();
            let provider = this.host.borrow().input.clone();
            if let Some(provider) = provider {
                provider.set_player_mouse_icon(&icon);
            }
            Ok(())
        });
        for name in [
            "Button1Down",
            "Button1Up",
            "Move",
            "WheelForward",
            "WheelBackward",
            "KeyDown",
            "KeyUp",
        ] {
            fields.add_field_method_get(name, move |lua, this| this.signal(lua, name));
        }
    }
}

/// Returns the cached mouse for `player`, creating it on first use.
pub(crate) fn mouse_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    player: Ref,
) -> mlua::Result<AnyUserData> {
    if let Some(cached) = host.borrow().player_mouse.get(&player).cloned() {
        return Ok(cached);
    }
    let value = lua.create_userdata(PlayerMouseData {
        host: Rc::clone(host),
        player,
        state: RefCell::new(MouseState::default()),
    })?;
    host.borrow_mut().player_mouse.insert(player, value.clone());
    Ok(value)
}

/// Fires the `PlayerMouse` signal for one input event, if it is a mouse event.
///
/// Called by the input sink after the `UserInputService` delivery of the same
/// event, so a handler sees the event that produced it.
pub(crate) fn fire_input(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    event: &crate::input::InputEventView,
) -> Result<(), ScriptError> {
    let (input, kind) = match event {
        crate::input::InputEventView::InputBegan { input, .. } => (input, InputKind::Began),
        crate::input::InputEventView::InputEnded { input, .. } => (input, InputKind::Ended),
        crate::input::InputEventView::InputChanged { input, .. } => (input, InputKind::Changed),
        _ => return Ok(()),
    };
    let input_type = input.user_input_type();
    let name = match (kind, input_type) {
        (InputKind::Changed, 4) => "Move",
        (InputKind::Changed, 3) => {
            if input.position().y >= 0.0 {
                "WheelForward"
            } else {
                "WheelBackward"
            }
        }
        (InputKind::Began, 0) => "Button1Down",
        (InputKind::Ended, 0) => "Button1Up",
        _ => return Ok(()),
    };
    let Some(player) = local_player(host) else {
        return Ok(());
    };
    signal_api::fire_named(lua, host, player, name, Vec::new())
}

/// Which input phase an event belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InputKind {
    Began,
    Changed,
    Ended,
}

/// The local player referent, when the context has one.
fn local_player(host: &Rc<RefCell<HostState>>) -> Option<Ref> {
    host.borrow()
        .network
        .as_ref()
        .and_then(|network| network.borrow().local_player())
}

/// The current camera's viewport, when a camera exists.
fn camera_viewport(host: &Rc<RefCell<HostState>>) -> Option<CameraViewport> {
    let size = {
        let state = host.borrow();
        let workspace = state.workspace.as_ref()?;
        let camera = workspace
            .get_property("CurrentCamera")
            .and_then(|value| match value {
                rbx_variant::Variant::Ref(Some(referent)) => state.instance(referent),
                _ => None,
            })?;
        match camera.get_property("ViewportSize") {
            Some(rbx_variant::Variant::Vector2(size))
                if size.x.is_finite() && size.y.is_finite() =>
            {
                size
            }
            _ => Vector2::new(1.0, 1.0),
        }
    };
    let gui_inset = crate::coregui_script::gui_inset(host);
    Some(CameraViewport { size, gui_inset })
}
