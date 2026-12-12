//! `PathfindingService` and the `Path`/`PathWaypoint` datatypes.
//!
//! The engine has no navmesh, so a computed path is the straight segment from
//! the start to the finish. That is enough for the default click-to-move
//! controller on open ground, and the path object exposes the documented
//! surface (`Status`, `GetWaypoints`, `Blocked`, `ComputeAsync`) so scripts can
//! drive it exactly as on the official client.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{AnyUserData, Lua, MetaMethod, UserData, UserDataFields, UserDataMethods, Value};
use rbx_math::Vector3;

use crate::error::ScriptError;
use crate::host::HostState;
use crate::signal_api::{self, HostSignal};

/// Signal domain of a `Path.Blocked` object.
const PATH_DOMAIN: u16 = 0x7A11;

/// One waypoint of a computed path.
#[derive(Debug, Clone, Copy)]
struct Waypoint {
    position: Vector3,
    action: u32,
}

#[derive(Debug)]
struct PathState {
    status: u32,
    waypoints: Vec<Waypoint>,
}

/// One script-visible `Path` object.
struct PathData {
    host: Rc<RefCell<HostState>>,
    id: u64,
    state: RefCell<PathState>,
}

impl UserData for PathData {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field("__type", "Path");
        fields.add_field_method_get("Status", |lua, this| {
            let status = this.state.borrow().status;
            crate::input::enum_item_value(lua, &this.host, "PathStatus", status)
                .map_err(mlua::Error::from)
        });
        fields.add_field_method_get("Blocked", |lua, this| {
            let signal = HostSignal::Object {
                domain: PATH_DOMAIN,
                id: this.id,
                name: "Blocked".to_owned(),
            };
            signal_api::signal_value(lua, &this.host, signal)
                .map(Value::UserData)
                .map_err(mlua::Error::from)
        });
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method(
            "ComputeAsync",
            |_, this, (start, finish): (Value, Value)| {
                let start = vector(&start, "ComputeAsync")?;
                let finish = vector(&finish, "ComputeAsync")?;
                let mut state = this.state.borrow_mut();
                // A start and finish on the same spot is still a usable path.
                state.waypoints = vec![
                    Waypoint {
                        position: start,
                        action: 0,
                    },
                    Waypoint {
                        position: finish,
                        action: 0,
                    },
                ];
                state.status = 0;
                Ok(())
            },
        );
        methods.add_method("GetWaypoints", |lua, this, ()| {
            let state = this.state.borrow();
            let table = lua.create_table()?;
            for (index, waypoint) in state.waypoints.iter().enumerate() {
                table.raw_set(index + 1, waypoint_value(lua, &this.host, *waypoint)?)?;
            }
            Ok(table)
        });
        methods.add_method("CheckOcclusionAsync", |_, _this, _: Value| Ok(0i64));
        methods.add_meta_method(MetaMethod::ToString, |_, this, ()| {
            let state = this.state.borrow();
            Ok(format!(
                "Path(Status:{}, Waypoints:{})",
                state.status,
                state.waypoints.len()
            ))
        });
    }
}

/// One script-visible `PathWaypoint`.
struct WaypointData {
    host: Rc<RefCell<HostState>>,
    waypoint: Waypoint,
    label: String,
}

impl UserData for WaypointData {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field("__type", "PathWaypoint");
        fields.add_field_method_get("Position", |lua, this| {
            crate::datatypes::create_userdata(lua, this.waypoint.position)
        });
        fields.add_field_method_get("Action", |lua, this| {
            crate::input::enum_item_value(
                lua,
                &this.host,
                "PathWaypointAction",
                this.waypoint.action,
            )
            .map_err(mlua::Error::from)
        });
        fields.add_field_method_get("Label", |_, this| Ok(this.label.clone()));
    }
}

fn waypoint_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    waypoint: Waypoint,
) -> mlua::Result<Value> {
    Ok(Value::UserData(lua.create_userdata(WaypointData {
        host: Rc::clone(host),
        waypoint,
        label: String::new(),
    })?))
}

fn vector(value: &Value, member: &str) -> mlua::Result<Vector3> {
    crate::datatypes::userdata::<Vector3>(value, "Vector3")
        .map_err(|error| mlua::Error::RuntimeError(format!("{member} expects a Vector3: {error}")))
}

/// Installs the `PathfindingService` methods and the `PathWaypoint` global.
pub(crate) fn install(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let next_id = Rc::new(RefCell::new(0u64));

    let create_path = {
        let host = Rc::clone(host);
        let next_id = Rc::clone(&next_id);
        lua.create_function(
            move |lua, (_this, _options): (AnyUserData, Option<Value>)| {
                let mut id = next_id.borrow_mut();
                *id += 1;
                let path = PathData {
                    host: Rc::clone(&host),
                    id: *id,
                    state: RefCell::new(PathState {
                        status: 0,
                        waypoints: Vec::new(),
                    }),
                };
                Ok(Value::UserData(lua.create_userdata(path)?))
            },
        )?
    };
    let find_path = {
        let host = Rc::clone(host);
        let next_id = Rc::clone(&next_id);
        lua.create_function(
            move |lua, (_this, start, finish): (AnyUserData, Value, Value)| {
                let start = vector(&start, "FindPathAsync")?;
                let finish = vector(&finish, "FindPathAsync")?;
                let mut id = next_id.borrow_mut();
                *id += 1;
                let path = PathData {
                    host: Rc::clone(&host),
                    id: *id,
                    state: RefCell::new(PathState {
                        status: 0,
                        waypoints: vec![
                            Waypoint {
                                position: start,
                                action: 0,
                            },
                            Waypoint {
                                position: finish,
                                action: 0,
                            },
                        ],
                    }),
                };
                Ok(Value::UserData(lua.create_userdata(path)?))
            },
        )?
    };

    // The deprecated compute family returns the same straight-line path.
    let compute_path = {
        let host = Rc::clone(host);
        let next_id = Rc::clone(&next_id);
        lua.create_function(
            move |lua,
                  (_this, start, finish, _max_distance): (
                AnyUserData,
                Value,
                Value,
                Option<f32>,
            )| {
                let start = vector(&start, "ComputeRawPathAsync")?;
                let finish = vector(&finish, "ComputeRawPathAsync")?;
                let mut id = next_id.borrow_mut();
                *id += 1;
                let path = PathData {
                    host: Rc::clone(&host),
                    id: *id,
                    state: RefCell::new(PathState {
                        status: 0,
                        waypoints: vec![
                            Waypoint {
                                position: start,
                                action: 0,
                            },
                            Waypoint {
                                position: finish,
                                action: 0,
                            },
                        ],
                    }),
                };
                Ok(Value::UserData(lua.create_userdata(path)?))
            },
        )?
    };

    {
        let mut state = host.borrow_mut();
        state.functions.service_methods.insert(
            ("PathfindingService".to_owned(), "CreatePath".to_owned()),
            create_path,
        );
        state.functions.service_methods.insert(
            ("PathfindingService".to_owned(), "FindPathAsync".to_owned()),
            find_path,
        );
        for member in ["ComputeRawPathAsync", "ComputeSmoothPathAsync"] {
            state.functions.service_methods.insert(
                ("PathfindingService".to_owned(), member.to_owned()),
                compute_path.clone(),
            );
        }
    }

    let global = lua.create_table()?;
    let host_for_new = Rc::clone(host);
    global.set(
        "new",
        lua.create_function(move |lua, (position, action): (Value, Option<Value>)| {
            let position = vector(&position, "PathWaypoint.new")?;
            let action = action
                .as_ref()
                .and_then(crate::input::enum_item)
                .filter(|(name, _)| name == "PathWaypointAction")
                .map_or(0, |(_, value)| value);
            Ok(Value::UserData(lua.create_userdata(WaypointData {
                host: Rc::clone(&host_for_new),
                waypoint: Waypoint { position, action },
                label: String::new(),
            })?))
        })?,
    )?;
    lua.globals().set("PathWaypoint", global)?;
    Ok(())
}
