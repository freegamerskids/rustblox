//! The Roblox global environment beyond Luau, and the instance metatable
//! hooks.

mod support;

use rbx_script::ScriptContextKind;
use support::{context as new_context, make_script, service};

fn run(source: &str) -> Vec<String> {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    make_script(&mut context, &sss, "Probe", "Script", source);
    context.boot();
    context.advance(2.0);
    let printed = context.printed_lines();
    assert!(
        context.errors().is_empty(),
        "uncaught script error: {:?}; printed: {printed:?}",
        context.errors()
    );
    printed
}

fn expect(lines: &[String], expected: &[&str]) {
    for line in expected {
        assert!(
            lines.iter().any(|candidate| candidate == line),
            "missing {line:?} in {lines:?}"
        );
    }
}

#[test]
fn roblox_globals_exist_and_follow_the_simulated_clock() {
    let lines = run(r#"
print("types", type(time), type(tick), type(elapsedTime), type(version),
    type(ypcall), type(settings), type(UserSettings), type(os.time), type(os.date),
    type(os.clock), type(getfenv), type(setfenv), type(debug.traceback))
print("version", type(version()) == "string", #version() > 0)
print("tick", tick() >= 1796947200, tick() < 1796947300)
print("ypcall", ypcall(function() return 1, 2, 3 end))
local clock = os.clock()
local clock_first = os.clock()
local clock_second = os.clock()
print("clock-step", clock_second > clock_first)
local stamp = os.time()
task.wait(1)
print("clock", os.clock() >= clock + 1 - 1e-9)
print("elapsed", elapsedTime() >= clock + 1 - 1e-9)
print("os.time", os.time() >= stamp + 1)
local date = os.date("*t")
print("date", date.year == 2026, date.month == 12, date.day == 11)
print("format", os.date("!%Y-%m-%d", 0) == "1970-01-01")
print("table", os.time({ year = 1970, month = 1, day = 1, hour = 0 }) == 0)
settings():GetService("PhysicsSettings").Gravity = 196.2
print("settings", settings():GetService("PhysicsSettings").Gravity == 196.2)
print("user", type(UserSettings()) == "table")
print("env", type(getfenv(Instance.new)) == "table")
local wait_environment = getfenv(task.wait)
local scoped = setmetatable({}, { __index = wait_environment })
local sethost_ok = pcall(setfenv, task.wait, scoped)
print("sethost", sethost_ok)
setfenv(task.wait, wait_environment)
"#);
    expect(
        &lines,
        &[
            "types function function function function function function function function function function function function function",
            "version true true",
            "tick true true",
            "ypcall true 1 2 3",
            "clock-step true",
            "clock true",
            "elapsed true",
            "os.time true",
            "date true true true",
            "format true",
            "table true",
            "settings true",
            "user true",
            "env true",
            "sethost true",
        ],
    );
}

#[test]
fn instance_metatable_hooks_are_consulted() {
    let lines = run(r#"
local folder = Instance.new("Folder")
local ok = pcall(function() return folder.Nothing end)
print("unknown", not ok)
local metatable = getmetatable(folder)
print("metatable", type(metatable) == "table", metatable.__type == "Instance")
metatable.__index = function(self, key)
    if key == "Custom" then
        return 42
    end
    return nil
end
print("index", folder.Custom == 42)
print("missing", folder.Nothing == nil)
setmetatable(folder, { __index = { Token = "yes" } })
print("replaced", folder.Token == "yes")
local isolated = pcall(function() return Instance.new("Folder").Token end)
print("isolated", not isolated)
local written
setmetatable(folder, {
    __newindex = function(self, key, value)
        written = key .. "=" .. tostring(value)
    end,
})
folder.SomeUnknown = 5
print("newindex", written == "SomeUnknown=5")
setmetatable(folder, { __tostring = function() return "custom folder" end })
print("tostring", tostring(folder) == "custom folder")
local function scoped() return "module" end
local environment = getfenv(scoped)
print("fenv", type(environment) == "table")
"#);
    expect(
        &lines,
        &[
            "metatable true true",
            "index true",
            "missing true",
            "unknown true",
            "replaced true",
            "isolated true",
            "newindex true",
            "tostring true",
            "fenv true",
        ],
    );
}
