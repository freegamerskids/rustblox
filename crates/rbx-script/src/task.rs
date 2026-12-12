//! The `task` library and the legacy scheduling globals.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{Lua, Table, Thread, Value};

use crate::error::ScriptError;
use crate::host::{
    self, DeferredJob, HostState, Timer, TimerKind, next_depth, push_deferred, tasks,
};
use crate::signal_api;

/// Installs the Rust-backed `task` members into `table`.
pub(crate) fn install(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    table: &Table,
) -> Result<(), ScriptError> {
    let spawn_host = Rc::clone(host);
    let spawn = lua.create_function(move |lua, args: mlua::MultiValue| {
        let mut args = args.into_iter();
        let target = args.next().unwrap_or(Value::Nil);
        let rest: Vec<Value> = args.collect();
        let thread = tasks::spawn(lua, &spawn_host, target, rest)?;
        Ok(Value::Thread(thread))
    })?;

    let defer_host = Rc::clone(host);
    let defer = lua.create_function(move |lua, args: mlua::MultiValue| {
        let mut args = args.into_iter();
        let target = args.next().unwrap_or(Value::Nil);
        let rest: Vec<Value> = args.collect();
        let depth = {
            let state = defer_host.borrow();
            next_depth(&state)?
        };
        let script = defer_host.borrow().current_script();
        let thread = tasks::schedule(lua, &defer_host, target, depth, script)?;
        push_deferred(&defer_host, DeferredJob::RunThread { thread, args: rest });
        let value = host::thread_value(&defer_host, thread)?;
        Ok(Value::Thread(value))
    })?;

    let delay_host = Rc::clone(host);
    let delay = lua.create_function(move |lua, args: mlua::MultiValue| {
        let mut args = args.into_iter();
        let duration = args.next().unwrap_or(Value::Nil);
        let target = args.next().unwrap_or(Value::Nil);
        let rest: Vec<Value> = args.collect();
        let duration = duration_number(&duration, "delay")?;
        // A timer starts a fresh scheduler slice; its function runs at the
        // caller's generation depth rather than a new nested one. Only
        // deferred work and signal dispatches deepen the re-entrancy chain.
        let depth = {
            let state = delay_host.borrow();
            state.current_depth()
        };
        let script = delay_host.borrow().current_script();
        let thread = tasks::schedule(lua, &delay_host, target, depth, script)?;
        let (now, seq) = {
            let mut state = delay_host.borrow_mut();
            let now = state.time;
            let seq = state.next_seq();
            (now, seq)
        };
        let timer = Timer {
            due: now + duration.max(0.0),
            seq,
            thread,
            start: now,
            kind: TimerKind::TaskDelay,
            args: rest,
        };
        delay_host.borrow_mut().timers.push(timer);
        let value = host::thread_value(&delay_host, thread)?;
        Ok(Value::Thread(value))
    })?;

    let cancel_host = Rc::clone(host);
    let cancel = lua.create_function(move |lua, target: Value| {
        let Value::Thread(thread) = target else {
            return Err(mlua::Error::RuntimeError(
                "invalid argument #1 to 'cancel' (thread expected)".to_owned(),
            ));
        };
        cancel_thread(lua, &cancel_host, &thread)?;
        Ok(())
    })?;

    table.set("spawn", spawn)?;
    table.set("defer", defer)?;
    table.set("delay", delay)?;
    table.set("cancel", cancel)?;
    Ok(())
}

/// The Rust-facing phase checks used by the Lua prelude.
pub(crate) fn install_phase_checks(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
) -> Result<(mlua::Function, mlua::Function), ScriptError> {
    let sync_host = Rc::clone(host);
    let synchronize = lua.create_function(move |_, ()| {
        if !signal_api::actor_script(&sync_host) {
            return Err(mlua::Error::RuntimeError(
                "the script must descend from an Actor for this operation".to_owned(),
            ));
        }
        let state = sync_host.borrow();
        let parallel = state
            .active
            .last()
            .and_then(|id| state.threads.get(id))
            .is_some_and(|thread| thread.parallel);
        Ok(parallel)
    })?;
    let desync_host = Rc::clone(host);
    let desynchronize = lua.create_function(move |_, ()| {
        if !signal_api::actor_script(&desync_host) {
            return Err(mlua::Error::RuntimeError(
                "the script must descend from an Actor for this operation".to_owned(),
            ));
        }
        let state = desync_host.borrow();
        let parallel = state
            .active
            .last()
            .and_then(|id| state.threads.get(id))
            .is_some_and(|thread| thread.parallel);
        Ok(!parallel)
    })?;
    Ok((synchronize, desynchronize))
}

fn duration_number(value: &Value, member: &str) -> mlua::Result<f64> {
    match value {
        Value::Integer(value) => Ok(*value as f64),
        Value::Number(value) if value.is_nan() => Err(mlua::Error::RuntimeError(format!(
            "invalid argument #1 to '{member}' (number expected, got nan)"
        ))),
        Value::Number(value) => Ok(*value),
        other => Err(mlua::Error::RuntimeError(format!(
            "invalid argument #1 to '{member}' (number expected, got {})",
            other.type_name()
        ))),
    }
}

fn cancel_thread(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    thread: &Thread,
) -> Result<(), ScriptError> {
    let known = {
        let state = host.borrow();
        host::thread_id(&state, thread)
    };
    let Some(id) = known else {
        let status = thread.status();
        if status == mlua::thread::ThreadStatus::Finished {
            return Ok(());
        }
        if status != mlua::thread::ThreadStatus::Resumable {
            return Err(ScriptError::InvalidThreadState(
                "cannot cancel a thread that is not suspended",
            ));
        }
        let empty = host
            .borrow()
            .functions
            .empty
            .clone()
            .ok_or_else(|| ScriptError::Lua("host functions are not installed".to_owned()))?;
        thread.reset(empty)?;
        let _: mlua::MultiValue = thread.resume(())?;
        return Ok(());
    };
    {
        let state = host.borrow();
        let record = state
            .threads
            .get(&id)
            .ok_or(ScriptError::InvalidThreadState("unknown thread"))?;
        if record.finished || record.cancelled {
            // Cancelling a thread that has already finished or was already
            // cancelled is a no-op: the engine's own cleanup paths cancel a
            // saved thread unconditionally.
            return Ok(());
        }
        if state.active.contains(&id) {
            return Err(ScriptError::InvalidThreadState(
                "cannot cancel a running thread",
            ));
        }
    }
    host::kill_thread(lua, host, id)
}
