//! Global environment construction: libraries, output functions and the Lua
//! prelude that binds yield requests to host functions.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{Function, Lua, MultiValue, Table, Value};

use crate::enum_api;
use crate::error::{OutputKind, OutputRecord, ScriptError};
use crate::host::{HostState, yield_marker};
use crate::instance_api::{self, HostHandle};
use crate::{require, signal_api, task};

/// The Lua chunk that wraps a thread body and captures uncaught errors.
const HELPER_SOURCE: &str = r#"
return function(f, ...)
    local results = table.pack(xpcall(f, function(e)
        return e, debug.traceback(tostring(e))
    end, ...))
    if results[1] then
        return true, table.unpack(results, 2, results.n)
    end
    return false, results[2], results[3]
end
"#;

/// Lua-side wrappers for every yielding host API.
const PRELUDE_SOURCE: &str = r#"
local marker, require_begin, signal_wait_begin, sync_begin, desync_begin, invoke_server_begin, invoke_client_begin, wait_for_child_begin = ...

local function request(kind, ...)
    return coroutine.yield(marker, kind, ...)
end

local function check_duration(name, value)
    if value == nil then
        return 0
    end
    if type(value) ~= "number" then
        error("invalid argument #1 to '" .. name .. "' (number expected, got " .. type(value) .. ")", 2)
    end
    if value ~= value then
        error("invalid argument #1 to '" .. name .. "' (number expected, got nan)", 2)
    end
    return value
end

function task.wait(duration)
    return request("wait", check_duration("wait", duration))
end

function task.synchronize()
    if sync_begin() then
        request("phase", "sync")
    end
end

function task.desynchronize()
    if desync_begin() then
        request("phase", "desync")
    end
end

function wait(duration)
    return request("legacy_wait", check_duration("wait", duration))
end

local function signal_wait(self)
    signal_wait_begin(self)
    return request("signal_wait")
end

local function make_require(script)
    return function(target)
        local kind, value = require_begin(script, target)
        if kind == "value" then
            return value
        end
        if kind == "error" then
            error(value, 0)
        end
        return request("require", value)
    end
end

local function invoke_server(self, ...)
    return request("remote_call", invoke_server_begin(self, ...))
end

local function invoke_client(self, ...)
    return request("remote_call", invoke_client_begin(self, ...))
end

local function wait_for_child(self, name, timeout)
    local kind, value = wait_for_child_begin(self, name, timeout, false)
    if kind == "found" then
        return value
    end
    if kind == "timeout" then
        return nil
    end
    return request("wait_for_child")
end

local function wait_for_descendant(self, name, timeout)
    local kind, value = wait_for_child_begin(self, name, timeout, true)
    if kind == "found" then
        return value
    end
    if kind == "timeout" then
        return nil
    end
    return request("wait_for_child")
end

local function content_wait()
    return request("content_wait")
end

local function service_wait()
    return request("service_wait")
end

return {
    signal_wait = signal_wait,
    wait_for_child = wait_for_child,
    wait_for_descendant = wait_for_descendant,
    make_require = make_require,
    invoke_server = invoke_server,
    invoke_client = invoke_client,
    content_wait = content_wait,
    service_wait = service_wait,
}
"#;

/// Installs every global, library member and host helper.
pub(crate) fn install(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    lua.set_app_data(HostHandle(Rc::clone(host)));
    crate::datatypes::register(lua)?;
    let helper: Function = lua.load(HELPER_SOURCE).eval()?;
    let empty: Function = lua.load("return function() end").eval()?;
    {
        let mut state = host.borrow_mut();
        state.functions.helper = Some(helper);
        state.functions.empty = Some(empty);
    }

    enum_api::install(lua, host)?;
    instance_api::install(lua, host)?;
    crate::world_api::install(lua, host)?;
    crate::terrain_api::install(lua, host)?;
    crate::anim_api::install(lua, host)?;
    crate::character_api::install(lua, host)?;
    signal_api::install(lua, host)?;
    crate::input::install(lua, host)?;
    let (invoke_server_begin, invoke_client_begin) = crate::net::install(lua, host)?;

    let task_table = lua.create_table()?;
    task::install(lua, host, &task_table)?;
    {
        let mut state = host.borrow_mut();
        state.task_table = Some(task_table.clone());
    }
    let globals = lua.globals();
    globals.set("task", task_table)?;

    let (game, workspace) = {
        let state = host.borrow();
        (state.data_model.clone(), state.workspace.clone())
    };
    let game_value = instance_api::instance_value(lua, host, &game)?;
    globals.set("game", Value::UserData(game_value.clone()))?;
    if let Some(workspace) = workspace {
        let workspace_value = instance_api::instance_value(lua, host, &workspace)?;
        globals.set("workspace", Value::UserData(workspace_value))?;
    }
    let enum_root = enum_api::root_value(lua, host)?;
    globals.set("Enum", Value::UserData(enum_root))?;

    let instance_table = lua.create_table()?;
    {
        let state = host.borrow();
        instance_table.set(
            "new",
            state
                .functions
                .instance_new
                .clone()
                .ok_or_else(|| ScriptError::Lua("Instance.new is missing".to_owned()))?,
        )?;
        instance_table.set(
            "fromExisting",
            state
                .functions
                .instance_from_existing
                .clone()
                .ok_or_else(|| ScriptError::Lua("Instance.fromExisting is missing".to_owned()))?,
        )?;
    }
    globals.set("Instance", instance_table)?;

    let print = make_output(lua, host, OutputKind::Print)?;
    let warn = make_output(lua, host, OutputKind::Warn)?;
    globals.set("print", print)?;
    globals.set("warn", warn)?;

    let g_table = lua.create_table()?;
    let shared = lua.create_table()?;
    globals.set("_G", g_table)?;
    globals.set("shared", shared)?;

    let tick_host = Rc::clone(host);
    let tick = lua.create_function(move |_, ()| Ok(tick_host.borrow().time))?;
    let time_host = Rc::clone(host);
    let time = lua.create_function(move |_, ()| Ok(time_host.borrow().time))?;
    globals.set("tick", tick)?;
    globals.set("time", time)?;
    let os: Table = globals.get("os")?;
    let clock_host = Rc::clone(host);
    let clock = lua.create_function(move |_, ()| Ok(clock_host.borrow().time))?;
    os.set("clock", clock)?;

    let require_begin = require::install(lua, host)?;
    let wait_begin = host
        .borrow()
        .functions
        .signal_wait_begin
        .clone()
        .ok_or_else(|| ScriptError::Lua("signal wait begin is missing".to_owned()))?;
    let wait_for_child_begin = host
        .borrow()
        .functions
        .wait_for_child_begin
        .clone()
        .ok_or_else(|| ScriptError::Lua("child wait begin is missing".to_owned()))?;
    let (sync_begin, desync_begin) = task::install_phase_checks(lua, host)?;
    let prelude: Table = lua.load(PRELUDE_SOURCE).call((
        yield_marker(),
        require_begin,
        wait_begin,
        sync_begin,
        desync_begin,
        invoke_server_begin,
        invoke_client_begin,
        wait_for_child_begin,
    ))?;
    let signal_wait: Function = prelude.get("signal_wait")?;
    let wait_for_child: Function = prelude.get("wait_for_child")?;
    let wait_for_descendant: Function = prelude.get("wait_for_descendant")?;
    let require_factory: Function = prelude.get("make_require")?;
    let invoke_server: Function = prelude.get("invoke_server")?;
    let invoke_client: Function = prelude.get("invoke_client")?;
    let content_wait: Function = prelude.get("content_wait")?;
    let service_wait: Function = prelude.get("service_wait")?;
    {
        let mut state = host.borrow_mut();
        state.functions.content_wait = Some(content_wait);
        state.functions.service_wait = Some(service_wait);
        state
            .functions
            .instance_methods
            .insert("WaitForChild", wait_for_child);
        state
            .functions
            .instance_methods
            .insert("WaitForDescendant", wait_for_descendant);
        state.signal_wait_method = Some(signal_wait.clone());
        state.functions.signal_methods.insert("Wait", signal_wait);
        state.functions.require_factory = Some(require_factory);
        state
            .functions
            .net_methods
            .insert("InvokeServer", invoke_server);
        state
            .functions
            .net_methods
            .insert("InvokeClient", invoke_client);
    }

    crate::content::install(lua, host)?;
    crate::services_api::install(lua, host)?;
    legacy_globals(lua, host)?;

    let _ = lua.sandbox(true);
    Ok(())
}

/// Installs the deprecated `spawn` and `delay` globals.
fn legacy_globals(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let spawn_host = Rc::clone(host);
    let spawn = lua.create_function(move |lua, target: Value| {
        let Value::Function(function) = target else {
            return Err(mlua::Error::RuntimeError(
                "invalid argument #1 to 'spawn' (function expected)".to_owned(),
            ));
        };
        let script = spawn_host.borrow().current_script();
        let id = crate::host::create_function_thread(
            lua,
            &spawn_host,
            vec![Value::Function(function)],
            0,
            script,
            false,
            None,
            Vec::new(),
        )?;
        let (now, seq) = {
            let mut state = spawn_host.borrow_mut();
            let now = state.time;
            let seq = state.next_seq();
            (now, seq)
        };
        spawn_host
            .borrow_mut()
            .legacy_timers
            .push(crate::host::Timer {
                due: now + 0.029,
                seq,
                thread: id,
                start: now,
                kind: crate::host::TimerKind::LegacySpawn,
                args: Vec::new(),
            });
        Ok(Value::Thread(crate::host::thread_value(&spawn_host, id)?))
    })?;
    let delay_host = Rc::clone(host);
    let delay = lua.create_function(move |lua, args: MultiValue| {
        let mut args = args.into_iter();
        let duration = args.next().unwrap_or(Value::Nil);
        let target = args.next().unwrap_or(Value::Nil);
        let duration = match duration {
            Value::Integer(value) => value as f64,
            Value::Number(value) => value,
            _ => {
                return Err(mlua::Error::RuntimeError(
                    "invalid argument #1 to 'delay' (number expected)".to_owned(),
                ));
            }
        };
        let Value::Function(function) = target else {
            return Err(mlua::Error::RuntimeError(
                "invalid argument #2 to 'delay' (function expected)".to_owned(),
            ));
        };
        let script = delay_host.borrow().current_script();
        let id = crate::host::create_function_thread(
            lua,
            &delay_host,
            vec![Value::Function(function)],
            0,
            script,
            false,
            None,
            Vec::new(),
        )?;
        let (now, seq) = {
            let mut state = delay_host.borrow_mut();
            let now = state.time;
            let seq = state.next_seq();
            (now, seq)
        };
        delay_host
            .borrow_mut()
            .legacy_timers
            .push(crate::host::Timer {
                due: now + duration.max(0.029),
                seq,
                thread: id,
                start: now,
                kind: crate::host::TimerKind::LegacyDelay,
                args: Vec::new(),
            });
        Ok(Value::Thread(crate::host::thread_value(&delay_host, id)?))
    })?;
    let globals = lua.globals();
    globals.set("spawn", spawn)?;
    globals.set("delay", delay)?;
    Ok(())
}

fn make_output(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    kind: OutputKind,
) -> Result<Function, ScriptError> {
    let host = Rc::clone(host);
    Ok(lua.create_function(move |_, args: MultiValue| {
        let mut parts = Vec::new();
        for value in args {
            parts.push(value.to_string()?);
        }
        host.borrow_mut().output.push(OutputRecord {
            kind,
            text: parts.join(" "),
        });
        Ok(())
    })?)
}

/// Creates the per-chunk environment table for `owner`.
pub(crate) fn chunk_environment(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    owner: &rbx_dom::Instance,
) -> Result<Table, ScriptError> {
    let globals = lua.globals();
    let metatable = lua.create_table()?;
    metatable.set("__index", globals)?;
    let environment = lua.create_table()?;
    environment.set_metatable(Some(metatable))?;
    let owner_value = instance_api::instance_value(lua, host, owner)?;
    environment.set("script", Value::UserData(owner_value.clone()))?;
    let factory = host
        .borrow()
        .functions
        .require_factory
        .clone()
        .ok_or_else(|| ScriptError::Lua("require factory is missing".to_owned()))?;
    let require: Function = factory.call(Value::UserData(owner_value))?;
    environment.set("require", require)?;
    Ok(environment)
}
