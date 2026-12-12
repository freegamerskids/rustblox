//! Frame phases, `RunService` signals and render-step bindings.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{AnyUserData, Lua, MultiValue, Value};
use rbx_variant::{Ref, Variant};

use crate::error::ScriptError;
use crate::host::{
    self, HostState, RenderBinding, ScriptContextKind, drain_workpoint, resume_due_legacy_timers,
    resume_due_task_timers, resume_due_timers,
};
use crate::instance_api::InstanceData;
use crate::signal_api;

/// The base physics worldstep rate.
const WORLDS_PER_SECOND: f64 = 240.0;

/// The per-frame worldstep ceiling.
const MAX_WORLDSTEPS: f64 = 16.0;

/// Wall-clock cost of the script-host phases of one scheduler frame.
///
/// Filled only when the host asks for profiling; the frame loop otherwise
/// skips every clock read.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ScriptFramePhases {
    /// Time spent in `RunService` signal handlers and render bindings.
    pub signals: std::time::Duration,
    /// Time spent resuming coroutines, timers and deferred jobs.
    pub resume: std::time::Duration,
    /// The physics step and its tree writes.
    pub physics: std::time::Duration,
    /// The audio row.
    pub audio: std::time::Duration,
    /// Network receive and send.
    pub network: std::time::Duration,
    /// Animation and tween advancement.
    pub animations: std::time::Duration,
    /// The client input row.
    pub input: std::time::Duration,
    /// Service frame phases (`begin_frame`, `post_simulation`,
    /// `heartbeat`).
    pub services: std::time::Duration,
}

/// Runs a closure while attributing its wall time to one phase, if profiling
/// is enabled.
fn timed<T>(
    profile: &mut Option<&mut ScriptFramePhases>,
    select: impl FnOnce(&mut ScriptFramePhases) -> &mut std::time::Duration,
    run: impl FnOnce() -> T,
) -> T {
    let start = profile.as_ref().map(|_| std::time::Instant::now());
    let output = run();
    if let (Some(phases), Some(start)) = (profile.as_deref_mut(), start) {
        *select(phases) += start.elapsed();
    }
    output
}

/// Fires one `RunService` signal, attributing it to the signal phase.
fn fire_timed(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    run_service: Ref,
    name: &str,
    args: Vec<Value>,
    profile: &mut Option<&mut ScriptFramePhases>,
) -> Result<(), ScriptError> {
    timed(
        profile,
        |phases| &mut phases.signals,
        || fire(lua, host, run_service, name, args),
    )
}

/// Drains every pending resumption point, attributing it to the resume phase.
fn drain_timed(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    profile: &mut Option<&mut ScriptFramePhases>,
) -> Result<(), ScriptError> {
    timed(
        profile,
        |phases| &mut phases.resume,
        || drain_workpoint(lua, host),
    )
}

/// Runs one scheduler frame and every resumption point in canonical order.
pub(crate) fn run_frame(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    frame_delta: f64,
    mut profile: Option<&mut ScriptFramePhases>,
) -> Result<(), ScriptError> {
    let (sim_time, sim_delta, run_service, kind) = {
        let state = host.borrow();
        (
            state.sim_time,
            sim_delta(frame_delta),
            state.run_service,
            state.kind,
        )
    };
    timed(
        &mut profile,
        |phases| &mut phases.services,
        || crate::services_api::begin_frame(lua, host),
    )?;
    timed(
        &mut profile,
        |phases| &mut phases.network,
        || crate::net::receive_phase(lua, host),
    )?;
    timed(
        &mut profile,
        |phases| &mut phases.network,
        || crate::host::drain_web_callbacks(lua, host),
    )?;
    if let Some(run_service) = run_service {
        fire_timed(
            lua,
            host,
            run_service,
            "PreAnimation",
            vec![Value::Number(sim_delta)],
            &mut profile,
        )?;
    }
    drain_timed(lua, host, &mut profile)?;
    timed(
        &mut profile,
        |phases| &mut phases.animations,
        || crate::anim_api::advance_animations(lua, host, sim_delta),
    )?;
    if let Some(run_service) = run_service {
        fire_timed(
            lua,
            host,
            run_service,
            "Stepped",
            vec![Value::Number(sim_time), Value::Number(sim_delta)],
            &mut profile,
        )?;
        fire_timed(
            lua,
            host,
            run_service,
            "PreSimulation",
            vec![Value::Number(sim_delta)],
            &mut profile,
        )?;
    }
    drain_timed(lua, host, &mut profile)?;
    timed(
        &mut profile,
        |phases| &mut phases.animations,
        || crate::anim_api::apply_animation_transforms(host),
    )?;
    timed(
        &mut profile,
        |phases| &mut phases.animations,
        || crate::constraint_api::advance_ik(host),
    )?;
    timed(
        &mut profile,
        |phases| &mut phases.physics,
        || run_physics(lua, host, sim_delta),
    )?;
    // `BindToCollisionSummaries` callbacks run once per frame, after the step
    // and its touch dispatch.
    timed(
        &mut profile,
        |phases| &mut phases.signals,
        || crate::part_api::fire_collision_summaries(lua, host, sim_time + sim_delta),
    )?;
    // The audio row advances the mixer by the frame's wall-clock delta. The
    // mixer keeps its own monotonic clock and is not limited by the physics
    // step cap, so slow frames still play audio in real time.
    timed(
        &mut profile,
        |phases| &mut phases.audio,
        || crate::audio::advance_frame(lua, host, frame_delta),
    )?;
    if let Some(run_service) = run_service {
        fire_timed(
            lua,
            host,
            run_service,
            "PostSimulation",
            vec![Value::Number(sim_delta)],
            &mut profile,
        )?;
    }
    drain_timed(lua, host, &mut profile)?;
    timed(
        &mut profile,
        |phases| &mut phases.services,
        || crate::services_api::post_simulation(lua, host),
    )?;

    match kind {
        ScriptContextKind::Server | ScriptContextKind::Plugin => {
            timed(
                &mut profile,
                |phases| &mut phases.resume,
                || resume_due_timers(lua, host, true),
            )?;
        }
        ScriptContextKind::Client => {
            timed(
                &mut profile,
                |phases| &mut phases.resume,
                || resume_due_task_timers(lua, host),
            )?;
        }
    }

    timed(
        &mut profile,
        |phases| &mut phases.services,
        || crate::services_api::heartbeat(lua, host),
    )?;
    timed(
        &mut profile,
        |phases| &mut phases.animations,
        || crate::anim_api::advance_tweens(lua, host, frame_delta),
    )?;
    if let Some(run_service) = run_service {
        fire_timed(
            lua,
            host,
            run_service,
            "Heartbeat",
            vec![Value::Number(frame_delta)],
            &mut profile,
        )?;
    }
    drain_timed(lua, host, &mut profile)?;
    timed(
        &mut profile,
        |phases| &mut phases.network,
        || crate::net::send_phase(host),
    );
    if kind == ScriptContextKind::Client {
        timed(
            &mut profile,
            |phases| &mut phases.input,
            || crate::input::run_frame_input(lua, host),
        )?;
    }

    if kind == ScriptContextKind::Client {
        timed(
            &mut profile,
            |phases| &mut phases.animations,
            || crate::camera_api::advance(lua, host, frame_delta),
        )?;
        timed(
            &mut profile,
            |phases| &mut phases.signals,
            || run_render_bindings(lua, host, frame_delta),
        )?;
        if let Some(run_service) = run_service {
            fire_timed(
                lua,
                host,
                run_service,
                "RenderStepped",
                vec![Value::Number(frame_delta)],
                &mut profile,
            )?;
            fire_timed(
                lua,
                host,
                run_service,
                "PreRender",
                vec![Value::Number(frame_delta)],
                &mut profile,
            )?;
        }
        drain_timed(lua, host, &mut profile)?;
        timed(
            &mut profile,
            |phases| &mut phases.resume,
            || resume_due_legacy_timers(lua, host),
        )?;
    }

    host.borrow_mut().sim_time += sim_delta;
    Ok(())
}

/// Runs the installed physics step and applies its tree writes, fall-plane
/// removals and touch transitions.
///
/// The provider borrow is dropped before any tree write or signal dispatch, so
/// a `Changed` or touch handler may query the world without re-entering a
/// borrowed provider.
fn run_physics(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    sim_delta: f64,
) -> Result<(), ScriptError> {
    let step = host.borrow().physics.clone();
    let Some(step) = step else {
        return Ok(());
    };
    let mut output = {
        let mut state = host.borrow_mut();
        std::mem::take(&mut state.physics_output)
    };
    output.clear();
    step.borrow_mut().step(sim_delta, &mut output);
    let result = apply_physics_output(lua, host, &output);
    host.borrow_mut().physics_output = output;
    result
}

/// Applies the writes, removals and touches of one physics step.
fn apply_physics_output(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    output: &crate::PhysicsStepOutput,
) -> Result<(), ScriptError> {
    for write in &output.writes {
        apply_physics_write(host, *write)?;
    }
    for referent in &output.removed {
        let instance = host.borrow().instance(*referent);
        if let Some(instance) = instance {
            instance.set_parent(None).map_err(ScriptError::Dom)?;
        }
    }
    crate::character_api::fire_emissions(lua, host, &output.blast_signals)?;
    for touch in &output.touches {
        if host.borrow().instance(touch.part).is_none() {
            continue;
        }
        let Some(other) = host.borrow().instance(touch.other) else {
            continue;
        };
        let name = match touch.kind {
            crate::TouchKind::Touched => "Touched",
            crate::TouchKind::TouchEnded => "TouchEnded",
        };
        let other = Value::UserData(crate::instance_api::instance_value(lua, host, &other)?);
        signal_api::fire_named(lua, host, touch.part, name, vec![other])?;
    }
    crate::character_api::fire_emissions(lua, host, &output.signals)?;
    Ok(())
}

/// Applies one pose or velocity write unless a script changed the property
/// after the step computed it.
fn apply_physics_write(
    host: &Rc<RefCell<HostState>>,
    write: crate::PhysicsWrite,
) -> Result<(), ScriptError> {
    let (part, property, previous, value) = match write {
        crate::PhysicsWrite::CFrame {
            part,
            previous,
            value,
        } => (
            part,
            "CFrame",
            Variant::CFrame(previous),
            Variant::CFrame(value),
        ),
        crate::PhysicsWrite::LinearVelocity {
            part,
            previous,
            value,
        } => (
            part,
            "AssemblyLinearVelocity",
            Variant::Vector3(previous),
            Variant::Vector3(value),
        ),
        crate::PhysicsWrite::AngularVelocity {
            part,
            previous,
            value,
        } => (
            part,
            "AssemblyAngularVelocity",
            Variant::Vector3(previous),
            Variant::Vector3(value),
        ),
    };
    let Some(instance) = host.borrow().instance(part) else {
        return Ok(());
    };
    let metadata = host.borrow().metadata.clone();
    let current = instance
        .get_property(property)
        .or_else(|| metadata.default_property(instance.class_name(), property))
        .unwrap_or_else(|| previous.clone());
    if current != previous {
        return Ok(());
    }
    instance
        .set_property(property, value)
        .map_err(ScriptError::Dom)?;
    Ok(())
}

/// The simulation time one frame advances: whole 1/240 s worldsteps, capped.
fn sim_delta(frame_delta: f64) -> f64 {
    if !frame_delta.is_finite() || frame_delta <= 0.0 {
        return 0.0;
    }
    let steps = (frame_delta * WORLDS_PER_SECOND).round();
    steps.min(MAX_WORLDSTEPS) / WORLDS_PER_SECOND
}

fn fire(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    run_service: Ref,
    name: &str,
    args: Vec<Value>,
) -> Result<(), ScriptError> {
    signal_api::fire_named(lua, host, run_service, name, args)
}

fn run_render_bindings(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    frame_delta: f64,
) -> Result<(), ScriptError> {
    let mut bindings: Vec<(String, i64, u64, mlua::Function, Option<Ref>)> = {
        let state = host.borrow();
        state
            .render_bindings
            .iter()
            .map(|binding| {
                (
                    binding.name.clone(),
                    binding.priority,
                    binding.seq,
                    binding.callback.clone(),
                    binding.script,
                )
            })
            .collect()
    };
    bindings.sort_by(|left, right| left.1.cmp(&right.1).then(left.2.cmp(&right.2)));
    for (_, _, _, callback, script) in bindings {
        let thread = host::create_function_thread(
            lua,
            host,
            vec![Value::Function(callback)],
            1,
            script,
            false,
            None,
            Vec::new(),
        )?;
        host::resume_thread(
            lua,
            host,
            thread,
            mlua::MultiValue::from_vec(vec![Value::Number(frame_delta)]),
            None,
        )?;
    }
    Ok(())
}

/// Installs `RunService` methods on the shared instance member table.
pub(crate) fn install_run_service(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
) -> Result<(), ScriptError> {
    let bind_host = Rc::clone(host);
    let bind = lua.create_function(
        move |lua, (this, name, priority, callback): (AnyUserData, String, Value, Value)| {
            let data = this
                .borrow::<InstanceData>()
                .map_err(|_| mlua::Error::RuntimeError("expected an Instance".to_owned()))?;
            let instance = data.instance.clone();
            let host = Rc::clone(&data.host);
            if instance.class_name() != "RunService" {
                return Err(mlua::Error::RuntimeError(
                    "BindToRenderStep is a RunService method".to_owned(),
                ));
            }
            if bind_host.borrow().kind != ScriptContextKind::Client {
                return Err(mlua::Error::RuntimeError(
                    "BindToRenderStep is only available on the client".to_owned(),
                ));
            }
            let priority = match priority {
                Value::Integer(value) => value,
                Value::Number(value) => value as i64,
                other => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "invalid argument #2 to 'BindToRenderStep' (number expected, got {})",
                        other.type_name()
                    )));
                }
            };
            let Value::Function(callback) = callback else {
                return Err(mlua::Error::RuntimeError(
                    "invalid argument #3 to 'BindToRenderStep' (function expected)".to_owned(),
                ));
            };
            let script = host.borrow().current_script();
            let seq = host.borrow_mut().next_seq();
            let mut state = host.borrow_mut();
            if let Some(existing) = state
                .render_bindings
                .iter_mut()
                .find(|binding| binding.name == name)
            {
                existing.priority = priority;
                existing.callback = callback;
                existing.script = script;
            } else {
                state.render_bindings.push(RenderBinding {
                    name,
                    priority,
                    seq,
                    callback,
                    script,
                });
            }
            let _ = lua;
            Ok(())
        },
    )?;
    let unbind_host = Rc::clone(host);
    let unbind = lua.create_function(move |_, (this, name): (AnyUserData, String)| {
        let data = this
            .borrow::<InstanceData>()
            .map_err(|_| mlua::Error::RuntimeError("expected an Instance".to_owned()))?;
        if data.instance.class_name() != "RunService" {
            return Err(mlua::Error::RuntimeError(
                "UnbindFromRenderStep is a RunService method".to_owned(),
            ));
        }
        let mut state = unbind_host.borrow_mut();
        state.render_bindings.retain(|binding| binding.name != name);
        Ok(())
    })?;
    let kind = host.borrow().kind;
    let is_server = lua.create_function(move |_, this: AnyUserData| {
        run_service_receiver(&this, "IsServer")?;
        Ok(kind == ScriptContextKind::Server)
    })?;
    let is_client = lua.create_function(move |_, this: AnyUserData| {
        run_service_receiver(&this, "IsClient")?;
        Ok(kind == ScriptContextKind::Client)
    })?;
    let is_studio = lua.create_function(move |_, this: AnyUserData| {
        run_service_receiver(&this, "IsStudio")?;
        Ok(kind == ScriptContextKind::Plugin)
    })?;
    let is_edit = lua.create_function(move |_, this: AnyUserData| {
        run_service_receiver(&this, "IsEdit")?;
        Ok(false)
    })?;
    let is_running = lua.create_function(move |_, this: AnyUserData| {
        run_service_receiver(&this, "IsRunning")?;
        Ok(true)
    })?;
    let is_run_mode = lua.create_function(move |_, this: AnyUserData| {
        run_service_receiver(&this, "IsRunMode")?;
        // `IsRunMode` reports Studio's *Run* mode only. A live client and a
        // Play-mode session are both running with a client/server pair, so
        // CoreScripts use `IsClient() and not IsRunMode()` to detect a real
        // client; returning true here made them skip every client-only mount.
        Ok(false)
    })?;
    // The server-authority prediction surface. This client enables no
    // prediction, so it never replays simulation steps and every instance
    // reports `PredictionStatus.None`; the fixed-step binding methods raise
    // because the fixed-simulation scheduler is not enabled.
    let is_resimulating = lua.create_function(|_, this: AnyUserData| {
        run_service_receiver(&this, "IsResimulating")?;
        Ok(false)
    })?;
    let get_prediction_status =
        lua.create_function(|lua, (this, context): (AnyUserData, Value)| {
            run_service_receiver(&this, "GetPredictionStatus")?;
            let data = this
                .borrow::<InstanceData>()
                .map_err(|_| mlua::Error::RuntimeError("expected an Instance".to_owned()))?;
            let host = Rc::clone(&data.host);
            drop(data);
            if !matches!(context, Value::UserData(_)) {
                return Err(mlua::Error::RuntimeError(
                    "invalid argument #1 to 'GetPredictionStatus' (Instance expected)".to_owned(),
                ));
            }
            Ok(Value::UserData(crate::enum_api::item_value(
                lua,
                &host,
                "PredictionStatus",
                "None",
            )?))
        })?;
    let set_prediction_mode =
        lua.create_function(|_, (this, context, mode): (AnyUserData, Value, Value)| {
            run_service_receiver(&this, "SetPredictionMode")?;
            let data = this
                .borrow::<InstanceData>()
                .map_err(|_| mlua::Error::RuntimeError("expected an Instance".to_owned()))?;
            let kind = data.host.borrow().kind;
            drop(data);
            if kind != ScriptContextKind::Client {
                return Err(mlua::Error::RuntimeError(
                    "SetPredictionMode can only be called on the client".to_owned(),
                ));
            }
            if !matches!(context, Value::UserData(_)) {
                return Err(mlua::Error::RuntimeError(
                    "invalid argument #1 to 'SetPredictionMode' (Instance expected)".to_owned(),
                ));
            }
            let mode = match mode {
                Value::UserData(userdata) if userdata.is::<crate::enum_api::EnumItemData>() => {
                    userdata
                        .borrow::<crate::enum_api::EnumItemData>()
                        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?
                        .value
                }
                Value::Integer(value) if (0..=2).contains(&value) => value as u32,
                Value::Number(value) if (0.0..=2.0).contains(&value) => value as u32,
                other => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "invalid argument #2 to 'SetPredictionMode' (PredictionMode expected, got {})",
                        other.type_name()
                    )));
                }
            };
            if mode == 1 {
                return Err(mlua::Error::RuntimeError(
                    "RunService:SetPredictionMode(PredictionMode.On) requires server-authority \
                     prediction, which this client does not implement"
                        .to_owned(),
                ));
            }
            // `Automatic` and `Off` describe the client's existing behaviour:
            // no prediction is applied.
            Ok(())
        })?;
    let mut fixed_bindings = Vec::new();
    for name in [
        "BindToAnimation",
        "BindToAnimationParallel",
        "BindToSimulation",
        "BindToSimulationParallel",
    ] {
        let message = format!(
            "RunService:{name} requires the fixed-simulation scheduler, which this client does \
             not enable"
        );
        fixed_bindings.push((
            name,
            lua.create_function(move |_, _: MultiValue| {
                Err::<(), _>(mlua::Error::RuntimeError(message.clone()))
            })?,
        ));
    }
    let mut state = host.borrow_mut();
    for (name, function) in [
        ("BindToRenderStep", bind),
        ("UnbindFromRenderStep", unbind),
        ("IsServer", is_server),
        ("IsClient", is_client),
        ("IsStudio", is_studio),
        ("IsEdit", is_edit),
        ("IsRunning", is_running),
        ("IsRunMode", is_run_mode),
        ("IsResimulating", is_resimulating),
        ("GetPredictionStatus", get_prediction_status),
        ("SetPredictionMode", set_prediction_mode),
    ] {
        state.functions.instance_methods.insert(name, function);
    }
    for (name, function) in fixed_bindings {
        state.functions.instance_methods.insert(name, function);
    }
    Ok(())
}

/// Requires a `RunService` receiver for a context-query method.
fn run_service_receiver(this: &AnyUserData, member: &str) -> mlua::Result<()> {
    let data = this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError(format!("{member} is a RunService method")))?;
    if data.instance.class_name() != "RunService" {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} is a RunService method"
        )));
    }
    Ok(())
}
