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
    local function describe(e)
        local ok, text = pcall(tostring, e)
        return ok and text or "<error object>"
    end
    local function handler(e)
        local ok, trace = pcall(debug.traceback, describe(e))
        return e, ok and trace or describe(e)
    end
    local results = table.pack(xpcall(f, handler, ...))
    if results[1] then
        return true, table.unpack(results, 2, results.n)
    end
    return false, results[2], results[3]
end
"#;

/// Lua-side wrappers for every yielding host API.
const PRELUDE_SOURCE: &str = r#"
local marker, require_begin, signal_wait_begin, sync_begin, desync_begin, invoke_server_begin, invoke_client_begin, wait_for_child_begin, is_host_thread = ...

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
    if not is_host_thread() then
        -- A script-created coroutine cannot park through the host scheduler;
        -- suspend it instead of erroring or spinning.
        coroutine.yield()
        return
    end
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
    crate::spatial_api::install(lua, host)?;
    crate::terrain_api::install(lua, host)?;
    crate::anim_api::install(lua, host)?;
    crate::character_api::install(lua, host)?;
    crate::humanoid_api::install(lua, host)?;
    crate::tool_api::install(lua, host)?;
    crate::textchat::install(lua, host)?;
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
        globals.set("workspace", Value::UserData(workspace_value.clone()))?;
        // Some generated application modules reference the service by its
        // class capitalization; keep the alias available.
        globals.set("Workspace", Value::UserData(workspace_value))?;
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

    install_debug_extras(lua)?;

    let print = make_output(lua, host, OutputKind::Print)?;
    let warn = make_output(lua, host, OutputKind::Warn)?;
    globals.set("print", print)?;
    globals.set("warn", warn)?;

    let g_table = lua.create_table()?;
    let shared = lua.create_table()?;
    globals.set("_G", g_table)?;
    globals.set("shared", shared)?;

    let tick_host = Rc::clone(host);
    let tick =
        lua.create_function(move |_, ()| Ok(SIMULATED_EPOCH_SECONDS + tick_host.borrow().time))?;
    let time_host = Rc::clone(host);
    let time = lua.create_function(move |_, ()| Ok(time_host.borrow().time))?;
    globals.set("tick", tick)?;
    globals.set("time", time)?;
    install_clock_globals(lua, host)?;
    install_global_extras(lua, host)?;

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
    let is_host_thread = {
        let thread_host = Rc::clone(host);
        lua.create_function(move |lua, ()| {
            let thread = lua.current_thread();
            let state = thread_host.borrow();
            Ok(crate::host::thread_id(&state, &thread).is_some())
        })?
    };
    let prelude: Table = lua.load(PRELUDE_SOURCE).call((
        yield_marker(),
        require_begin,
        wait_begin,
        sync_begin,
        desync_begin,
        invoke_server_begin,
        invoke_client_begin,
        wait_for_child_begin,
        is_host_thread,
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
    crate::pathfinding_api::install(lua, host)?;
    legacy_globals(lua, host)?;
    // Roblox's Luau adds `utf8.nfcnormalize`; the linked stdlib does not.
    let utf8: Table = globals.get("utf8")?;
    utf8.set(
        "nfcnormalize",
        lua.create_function(|lua, text: mlua::LuaString| {
            let text = text.to_str().map_err(|_| {
                mlua::Error::RuntimeError("invalid UTF-8 code point in string".to_owned())
            })?;
            let normalized: String =
                unicode_normalization::UnicodeNormalization::nfc(text.chars()).collect();
            Ok(lua.create_string(normalized))
        })?,
    )?;

    // Host errors surface as structured error objects; legacy callers pass
    // them straight to debug.traceback, which expects text.
    lua.load(
        r#"
local raw = debug.traceback
debug.traceback = function(message, level)
    if type(message) ~= "string" then
        message = tostring(message)
    end
    return raw(message, level)
end
"#,
    )
    .exec()?;
    // The official client's core chunks write globals: the LuaApp bootstrap
    // stores its build path in `_` and the LuauForge loader installs a shared
    // `_G`. Luau's C sandbox makes the *global* table read-only, which rejects
    // that first assignment before any script line runs. Roblox gives each
    // script its own environment table (installed per chunk below) and keeps
    // `_G` writable, so the host does not use the C sandbox.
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

/// The Unix time that simulated second zero corresponds to.
///
/// The host never reads a wall clock. `os.time` and `os.date` are defined
/// against this fixed epoch plus the simulated clock so a test run is
/// reproducible. The value is 2026-12-11T00:00:00Z, the pinned reflection
/// client's date.
const SIMULATED_EPOCH_SECONDS: f64 = 1_796_947_200.0;

/// Installs `os.time`, `os.date` and `os.clock` on the simulated clock.
fn install_clock_globals(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let globals = lua.globals();
    let os: Table = globals.get("os")?;
    let clock_host = Rc::clone(host);
    let clock = lua.create_function(move |_, ()| {
        let mut host = clock_host.borrow_mut();
        // `os.clock` is CPU time, not the frame clock. Keeping a strictly
        // increasing value is observable: the signal scheduler stamps every
        // change with `os.clock()` and only recomputes when the stamp grows,
        // so a repeated frame value would strand computeds for a frame.
        host.clock = host.time.max(host.clock + 1e-6);
        Ok(host.clock)
    })?;
    os.set("clock", clock)?;
    let time_host = Rc::clone(host);
    os.set(
        "time",
        lua.create_function(move |_, value: Value| {
            match value {
                Value::Nil => {}
                Value::Table(table) => {
                    let stamp = table_time(&table)?;
                    return Ok(stamp.floor() as i64);
                }
                other => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "invalid argument #1 to 'time' (table expected, got {})",
                        other.type_name()
                    )));
                }
            }
            let now = SIMULATED_EPOCH_SECONDS + time_host.borrow().time;
            Ok(now.floor() as i64)
        })?,
    )?;
    let date_host = Rc::clone(host);
    os.set(
        "date",
        lua.create_function(move |lua, args: MultiValue| {
            let mut format = String::from("%c");
            let mut stamp = None;
            for value in args {
                match value {
                    Value::Nil => {}
                    Value::String(text) => {
                        format = text
                            .to_str()
                            .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?
                            .to_string();
                    }
                    Value::Integer(value) => stamp = Some(value as f64),
                    Value::Number(value) => stamp = Some(value),
                    other => {
                        return Err(mlua::Error::RuntimeError(format!(
                            "invalid argument to 'date' (string or number expected, got {})",
                            other.type_name()
                        )));
                    }
                }
            }
            let seconds =
                stamp.unwrap_or_else(|| SIMULATED_EPOCH_SECONDS + date_host.borrow().time);
            let fields = date_fields(seconds.floor() as i64);
            if format == "*t" || format == "!*t" {
                return Ok(Value::Table(date_table(lua, &fields)?));
            }
            let format = format.strip_prefix('!').unwrap_or(&format);
            Ok(Value::String(
                lua.create_string(format_date(format, &fields))?,
            ))
        })?,
    )?;
    Ok(())
}

/// Installs the remaining Roblox globals that Luau does not provide.
/// Installs the profiling and memory-category members of the `debug` library.
///
/// Roblox's React scheduler calls `debug.profilebegin`/`profileend` and the
/// memory-category helpers. The vendored Luau `debug` table has neither, so a
/// profiled render would fail on the first commit. These are no-ops: the host
/// has no profiler or memory-category accounting.
fn install_debug_extras(lua: &Lua) -> Result<(), ScriptError> {
    let debug: Table = lua.globals().get("debug")?;
    for name in [
        "profilebegin",
        "profileend",
        "setmemorycategory",
        "resetmemorycategory",
        "dumpheap",
    ] {
        if debug.get::<Value>(name)?.is_nil() {
            debug.set(name, lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
        }
    }
    Ok(())
}

fn install_global_extras(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let globals = lua.globals();
    let elapsed_host = Rc::clone(host);
    globals.set(
        "elapsedTime",
        lua.create_function(move |_, ()| Ok(elapsed_host.borrow().time))?,
    )?;
    let ypcall: Function = lua
        .load("return function(...) return pcall(...) end")
        .eval()?;
    globals.set("ypcall", ypcall)?;
    let version = host
        .borrow()
        .metadata
        .version()
        .unwrap_or_else(|| "0.0.0".to_owned());
    globals.set(
        "version",
        lua.create_function(move |_, ()| Ok(version.clone()))?,
    )?;
    let settings = settings_object(lua, host)?;
    globals.set(
        "settings",
        lua.create_function(move |_, ()| Ok(settings.clone()))?,
    )?;
    let user_settings = settings_object(lua, host)?;
    globals.set(
        "UserSettings",
        lua.create_function(move |_, ()| Ok(user_settings.clone()))?,
    )?;
    Ok(())
}

/// Builds the `settings()` object. `GetService(name)` returns a stable,
/// writable table for that service; the flag and variable members answer from
/// the context's fast-flag table, so core scripts see the local client
/// settings rather than hard-coded values.
fn settings_object(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<Table, ScriptError> {
    let object = lua.create_table()?;
    let services = lua.create_table()?;
    let cache = services.clone();
    let service_host = Rc::clone(host);
    let flag_host = Rc::clone(host);
    object.set(
        "GetFFlag",
        lua.create_function(move |_, (_self, name): (Value, String)| {
            let mut state = flag_host.borrow_mut();
            match state.flags.effective(&name) {
                Some(crate::flags::FlagValue::Bool(value)) => Ok(value),
                Some(_) => Ok(false),
                None => {
                    if let Some(text) = state.flags.report_missing(&name) {
                        state.output.push(OutputRecord {
                            kind: OutputKind::Warn,
                            text,
                        });
                    }
                    Ok(false)
                }
            }
        })?,
    )?;
    let int_host = Rc::clone(host);
    object.set(
        "GetFInt",
        lua.create_function(move |_, (_self, name): (Value, String)| {
            let mut state = int_host.borrow_mut();
            match state.flags.effective(&name) {
                Some(crate::flags::FlagValue::Int(value)) => Ok(value),
                Some(_) => Ok(0),
                None => {
                    if let Some(text) = state.flags.report_missing(&name) {
                        state.output.push(OutputRecord {
                            kind: OutputKind::Warn,
                            text,
                        });
                    }
                    Ok(0)
                }
            }
        })?,
    )?;
    let string_host = Rc::clone(host);
    object.set(
        "GetFVariable",
        lua.create_function(move |lua, (_self, name): (Value, String)| {
            let mut state = string_host.borrow_mut();
            match state.flags.effective(&name) {
                Some(crate::flags::FlagValue::String(value)) => {
                    Ok(Value::String(lua.create_string(value)?))
                }
                Some(_) => Ok(Value::String(lua.create_string("")?)),
                None => {
                    if let Some(text) = state.flags.report_missing(&name) {
                        state.output.push(OutputRecord {
                            kind: OutputKind::Warn,
                            text,
                        });
                    }
                    Ok(Value::String(lua.create_string("")?))
                }
            }
        })?,
    )?;
    let string_host = Rc::clone(host);
    object.set(
        "GetFString",
        lua.create_function(move |lua, (_self, name): (Value, String)| {
            let mut state = string_host.borrow_mut();
            match state.flags.effective(&name) {
                Some(crate::flags::FlagValue::String(value)) => {
                    Ok(Value::String(lua.create_string(value)?))
                }
                Some(_) => Ok(Value::String(lua.create_string("")?)),
                None => {
                    if let Some(text) = state.flags.report_missing(&name) {
                        state.output.push(OutputRecord {
                            kind: OutputKind::Warn,
                            text,
                        });
                    }
                    Ok(Value::String(lua.create_string("")?))
                }
            }
        })?,
    )?;
    let fast_host = Rc::clone(host);
    object.set(
        "GetFastFlag",
        lua.create_function(move |_, (_self, name): (Value, String)| {
            let mut state = fast_host.borrow_mut();
            match state.flags.effective(&name) {
                Some(crate::flags::FlagValue::Bool(value)) => Ok(value),
                Some(_) => Ok(false),
                None => {
                    if let Some(text) = state.flags.report_missing(&name) {
                        state.output.push(OutputRecord {
                            kind: OutputKind::Warn,
                            text,
                        });
                    }
                    Ok(false)
                }
            }
        })?,
    )?;
    object.set(
        "GetService",
        lua.create_function(move |lua, args: MultiValue| {
            let name = args
                .iter()
                .rev()
                .find_map(|value| match value {
                    Value::String(text) => text.to_str().ok().map(|text| text.to_string()),
                    _ => None,
                })
                .ok_or_else(|| {
                    mlua::Error::RuntimeError("GetService expects a service name string".to_owned())
                })?;
            if let Some(service) = cache.get::<Option<Table>>(name.as_str())? {
                return Ok(Value::Table(service));
            }
            let service = lua.create_table()?;
            if name == "UserGameSettings" || name == "GameSettings" {
                fill_game_settings(lua, &service_host, &service)?;
            }
            cache.set(name.as_str(), service.clone())?;
            Ok(Value::Table(service))
        })?,
    )?;
    let game_settings = lua.create_table()?;
    fill_game_settings(lua, host, &game_settings)?;
    object.set("GameSettings", game_settings.clone())?;
    object.set("UserGameSettings", game_settings)?;
    let rendering = lua.create_table()?;
    rendering.set("EnableFRM", Value::Boolean(false))?;
    rendering.set("QualityLevel", Value::Integer(10))?;
    rendering.set("EditQualityLevel", Value::Integer(10))?;
    rendering.set("SavedQualityLevel", Value::Integer(10))?;
    rendering.set("GraphicsQuality", Value::Integer(10))?;
    rendering.set("MeshCacheSize", Value::Integer(0))?;
    rendering.set(
        "GetMaxQualityLevel",
        lua.create_function(|_, _: Value| Ok(21i64))?,
    )?;
    rendering.set(
        "GetQualityLevel",
        lua.create_function(|_, _: Value| Ok(10i64))?,
    )?;
    rendering.set(
        "GetEditQualityLevel",
        lua.create_function(|_, _: Value| Ok(10i64))?,
    )?;
    rendering.set(
        "GetSavedQualityLevel",
        lua.create_function(|_, _: Value| Ok(10i64))?,
    )?;
    for name in [
        "SetQualityLevel",
        "SetEditQualityLevel",
        "SetSavedQualityLevel",
        "SetMeshCacheSize",
    ] {
        rendering.set(name, lua.create_function(|_, _: (Value, Value)| Ok(()))?)?;
    }
    object.set("Rendering", rendering)?;
    let network = lua.create_table()?;
    network.set("HttpProxyEnabled", Value::Boolean(false))?;
    network.set("HttpProxyURL", Value::String(lua.create_string("")?))?;
    object.set("Network", network)?;
    Ok(object)
}

/// Builds an enum item, falling back to its numeric value when the metadata
/// does not carry that enum (the test fixture and minimal server metadata).
fn enum_default(lua: &Lua, host: &Rc<RefCell<HostState>>, enum_name: &str, value: u32) -> Value {
    crate::input::enum_item_value(lua, host, enum_name, value)
        .unwrap_or(Value::Integer(i64::from(value)))
}

fn fill_game_settings(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    service: &Table,
) -> Result<(), ScriptError> {
    service.set(
        "SavedQualityLevel",
        enum_default(lua, host, "SavedQualitySetting", 0),
    )?;
    service.set("PerformanceStatsVisible", Value::Boolean(false))?;
    service.set("PreferredTransparency", Value::Number(1.0))?;
    service.set(
        "PreferredTextSize",
        enum_default(lua, host, "PreferredTextSize", 1),
    )?;
    for name in [
        "MouseSensitivity",
        "GamepadCameraSensitivity",
        "MasterVolume",
        "VoiceChatVolume",
        "PartyVoiceVolume",
        "HapticStrength",
    ] {
        service.set(name, Value::Number(1.0))?;
    }
    for name in [
        "ChatTranslationEnabled",
        "ChatTranslationFTUXShown",
        "CameraYInverted",
        "IsUsingCameraYInverted",
        "IsUsingGamepadCameraSensitivity",
        "ComputerCameraMovementChanged",
        "ComputerMovementChanged",
        "TouchCameraMovementChanged",
        "TouchMovementChanged",
        "ReducedMotion",
        "VignetteEnabled",
        "VREnabled",
        "Fullscreen",
        "StartMaximized",
        "UiNavigationKeyBindEnabled",
        "PerformanceStatsVisible",
        "ReadAloud",
    ] {
        service.set(name, Value::Boolean(false))?;
    }
    for name in ["MouseSensitivityFirstPerson", "MouseSensitivityThirdPerson"] {
        service.set(
            name,
            crate::datatypes::create_userdata(lua, rbx_math::Vector2::new(1.0, 1.0))
                .map(Value::UserData)?,
        )?;
    }
    service.set("ChatVisible", Value::Boolean(true))?;
    service.set("ChatTranslationFTUXShown", Value::Boolean(true))?;
    service.set("ChatTranslationEnabled", Value::Boolean(false))?;
    // The desktop default enables the Shift Lock Switch; the default camera
    // module only binds LeftShift/RightShift in `MouseLockSwitch` mode.
    service.set("ControlMode", enum_default(lua, host, "ControlMode", 1))?;
    service.set(
        "ComputerCameraMovementMode",
        enum_default(lua, host, "ComputerCameraMovementMode", 0),
    )?;
    service.set(
        "ComputerMovementMode",
        enum_default(lua, host, "ComputerMovementMode", 0),
    )?;
    service.set(
        "TouchCameraMovementMode",
        enum_default(lua, host, "TouchCameraMovementMode", 0),
    )?;
    service.set(
        "TouchMovementMode",
        enum_default(lua, host, "TouchMovementMode", 0),
    )?;
    service.set("RotationType", enum_default(lua, host, "RotationType", 0))?;
    service.set("GraphicsQualityLevel", Value::Integer(10))?;
    service.set("FramerateCap", Value::Integer(60))?;
    let event: Value = lua
        .load("return Instance.new('BindableEvent').Event")
        .eval()?;
    service.set("PerformanceStatsVisibleChanged", event)?;
    let fullscreen_event: Value = lua
        .load("return Instance.new('BindableEvent').Event")
        .eval()?;
    service.set("FullscreenChanged", fullscreen_event)?;
    service.set(
        "InFullScreen",
        lua.create_function(|_, _: Value| Ok(false))?,
    )?;
    service.set(
        "InStudioMode",
        lua.create_function(|_, _: Value| Ok(false))?,
    )?;
    let signal = lua.create_table()?;
    let connect = lua.create_function(|lua, _args: MultiValue| {
        let connection = lua.create_table()?;
        connection.set("Disconnect", lua.create_function(|_, _: Value| Ok(()))?)?;
        connection.set("disconnect", lua.create_function(|_, _: Value| Ok(()))?)?;
        connection.set("Connected", true)?;
        Ok(connection)
    })?;
    signal.set("Connect", connect.clone())?;
    signal.set("connect", connect)?;
    signal.set("Wait", lua.create_function(|_, _: Value| Ok(()))?)?;
    signal.set("wait", lua.create_function(|_, _: Value| Ok(()))?)?;
    let signal_clone = signal.clone();
    service.set(
        "GetPropertyChangedSignal",
        lua.create_function(move |_, _: (Value, Value)| Ok(signal_clone.clone()))?,
    )?;
    service.set("Changed", signal.clone())?;
    // The video-recording toggle announcement. The offline host never
    // changes the setting, but CoreScripts connect to it while installing
    // the screenshots/capture notifications.
    service.set("VideoRecordingChangeRequest", signal)?;
    // The in-game settings menu asks the host to show or hide the camera
    // inversion and gamepad sensitivity rows. The offline defaults keep both
    // visible; the default player scripts call the toggles during start-up.
    service.set(
        "GetCameraYInvertValue",
        lua.create_function(|_, _: Value| Ok(1.0))?,
    )?;
    service.set(
        "SetCameraYInvertVisible",
        lua.create_function(|_, _: Value| Ok(()))?,
    )?;
    service.set(
        "SetGamepadCameraSensitivityVisible",
        lua.create_function(|_, _: Value| Ok(()))?,
    )?;
    Ok(())
}

/// One broken-down UTC timestamp.
struct DateFields {
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    min: i64,
    sec: i64,
    wday: i64,
    yday: i64,
}

/// Splits a Unix timestamp into UTC calendar fields.
fn date_fields(seconds: i64) -> DateFields {
    let days = seconds.div_euclid(86_400);
    let day_seconds = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let january_first = days_from_civil(year, 1, 1);
    DateFields {
        year,
        month,
        day,
        hour: day_seconds / 3_600,
        min: (day_seconds % 3_600) / 60,
        sec: day_seconds % 60,
        wday: (days + 4).rem_euclid(7) + 1,
        yday: days - january_first + 1,
    }
}

/// Builds the `*t` table for `os.date`.
fn date_table(lua: &Lua, fields: &DateFields) -> Result<Table, ScriptError> {
    let table = lua.create_table()?;
    table.set("year", fields.year)?;
    table.set("month", fields.month)?;
    table.set("day", fields.day)?;
    table.set("hour", fields.hour)?;
    table.set("min", fields.min)?;
    table.set("sec", fields.sec)?;
    table.set("wday", fields.wday)?;
    table.set("yday", fields.yday)?;
    table.set("isdst", false)?;
    Ok(table)
}

/// Reads an `os.time` argument table and returns seconds since the Unix epoch.
fn table_time(table: &Table) -> mlua::Result<f64> {
    let field = |name: &str| -> mlua::Result<Option<i64>> {
        Ok(match table.get::<Value>(name)? {
            Value::Integer(value) => Some(value),
            Value::Number(value) => Some(value.floor() as i64),
            Value::Nil => None,
            other => {
                return Err(mlua::Error::RuntimeError(format!(
                    "field '{name}' is not a number (got {})",
                    other.type_name()
                )));
            }
        })
    };
    let year = field("year")?.ok_or_else(|| {
        mlua::Error::RuntimeError("field 'year' missing in date table".to_owned())
    })?;
    let month = field("month")?.ok_or_else(|| {
        mlua::Error::RuntimeError("field 'month' missing in date table".to_owned())
    })?;
    let day = field("day")?
        .ok_or_else(|| mlua::Error::RuntimeError("field 'day' missing in date table".to_owned()))?;
    let hour = field("hour")?.unwrap_or(12);
    let min = field("min")?.unwrap_or(0);
    let sec = field("sec")?.unwrap_or(0);
    let days = days_from_civil(year, month, day);
    Ok((days * 86_400 + hour * 3_600 + min * 60 + sec) as f64)
}

/// Formats a timestamp with the C-style directives Lua supports.
fn format_date(format: &str, fields: &DateFields) -> String {
    const WEEKDAYS: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let weekday = (fields.wday - 1).clamp(0, 6) as usize;
    let month = (fields.month - 1).clamp(0, 11) as usize;
    let hour12 = match fields.hour % 12 {
        0 => 12,
        value => value,
    };
    let mut out = String::new();
    let mut chars = format.chars();
    while let Some(character) = chars.next() {
        if character != '%' {
            out.push(character);
            continue;
        }
        let Some(directive) = chars.next() else {
            out.push('%');
            break;
        };
        match directive {
            'Y' => out.push_str(&format!("{:04}", fields.year)),
            'y' => out.push_str(&format!("{:02}", fields.year.rem_euclid(100))),
            'm' => out.push_str(&format!("{:02}", fields.month)),
            'd' => out.push_str(&format!("{:02}", fields.day)),
            'e' => out.push_str(&format!("{:2}", fields.day)),
            'H' => out.push_str(&format!("{:02}", fields.hour)),
            'I' => out.push_str(&format!("{hour12:02}")),
            'M' => out.push_str(&format!("{:02}", fields.min)),
            'S' => out.push_str(&format!("{:02}", fields.sec)),
            'p' => out.push_str(if fields.hour < 12 { "AM" } else { "PM" }),
            'A' => out.push_str(WEEKDAYS[weekday]),
            'a' => out.push_str(&WEEKDAYS[weekday][..3]),
            'B' => out.push_str(MONTHS[month]),
            'b' => out.push_str(&MONTHS[month][..3]),
            'j' => out.push_str(&format!("{:03}", fields.yday)),
            'w' => out.push_str(&format!("{}", fields.wday - 1)),
            'c' => out.push_str(&format!(
                "{} {} {:2} {:02}:{:02}:{:02} {:04}",
                &WEEKDAYS[weekday][..3],
                &MONTHS[month][..3],
                fields.day,
                fields.hour,
                fields.min,
                fields.sec,
                fields.year
            )),
            'x' => out.push_str(&format!(
                "{:02}/{:02}/{:02}",
                fields.month,
                fields.day,
                fields.year.rem_euclid(100)
            )),
            'X' => out.push_str(&format!(
                "{:02}:{:02}:{:02}",
                fields.hour, fields.min, fields.sec
            )),
            'Z' => out.push_str("UTC"),
            'z' => out.push_str("+0000"),
            '%' => out.push('%'),
            other => {
                out.push('%');
                out.push(other);
            }
        }
    }
    out
}

/// Days from 1970-01-01 to the given calendar date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let shifted_month = (month + 9) % 12;
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The calendar date for a count of days since 1970-01-01.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    };
    if month <= 2 {
        year += 1;
    }
    (year, month, day)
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
