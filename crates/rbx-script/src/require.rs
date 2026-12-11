//! `require`: module resolution, execution, caching and cycles.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, MultiValue, Value};
use rbx_dom::Instance;
use rbx_variant::Ref;

use crate::error::ScriptError;
use crate::globals;
use crate::host::{
    self, HostState, ModulePhase, create_function_thread, resume_thread, resume_thread_with_origin,
};
use crate::instance_api::InstanceData;

/// Installs `require`'s Rust half and returns the function the Lua wrapper
/// calls.
pub(crate) fn install(lua: &Lua, _host: &Rc<RefCell<HostState>>) -> Result<Function, ScriptError> {
    Ok(
        lua.create_function(move |lua, (script, target): (AnyUserData, Value)| {
            let (instance, host) = instance_self(&script)?;
            let parallel = {
                let state = host.borrow();
                state
                    .active
                    .last()
                    .and_then(|id| state.threads.get(id))
                    .is_some_and(|thread| thread.parallel)
            };
            if parallel {
                return Ok(MultiValue::from_vec(vec![
                    Value::String(lua.create_string("error")?),
                    Value::String(lua.create_string("require is not allowed in a parallel phase")?),
                ]));
            }
            let outcome = resolve_target(lua, &host, &instance, &target)
                .and_then(|module| require_module(lua, &host, &module));
            match outcome {
                Ok(values) => Ok(values),
                Err(error) => Ok(MultiValue::from_vec(vec![
                    Value::String(lua.create_string("error")?),
                    Value::String(lua.create_string(error.to_string())?),
                ])),
            }
        })?,
    )
}

fn instance_self(this: &AnyUserData) -> mlua::Result<(Instance, Rc<RefCell<HostState>>)> {
    let data = this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError("expected an Instance".to_owned()))?;
    Ok((data.instance.clone(), Rc::clone(&data.host)))
}

fn is_module(host: &HostState, module: &Instance) -> bool {
    let class = module.class_name();
    host.metadata.inherits(&class, "ModuleScript") || class == "ModuleScript"
}

fn resolve_target(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    script: &Instance,
    target: &Value,
) -> Result<Instance, ScriptError> {
    match target {
        Value::UserData(userdata) if userdata.is::<InstanceData>() => {
            let module = userdata.borrow::<InstanceData>()?.instance.clone();
            let known = {
                let state = host.borrow();
                is_module(&state, &module)
            };
            if !known {
                if std::env::var_os("RUSTBLOX_DEBUG_REQUIRE").is_some() {
                    eprintln!("[require] {} is not a module", module.get_full_name());
                }
                return Err(ScriptError::NotAModule);
            }
            Ok(module)
        }
        Value::String(path) => {
            let path = path
                .to_str()
                .map_err(|error| ScriptError::Lua(error.to_string()))?;
            resolve_path(lua, host, script, &path)
        }
        Value::Integer(_) | Value::Number(_) => Err(ScriptError::UnsupportedValue(
            "asset-backed require is not supported".to_owned(),
        )),
        _ => Err(ScriptError::NotAModule),
    }
}

fn resolve_path(
    _lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    script: &Instance,
    path: &str,
) -> Result<Instance, ScriptError> {
    let mut base;
    let rest;
    if let Some(tail) = path.strip_prefix("@game/") {
        base = host.borrow().data_model.clone();
        rest = tail;
    } else if let Some(tail) = path.strip_prefix("@self/") {
        base = script.clone();
        rest = tail;
    } else if let Some(tail) = path.strip_prefix("./") {
        base = script
            .parent()
            .ok_or_else(|| ScriptError::InvalidRequirePath(path.to_owned()))?;
        rest = tail;
    } else if path.starts_with("../") {
        let mut current = script
            .parent()
            .ok_or_else(|| ScriptError::InvalidRequirePath(path.to_owned()))?;
        let mut tail = path;
        while let Some(next) = tail.strip_prefix("../") {
            current = current
                .parent()
                .ok_or_else(|| ScriptError::InvalidRequirePath(path.to_owned()))?;
            tail = next;
        }
        base = current;
        rest = tail;
    } else {
        return Err(ScriptError::InvalidRequirePath(path.to_owned()));
    }
    if rest.is_empty() {
        return Err(ScriptError::InvalidRequirePath(path.to_owned()));
    }
    for component in rest.split('/') {
        if component.is_empty() {
            return Err(ScriptError::InvalidRequirePath(path.to_owned()));
        }
        base = match component {
            "." => base,
            ".." => base
                .parent()
                .ok_or_else(|| ScriptError::InvalidRequirePath(path.to_owned()))?,
            name => base
                .find_first_child(name, false)
                .ok_or_else(|| ScriptError::InvalidRequirePath(path.to_owned()))?,
        };
    }
    let known = {
        let state = host.borrow();
        is_module(&state, &base)
    };
    if !known {
        return Err(ScriptError::NotAModule);
    }
    Ok(base)
}

fn require_module(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    module: &Instance,
) -> Result<MultiValue, ScriptError> {
    let referent = module.referent();
    if host.borrow().destroyed.contains(&referent) {
        return Err(ScriptError::NotAModule);
    }
    let action = {
        let state = host.borrow();
        match state.modules.get(&referent) {
            Some(ModulePhase::Loaded(value)) => Action::Loaded(value.clone()),
            Some(ModulePhase::Running { waiters, .. }) => {
                let current = state.current_thread();
                let stack = current
                    .and_then(|id| state.threads.get(&id))
                    .map_or_else(Vec::new, |thread| thread.require_stack.clone());
                let _ = waiters;
                if stack.contains(&referent) {
                    Action::Cycle
                } else {
                    Action::Wait
                }
            }
            Some(ModulePhase::Failed { .. }) | None => Action::Start,
        }
    };
    match action {
        Action::Loaded(value) => Ok(value_result(lua, &value)),
        Action::Cycle => Err(ScriptError::RecursiveRequire),
        Action::Wait => {
            let current = host.borrow().current_thread();
            if let Some(current) = current
                && let Some(ModulePhase::Running { waiters, .. }) =
                    host.borrow_mut().modules.get_mut(&referent)
            {
                waiters.push(current);
            }
            Ok(wait_result(lua, referent))
        }
        Action::Start => start_module(lua, host, module, referent),
    }
}

enum Action {
    Loaded(Value),
    Wait,
    Cycle,
    Start,
}

fn value_result(lua: &Lua, value: &Value) -> MultiValue {
    let kind = lua
        .create_string("value")
        .map(Value::String)
        .unwrap_or(Value::Nil);
    MultiValue::from_vec(vec![kind, value.clone()])
}

fn wait_result(lua: &Lua, referent: Ref) -> MultiValue {
    let kind = lua
        .create_string("wait")
        .map(Value::String)
        .unwrap_or(Value::Nil);
    MultiValue::from_vec(vec![kind, Value::Integer(referent.get() as i64)])
}

fn start_module(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    module: &Instance,
    referent: Ref,
) -> Result<MultiValue, ScriptError> {
    let source = host.borrow().source_for(module);
    let full_name = module.get_full_name();
    let environment = globals::chunk_environment(lua, host, module)?;
    let function = match source
        .load(lua)
        .set_name(&full_name)
        .set_environment(environment)
        .into_function()
    {
        Ok(function) => function,
        Err(error) => {
            host::report_compile_error(lua, host, referent, error.to_string());
            let message = Value::String(lua.create_string(error.to_string())?);
            host.borrow_mut().modules.insert(
                referent,
                ModulePhase::Failed {
                    error: message.clone(),
                    origin: referent,
                },
            );
            return Ok(MultiValue::from_vec(vec![
                Value::String(lua.create_string("error")?),
                message,
            ]));
        }
    };
    let (depth, stack, caller_core) = {
        let state = host.borrow();
        let depth = state.current_depth();
        let stack = state
            .current_thread()
            .and_then(|id| state.threads.get(&id))
            .map_or_else(Vec::new, |thread| thread.require_stack.clone());
        let caller_core = state
            .current_thread()
            .and_then(|id| state.threads.get(&id))
            .is_some_and(|thread| thread.core);
        (depth, stack, caller_core)
    };
    if caller_core {
        host.borrow_mut().script_core.insert(referent);
    }
    let mut require_stack = stack;
    require_stack.push(referent);
    let thread = create_function_thread(
        lua,
        host,
        vec![Value::Function(function)],
        depth,
        Some(referent),
        false,
        Some(referent),
        require_stack,
    )?;
    {
        let mut state = host.borrow_mut();
        state.modules.insert(
            referent,
            ModulePhase::Running {
                thread,
                waiters: Vec::new(),
            },
        );
    }
    resume_thread(lua, host, thread, MultiValue::new(), None)?;
    let phase = {
        let state = host.borrow();
        match state.modules.get(&referent) {
            Some(ModulePhase::Loaded(value)) => Some(Ok(value.clone())),
            Some(ModulePhase::Failed { error, origin }) => Some(Err((error.clone(), *origin))),
            _ => None,
        }
    };
    match phase {
        Some(Ok(value)) => Ok(value_result(lua, &value)),
        Some(Err((error, origin))) => {
            let current = host.borrow().current_thread();
            if let Some(current) = current
                && let Some(record) = host.borrow_mut().threads.get_mut(&current)
            {
                record.pending_error_origin = Some(origin);
            }
            Ok(MultiValue::from_vec(vec![
                Value::String(lua.create_string("error")?),
                error,
            ]))
        }
        None => {
            let current = host.borrow().current_thread();
            if let Some(current) = current
                && let Some(ModulePhase::Running { waiters, .. }) =
                    host.borrow_mut().modules.get_mut(&referent)
            {
                waiters.push(current);
            }
            Ok(wait_result(lua, referent))
        }
    }
}

/// Completes a running module and resumes its waiters in require order.
///
/// `origin` identifies the module instance whose execution produced the
/// failure when it crossed a nested `require`; when it is `None` the failure
/// belongs to `referent` itself.
pub(crate) fn finish_module(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    referent: Ref,
    outcome: Result<Vec<Value>, (Value, String)>,
    origin: Option<Ref>,
) -> Result<(), ScriptError> {
    let phase = host.borrow_mut().modules.remove(&referent);
    let Some(ModulePhase::Running { waiters, .. }) = phase else {
        return Ok(());
    };
    let outcome = match outcome {
        Ok(values) if values.len() == 1 => Ok(values.into_iter().next().expect("length checked")),
        Ok(_) => Err(Value::String(
            lua.create_string("Module code did not return exactly one value")?,
        )),
        Err((value, _)) => Err(match value {
            Value::String(_) => value,
            other => Value::String(lua.create_string(other.to_string()?)?),
        }),
    };
    if std::env::var_os("RUSTBLOX_DEBUG_REQUIRE").is_some()
        && matches!(outcome, Ok(ref value) if matches!(value, Value::Nil))
        && let Some(instance) = host.borrow().instance(referent)
    {
        eprintln!("[require] {} returned nil", instance.get_full_name());
    }
    match outcome {
        Ok(value) => {
            host.borrow_mut()
                .modules
                .insert(referent, ModulePhase::Loaded(value.clone()));
            for waiter in waiters {
                resume_thread(
                    lua,
                    host,
                    waiter,
                    MultiValue::from_vec(vec![value.clone()]),
                    None,
                )?;
            }
        }
        Err(error) => {
            let origin = origin.unwrap_or(referent);
            host.borrow_mut().modules.insert(
                referent,
                ModulePhase::Failed {
                    error: error.clone(),
                    origin,
                },
            );
            for waiter in waiters {
                resume_thread_with_origin(
                    lua,
                    host,
                    waiter,
                    MultiValue::new(),
                    Some(error.clone()),
                    Some(origin),
                )?;
            }
        }
    }
    Ok(())
}

/// Handles destruction of a `ModuleScript`.
pub(crate) fn destroy_module(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    referent: Ref,
) -> Result<(), ScriptError> {
    let running = {
        let mut state = host.borrow_mut();
        match state.modules.get_mut(&referent) {
            Some(ModulePhase::Running { thread, waiters }) => {
                let thread = *thread;
                let waiters = std::mem::take(waiters);
                Some((thread, waiters))
            }
            _ => None,
        }
    };
    let Some((thread, waiters)) = running else {
        return Ok(());
    };
    host::kill_thread(lua, host, thread)?;
    let message = Value::String(lua.create_string("ModuleScript was destroyed")?);
    host.borrow_mut().modules.insert(
        referent,
        ModulePhase::Failed {
            error: message.clone(),
            origin: referent,
        },
    );
    for waiter in waiters {
        resume_thread_with_origin(
            lua,
            host,
            waiter,
            MultiValue::new(),
            Some(message.clone()),
            Some(referent),
        )?;
    }
    Ok(())
}
