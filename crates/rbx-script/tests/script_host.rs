//! Script-host vectors from `docs/spec/script-host.md`.

mod support;

use rbx_script::{OutputKind, ScriptContextKind};
use rbx_variant::{EnumValue, Variant};
use support::{context as new_context, make_script, service};

#[test]
fn t1_start_is_queued_not_synchronous() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    make_script(
        &mut context,
        &sss,
        "Controller",
        "Script",
        r#"
print("controller before")
game:GetService("ServerScriptService").S.Enabled = true
print("controller after")
"#,
    );
    let disabled = make_script(&mut context, &sss, "S", "Script", r#"print("S start")"#);
    context
        .set_property(&disabled, "Disabled", Variant::Bool(true))
        .unwrap();
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec!["controller before", "controller after", "S start"]
    );
}

#[test]
fn t2_disabled_enabled_restarts() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    let a = make_script(
        &mut context,
        &sss,
        "A",
        "Script",
        r#"
print("A", "start", script.Enabled)
local n = 0
while true do
    n += 1
    print("A", "tick", n)
    task.wait(1)
end
"#,
    );
    context.boot();
    context.advance(1.0);
    context
        .set_property(&a, "Disabled", Variant::Bool(true))
        .unwrap();
    context.advance(5.0);
    context
        .set_property(&a, "Disabled", Variant::Bool(false))
        .unwrap();
    context.advance(1.0);
    context.advance(1.0);
    assert_eq!(
        context.printed_lines(),
        vec![
            "A start true",
            "A tick 1",
            "A tick 2",
            "A start true",
            "A tick 1",
            "A tick 2",
        ]
    );
}

#[test]
fn t3_destroy_stops_threads_detaching_does_not() {
    let mut context = new_context(ScriptContextKind::Server);
    let workspace = service(&mut context, "Workspace");
    let a = make_script(
        &mut context,
        &workspace,
        "A",
        "Script",
        r#"
print("A start")
workspace.ChildRemoved:Connect(function(c) print("removed", c.Name) end)
task.wait(10)
print("A resumed")
"#,
    );
    let b = make_script(
        &mut context,
        &workspace,
        "B",
        "Script",
        r#"
print("B start")
task.wait(10)
print("B must not print")
"#,
    );
    context.boot();
    context.set_parent(&a, None).unwrap();
    context.destroy(&b).unwrap();
    context.advance(10.0);
    // The DOM contract emits `ChildRemoved` when `Destroy` detaches an
    // instance, so A's workspace listener also observes B's removal. The
    // script-host vector omits that line; see the erratum in the spec.
    assert_eq!(
        context.printed_lines(),
        vec!["A start", "B start", "removed A", "removed B", "A resumed"]
    );
}

#[test]
fn t4_container_and_run_context_matrix() {
    let mut server = new_context(ScriptContextKind::Server);
    let workspace = service(&mut server, "Workspace");
    let sss = service(&mut server, "ServerScriptService");
    let replicated_first = service(&mut server, "ReplicatedFirst");
    let replicated_storage = service(&mut server, "ReplicatedStorage");
    let legacy_workspace = make_script(
        &mut server,
        &workspace,
        "Legacy",
        "Script",
        r#"print("legacy-workspace")"#,
    );
    server
        .set_property(&legacy_workspace, "RunContext", Variant::Enum(EnumValue(0)))
        .unwrap();
    make_script(
        &mut server,
        &workspace,
        "Local",
        "LocalScript",
        r#"print("local-workspace")"#,
    );
    let legacy_sss = make_script(
        &mut server,
        &sss,
        "Legacy",
        "Script",
        r#"print("legacy-sss")"#,
    );
    server
        .set_property(&legacy_sss, "RunContext", Variant::Enum(EnumValue(0)))
        .unwrap();
    make_script(
        &mut server,
        &replicated_storage,
        "Legacy",
        "Script",
        r#"print("legacy-rs")"#,
    );
    let server_ctx = make_script(
        &mut server,
        &replicated_storage,
        "ServerCtx",
        "Script",
        r#"print("server-rs")"#,
    );
    server
        .set_property(&server_ctx, "RunContext", Variant::Enum(EnumValue(1)))
        .unwrap();
    let client_ctx = make_script(
        &mut server,
        &replicated_storage,
        "ClientCtx",
        "Script",
        r#"print("client-rs")"#,
    );
    server
        .set_property(&client_ctx, "RunContext", Variant::Enum(EnumValue(2)))
        .unwrap();
    make_script(
        &mut server,
        &replicated_storage,
        "Local",
        "LocalScript",
        r#"print("local-rs")"#,
    );
    make_script(
        &mut server,
        &replicated_first,
        "Local",
        "LocalScript",
        r#"print("local-rf")"#,
    );
    server.boot();
    assert_eq!(
        server.printed_lines(),
        vec!["legacy-workspace", "legacy-sss", "server-rs"]
    );

    let mut client = new_context(ScriptContextKind::Client);
    let workspace = service(&mut client, "Workspace");
    let sss = service(&mut client, "ServerScriptService");
    let replicated_first = service(&mut client, "ReplicatedFirst");
    let replicated_storage = service(&mut client, "ReplicatedStorage");
    let legacy_workspace = make_script(
        &mut client,
        &workspace,
        "Legacy",
        "Script",
        r#"print("legacy-workspace")"#,
    );
    client
        .set_property(&legacy_workspace, "RunContext", Variant::Enum(EnumValue(0)))
        .unwrap();
    make_script(
        &mut client,
        &workspace,
        "Local",
        "LocalScript",
        r#"print("local-workspace")"#,
    );
    make_script(
        &mut client,
        &sss,
        "Legacy",
        "Script",
        r#"print("legacy-sss")"#,
    );
    make_script(
        &mut client,
        &replicated_storage,
        "Legacy",
        "Script",
        r#"print("legacy-rs")"#,
    );
    let server_ctx = make_script(
        &mut client,
        &replicated_storage,
        "ServerCtx",
        "Script",
        r#"print("server-rs")"#,
    );
    client
        .set_property(&server_ctx, "RunContext", Variant::Enum(EnumValue(1)))
        .unwrap();
    let client_ctx = make_script(
        &mut client,
        &replicated_storage,
        "ClientCtx",
        "Script",
        r#"print("client-rs")"#,
    );
    client
        .set_property(&client_ctx, "RunContext", Variant::Enum(EnumValue(2)))
        .unwrap();
    make_script(
        &mut client,
        &replicated_storage,
        "Local",
        "LocalScript",
        r#"print("local-rs")"#,
    );
    make_script(
        &mut client,
        &replicated_first,
        "Local",
        "LocalScript",
        r#"print("local-rf")"#,
    );
    client.boot();
    assert_eq!(client.printed_lines(), vec!["local-rf", "client-rs"]);

    // A LocalScript cannot take a non-Legacy run context.
    let local = client
        .data_model()
        .find_first_child("ReplicatedFirst", false)
        .and_then(|service| service.find_first_child("Local", false))
        .expect("local script");
    assert!(
        client
            .set_property(&local, "RunContext", Variant::Enum(EnumValue(1)))
            .is_err()
    );
}

#[test]
fn t5_script_is_lexical() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    let replicated_storage = service(&mut context, "ReplicatedStorage");
    make_script(
        &mut context,
        &replicated_storage,
        "M",
        "ModuleScript",
        r#"
print("M chunk", script:GetFullName())
return function()
    print("M fn", script:GetFullName())
end
"#,
    );
    make_script(
        &mut context,
        &sss,
        "S",
        "Script",
        r#"
print("S chunk", script:GetFullName())
local f = require(script.Parent.Parent.ReplicatedStorage.M)
f()
"#,
    );
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec![
            "S chunk ServerScriptService.S",
            "M chunk ReplicatedStorage.M",
            "M fn ReplicatedStorage.M",
        ]
    );
}

#[test]
fn t6_module_caching_and_identity() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    let replicated_storage = service(&mut context, "ReplicatedStorage");
    make_script(
        &mut context,
        &replicated_storage,
        "M",
        "ModuleScript",
        r#"
print("M run")
return { n = 0 }
"#,
    );
    make_script(
        &mut context,
        &sss,
        "S1",
        "Script",
        r#"
local M = require(game.ReplicatedStorage.M)
M.n += 1
print("S1", M.n, rawequal(M, require(game.ReplicatedStorage.M)))
"#,
    );
    make_script(
        &mut context,
        &sss,
        "S2",
        "Script",
        r#"
local M = require(game.ReplicatedStorage.M)
M.n += 1
print("S2", M.n, rawequal(M, require(game.ReplicatedStorage.M)))
"#,
    );
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec!["M run", "S1 1 true", "S2 2 true"]
    );
}

#[test]
fn t7_yielding_module_and_concurrent_requires() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    let replicated_storage = service(&mut context, "ReplicatedStorage");
    make_script(
        &mut context,
        &replicated_storage,
        "M",
        "ModuleScript",
        r#"
print("M start")
task.wait(1)
print("M end")
return "value"
"#,
    );
    for label in ["S1", "S2"] {
        make_script(
            &mut context,
            &sss,
            label,
            "Script",
            &format!(
                r#"
print("{label}", "before")
local v = require(game.ReplicatedStorage.M)
print("{label}", v)
"#
            ),
        );
    }
    context.boot();
    context.advance(1.0);
    assert_eq!(
        context.printed_lines(),
        vec![
            "S1 before",
            "M start",
            "S2 before",
            "M end",
            "S1 value",
            "S2 value",
        ]
    );
}

#[test]
fn t8_require_cycle() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    let replicated_storage = service(&mut context, "ReplicatedStorage");
    make_script(
        &mut context,
        &replicated_storage,
        "A",
        "ModuleScript",
        r#"
print("A start")
local B = require(script.Parent.B)
print("A end")
return "A"
"#,
    );
    make_script(
        &mut context,
        &replicated_storage,
        "B",
        "ModuleScript",
        r#"
print("B start")
local A = require(script.Parent.A)
print("B end")
return "B"
"#,
    );
    make_script(
        &mut context,
        &sss,
        "S",
        "Script",
        r#"
print("S before")
local ok, err = pcall(require, game.ReplicatedStorage.A)
print("S after", ok, typeof(err))
"#,
    );
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec!["S before", "A start", "B start", "S after false string"]
    );
}

#[test]
fn t9_module_errors_are_not_cached_and_arity_is_enforced() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    let replicated_storage = service(&mut context, "ReplicatedStorage");
    make_script(
        &mut context,
        &replicated_storage,
        "E",
        "ModuleScript",
        r#"
print("E run")
error("boom")
"#,
    );
    make_script(
        &mut context,
        &replicated_storage,
        "Z",
        "ModuleScript",
        r#"
print("Z run")
return
"#,
    );
    make_script(
        &mut context,
        &sss,
        "S",
        "Script",
        r#"
local E = game.ReplicatedStorage.E
local Z = game.ReplicatedStorage.Z
local ok, err = pcall(require, E)
print("E1", ok, tostring(err):find("boom") ~= nil)
ok, err = pcall(require, E)
print("E2", ok, tostring(err):find("boom") ~= nil)
ok, err = pcall(require, Z)
print("Z", ok, tostring(err):find("exactly one value") ~= nil)
"#,
    );
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec![
            "E run",
            "E1 false true",
            "E run",
            "E2 false true",
            "Z run",
            "Z false true",
        ]
    );
}

#[test]
fn t10_require_by_string_resolution() {
    let mut context = new_context(ScriptContextKind::Server);
    let replicated_storage = service(&mut context, "ReplicatedStorage");
    let shared = context
        .new_instance("Folder", Some(&replicated_storage))
        .unwrap();
    context
        .set_property(&shared, "Name", Variant::String("Shared".to_owned()))
        .unwrap();
    make_script(
        &mut context,
        &shared,
        "Sibling",
        "ModuleScript",
        r#"print("load sibling") return "sibling""#,
    );
    let nest = context.new_instance("Folder", Some(&shared)).unwrap();
    context
        .set_property(&nest, "Name", Variant::String("Nest".to_owned()))
        .unwrap();
    make_script(
        &mut context,
        &nest,
        "Child",
        "ModuleScript",
        r#"print("load child") return "child""#,
    );
    let deep = context.new_instance("Folder", Some(&nest)).unwrap();
    context
        .set_property(&deep, "Name", Variant::String("Deep".to_owned()))
        .unwrap();
    make_script(
        &mut context,
        &deep,
        "Target",
        "ModuleScript",
        r#"print("load target") return "target""#,
    );
    let script = make_script(
        &mut context,
        &replicated_storage,
        "S",
        "Script",
        r#"
print("S")
print(require("./Shared/Sibling"))
print(require("@game/ReplicatedStorage/Shared/Sibling"))
print(require("./Shared/Nest/Child"))
print(require("../ReplicatedStorage/Shared/Nest/Deep/Target"))
print(require("@self/SelfMod"))
local ok = pcall(require, "./Shared/Nope")
print("missing", ok)
"#,
    );
    context
        .set_property(&script, "RunContext", Variant::Enum(EnumValue(1)))
        .unwrap();
    make_script(
        &mut context,
        &script,
        "SelfMod",
        "ModuleScript",
        r#"print("load self") return "self""#,
    );
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec![
            "S",
            "load sibling",
            "sibling",
            "sibling",
            "load child",
            "child",
            "load target",
            "target",
            "load self",
            "self",
            "missing false",
        ]
    );
}

#[test]
fn t11_connection_order_once_disconnect_connected() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    make_script(
        &mut context,
        &sss,
        "S",
        "Script",
        r#"
local be = Instance.new("BindableEvent")
local sig = be.Event
local c1 = sig:Connect(function(x) print("A", x) end)
local c2 = sig:Connect(function(x) print("B", x) end)
be:Fire(1)
c1:Disconnect()
c1:Disconnect()
be:Fire(2)
print("conn", c1.Connected, c2.Connected)
local c3 = sig:Once(function(x) print("C", x) end)
be:Fire(3)
print("once", c3.Connected)
be:Fire(4)
local c4 = sig:Connect(function(x)
    print("D", x)
    if x == 5 then
        sig:Connect(function(y) print("E", y) end)
    end
end)
be:Fire(5)
be:Fire(6)

local be2 = Instance.new("BindableEvent")
local cB
be2.Event:Connect(function()
    print("A2")
    cB:Disconnect()
end)
cB = be2.Event:Connect(function() print("B2") end)
be2:Fire()
print("after2")
"#,
    );
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec![
            "A 1",
            "B 1",
            "B 2",
            "conn false true",
            "B 3",
            "C 3",
            "once false",
            "B 4",
            "B 5",
            "D 5",
            "B 6",
            "D 6",
            "E 6",
            "A2",
            "after2",
        ]
    );
}

#[test]
fn t12_handler_errors_are_isolated_and_reported() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    make_script(
        &mut context,
        &sss,
        "ErrHost",
        "Script",
        r#"
workspace.SignalBehavior = Enum.SignalBehavior.Deferred
local ScriptContext = game:GetService("ScriptContext")
ScriptContext.Error:Connect(function(message, trace, script)
    print("error signal", script.Name,
        tostring(message):find("handler boom") ~= nil,
        #trace > 0)
end)
local be = Instance.new("BindableEvent")
be.Event:Connect(function()
    print("h1 before")
    error("handler boom")
end)
be.Event:Connect(function() print("h2 ran") end)
be:Fire()
print("after fire")
"#,
    );
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec![
            "after fire",
            "h1 before",
            "h2 ran",
            "error signal ErrHost true true",
        ]
    );
    let errors = context.errors();
    assert!(
        errors
            .iter()
            .any(|error| error.message.contains("handler boom") && !error.trace.is_empty())
    );
}

#[test]
fn t13_wait_and_resumption_order() {
    let source_immediate = r#"
local be = Instance.new("BindableEvent")
print("before")
task.spawn(function()
    local a, b = be.Event:Wait()
    print("wait1", a, b)
end)
task.spawn(function()
    print("wait2", be.Event:Wait())
end)
print("firing")
be:Fire(10, 20)
print("after")
"#;
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    make_script(&mut context, &sss, "S", "Script", source_immediate);
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec!["before", "firing", "wait1 10 20", "wait2 10 20", "after",]
    );

    let source_deferred =
        format!("workspace.SignalBehavior = Enum.SignalBehavior.Deferred\n{source_immediate}");
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    make_script(&mut context, &sss, "S", "Script", &source_deferred);
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec!["before", "firing", "after", "wait1 10 20", "wait2 10 20",]
    );
}

#[test]
fn t14_deferred_signal_order_and_nested_deferral() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    make_script(
        &mut context,
        &sss,
        "S",
        "Script",
        r#"
workspace.SignalBehavior = Enum.SignalBehavior.Deferred
local folder = Instance.new("Folder")
folder.Name = "F"
folder.ChildAdded:Connect(function(c)
    print("child1", c.Name, #folder:GetChildren())
end)
folder.ChildAdded:Connect(function(c)
    task.defer(function() print("child2 deferred", c.Name) end)
end)
print("before")
local p = Instance.new("Part")
p.Name = "P"
p.Parent = folder
print("after")
task.wait()
print("resumed")
"#,
    );
    context.boot();
    context.advance(0.0);
    assert_eq!(
        context.printed_lines(),
        vec![
            "before",
            "after",
            "child1 P 1",
            "child2 deferred P",
            "resumed",
        ]
    );
}

#[test]
fn t15_ancestry_deferred_defers_only_ancestry_events() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    make_script(
        &mut context,
        &sss,
        "S",
        "Script",
        r#"
workspace.SignalBehavior = Enum.SignalBehavior.AncestryDeferred
local folder = Instance.new("Folder")
folder.ChildAdded:Connect(function(c) print("added", c.Name) end)
folder:GetPropertyChangedSignal("Name"):Connect(function() print("name") end)
print("before")
local p = Instance.new("Part")
p.Name = "P"
folder.Name = "Renamed"
p.Parent = folder
print("after")
task.wait()
print("resumed")
"#,
    );
    context.boot();
    context.advance(0.0);
    assert_eq!(
        context.printed_lines(),
        vec!["before", "name", "after", "added P", "resumed"]
    );
}

#[test]
fn t16_task_ordering() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    make_script(
        &mut context,
        &sss,
        "S",
        "Script",
        r#"
print("one")
task.defer(function(x) print("defer", x) end, "d")
task.spawn(function() print("spawn") end)
print("two")
task.wait()
print("wait")
task.defer(function() print("defer2") end)
task.delay(0, function() print("delay0") end)
print("three")
"#,
    );
    context.boot();
    context.advance(0.0);
    context.advance(1.0);
    assert_eq!(
        context.printed_lines(),
        vec![
            "one", "spawn", "two", "defer d", "wait", "three", "defer2", "delay0",
        ]
    );
}

#[test]
fn t17_task_cancel() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    make_script(
        &mut context,
        &sss,
        "S",
        "Script",
        r#"
local t = task.delay(1, function() print("must not run") end)
print("scheduled", coroutine.status(t))
task.cancel(t)
print("cancelled", coroutine.status(t))
print("self", (pcall(task.cancel, coroutine.running())))
print("again", (pcall(task.cancel, t)))
"#,
    );
    context.boot();
    context.advance(2.0);
    assert_eq!(
        context.printed_lines(),
        vec![
            "scheduled suspended",
            "cancelled dead",
            "self false",
            "again false"
        ]
    );
}

#[test]
fn t18_synchronize_desynchronize() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    make_script(
        &mut context,
        &sss,
        "Outside",
        "Script",
        r#"
local ok1 = pcall(task.desynchronize)
local ok2 = pcall(task.synchronize)
print("outside", ok1, ok2)
"#,
    );
    context.boot();
    assert_eq!(context.printed_lines(), vec!["outside false false"]);

    let workspace = service(&mut context, "Workspace");
    let actor = context.new_instance("Actor", Some(&workspace)).unwrap();
    make_script(
        &mut context,
        &actor,
        "Inside",
        "Script",
        r#"
print("serial")
task.desynchronize()
print("parallel")
task.synchronize()
print("serial2")
"#,
    );
    let mut context = new_context(ScriptContextKind::Server);
    let workspace = service(&mut context, "Workspace");
    let actor = context.new_instance("Actor", Some(&workspace)).unwrap();
    make_script(
        &mut context,
        &actor,
        "Inside",
        "Script",
        r#"
print("serial")
task.desynchronize()
print("parallel")
task.synchronize()
print("serial2")
"#,
    );
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec!["serial", "parallel", "serial2"]
    );
}

#[test]
fn t20_uncaught_error_reporting_and_warn() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    make_script(
        &mut context,
        &sss,
        "C",
        "Script",
        r#"
local ScriptContext = game:GetService("ScriptContext")
ScriptContext.Error:Connect(function(message, trace, script)
    print("error", script.Name, tostring(message):find("boom") ~= nil, #trace > 0)
end)
print("C ready")
warn("warming up")
"#,
    );
    make_script(
        &mut context,
        &sss,
        "A",
        "Script",
        r#"
print("A before")
error("boom")
print("A after")
"#,
    );
    make_script(
        &mut context,
        &sss,
        "B",
        "Script",
        r#"
print("B before")
local ok = pcall(function() error("caught") end)
print("B caught", ok)
print("B after")
"#,
    );
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec![
            "C ready",
            "A before",
            "error A true true",
            "B before",
            "B caught false",
            "B after",
        ]
    );
    let errors = context.errors();
    assert_eq!(errors.len(), 1);
    assert!(errors[0].message.contains("boom"));
    assert!(!errors[0].trace.is_empty());
    let output = context.output();
    assert!(
        output
            .iter()
            .any(|record| record.kind == OutputKind::Warn && record.text == "warming up")
    );
}

#[test]
fn t21_run_context_change_drops_and_restarts() {
    let mut context = new_context(ScriptContextKind::Server);
    let replicated_storage = service(&mut context, "ReplicatedStorage");
    let t = make_script(
        &mut context,
        &replicated_storage,
        "T",
        "Script",
        r#"
print("T", script.RunContext.Name)
task.wait(5)
print("T done")
"#,
    );
    context
        .set_property(&t, "RunContext", Variant::Enum(EnumValue(1)))
        .unwrap();
    make_script(
        &mut context,
        &replicated_storage,
        "C",
        "Script",
        r#"
print("C start")
local T = script.Parent.T
T.RunContext = Enum.RunContext.Plugin
print("C changed")
task.wait(1)
T.RunContext = Enum.RunContext.Server
print("C back")
"#,
    );
    let script = context
        .data_model()
        .find_first_child("ReplicatedStorage", false)
        .and_then(|service| service.find_first_child("C", false))
        .expect("C");
    context
        .set_property(&script, "RunContext", Variant::Enum(EnumValue(1)))
        .unwrap();
    context.boot();
    context.advance(1.0);
    context.advance(5.0);
    assert_eq!(
        context.printed_lines(),
        vec![
            "T Server",
            "C start",
            "C changed",
            "C back",
            "T Server",
            "T done",
        ]
    );
}

#[test]
fn t22_deferred_disconnect_drops_pending_destroy_does_not() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    make_script(
        &mut context,
        &sss,
        "S",
        "Script",
        r#"
workspace.SignalBehavior = Enum.SignalBehavior.Deferred
local be = Instance.new("BindableEvent")
local c1 = be.Event:Connect(function() print("c1") end)
local c2 = be.Event:Connect(function() print("c2") end)
be:Fire()
c1:Disconnect()
be:Fire()
be:Destroy()
print("connected", c2.Connected)
"#,
    );
    context.boot();
    context.advance(0.0);
    assert_eq!(context.printed_lines(), vec!["connected false", "c2", "c2"]);
}

#[test]
fn vector3_and_cframe_properties_round_trip() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    make_script(
        &mut context,
        &sss,
        "S",
        "Script",
        r#"
local part = Instance.new("Part")
part.Name = "P"
part.Parent = workspace
part.Size = Vector3.new(4, 2, 1)
part.CFrame = CFrame.new(1, 2, 3)
print(typeof(part.Size), typeof(part.CFrame))
print(part.Size == Vector3.new(4, 2, 1), part.CFrame == CFrame.new(1, 2, 3))
print(part.Size.X, part.CFrame.Position.Y)
"#,
    );
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec!["Vector3 CFrame", "true true", "4 2"]
    );
    let part = context
        .data_model()
        .find_first_child("Workspace", false)
        .and_then(|workspace| workspace.find_first_child("P", false))
        .expect("part");
    match part.get_property("Size") {
        Some(Variant::Vector3(size)) => {
            assert_eq!(size, rbx_variant::Vector3::new(4.0, 2.0, 1.0));
        }
        other => panic!("Size stored as {other:?}"),
    }
    match part.get_property("CFrame") {
        Some(Variant::CFrame(cframe)) => {
            assert_eq!(cframe, rbx_variant::CFrame::new(1.0, 2.0, 3.0));
        }
        other => panic!("CFrame stored as {other:?}"),
    }
}

#[test]
fn t19_global_environment_and_typeof() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    make_script(
        &mut context,
        &sss,
        "S",
        "Script",
        r#"
print(type(game), typeof(game))
print(game == workspace.Parent, workspace == game:GetService("Workspace"))
print(typeof(script), typeof(Instance.new("Folder")))
print(type(Instance.new), type(task.spawn))
local be = Instance.new("BindableEvent")
print(typeof(be.Event), typeof(be.Event:Connect(function() end)))
print(typeof(Vector2.new(1, 2)), typeof(Vector3.new(1, 2, 3)))
print(typeof(CFrame.new()), typeof(Color3.new(1, 0, 0)))
print(typeof(UDim.new(1, 2)), typeof(UDim2.new(1, 2, 3, 4)))
print(typeof(Rect.new(0, 0, 1, 1)), typeof(NumberRange.new(1, 2)))
print(typeof(NumberSequence.new(0)), typeof(ColorSequence.new(Color3.new(1, 0, 0))))
print(typeof(Ray.new()), typeof(Region3.new()))
print(typeof(Enum.Material.Plastic), Enum.Material.Plastic.Name,
    Enum.Material.Plastic.Value)
print(typeof(_G), typeof(shared), _G ~= nil)
"#,
    );
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec![
            "userdata Instance",
            "true true",
            "Instance Instance",
            "function function",
            "RBXScriptSignal RBXScriptConnection",
            "Vector2 Vector3",
            "CFrame Color3",
            "UDim UDim2",
            "Rect NumberRange",
            "NumberSequence ColorSequence",
            "Ray Region3",
            "EnumItem Plastic 256",
            "table table true",
        ]
    );
}

#[test]
fn require_while_desynchronized_raises() {
    let mut context = new_context(ScriptContextKind::Server);
    let workspace = service(&mut context, "Workspace");
    let actor = context.new_instance("Actor", Some(&workspace)).unwrap();
    let script = make_script(
        &mut context,
        &actor,
        "S",
        "Script",
        r#"
task.desynchronize()
local ok = pcall(require, script.M)
print("parallel require", ok)
task.synchronize()
print("done")
"#,
    );
    make_script(
        &mut context,
        &script,
        "M",
        "ModuleScript",
        r#"return "value""#,
    );
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec!["parallel require false", "done"]
    );
}

#[test]
fn destroyed_running_module_errors_its_requester() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    let replicated_storage = service(&mut context, "ReplicatedStorage");
    let module = make_script(
        &mut context,
        &replicated_storage,
        "M",
        "ModuleScript",
        r#"
print("M start")
task.wait(10)
print("M end")
return "value"
"#,
    );
    make_script(
        &mut context,
        &sss,
        "S",
        "Script",
        r#"
local ok, err = pcall(require, game.ReplicatedStorage.M)
print("require", ok, typeof(err))
"#,
    );
    context.boot();
    context.destroy(&module).unwrap();
    context.advance(10.0);
    assert_eq!(
        context.printed_lines(),
        vec!["M start", "require false string"]
    );
}

#[test]
fn compile_error_is_reported_without_a_thread() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    make_script(
        &mut context,
        &sss,
        "Broken",
        "Script",
        "this is not valid lua !",
    );
    context.boot();
    assert!(context.printed_lines().is_empty());
    let errors = context.errors();
    assert_eq!(errors.len(), 1);
    assert!(errors[0].message.contains("Broken"));
    assert!(errors[0].script.is_some());
}

const DESTROYING_PARENT_SOURCE: &str = r#"
local w = Instance.new("Folder")
w.Name = "W"
w.Parent = workspace
local a = Instance.new("Folder")
a.Name = "A"
a.Parent = w
a.Destroying:Connect(function()
    print("destroying", a.Parent == w)
end)
a:Destroy()
print("after", a.Parent == nil)
"#;

#[test]
fn immediate_destroying_sees_parent_deferred_does_not() {
    let mut immediate = new_context(ScriptContextKind::Server);
    let sss = service(&mut immediate, "ServerScriptService");
    make_script(
        &mut immediate,
        &sss,
        "S",
        "Script",
        DESTROYING_PARENT_SOURCE,
    );
    immediate.boot();
    assert_eq!(
        immediate.printed_lines(),
        vec!["destroying true", "after true"]
    );

    let mut deferred = new_context(ScriptContextKind::Server);
    let sss = service(&mut deferred, "ServerScriptService");
    let source = format!(
        "workspace.SignalBehavior = Enum.SignalBehavior.Deferred\n{DESTROYING_PARENT_SOURCE}\ntask.wait()\nprint(\"resumed\")"
    );
    make_script(&mut deferred, &sss, "S", "Script", &source);
    deferred.boot();
    deferred.advance(0.0);
    assert_eq!(
        deferred.printed_lines(),
        vec!["after true", "destroying false", "resumed"]
    );
}

#[test]
fn destroying_handler_may_reparent_and_nested_destroy_is_a_noop() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    make_script(
        &mut context,
        &sss,
        "S",
        "Script",
        r#"
local w = Instance.new("Folder")
w.Name = "W"
w.Parent = workspace
local a = Instance.new("Folder")
a.Name = "A"
a.Parent = w
a.Destroying:Connect(function()
    print("during", a.Parent == w)
    a.Parent = nil
    print("moved", a.Parent == nil)
    local ok = pcall(function() a:Destroy() end)
    print("nested", ok)
end)
a:Destroy()
print("after", a.Parent == nil, #w:GetChildren() == 0)
"#,
    );
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec![
            "during true",
            "moved true",
            "nested true",
            "after true true"
        ]
    );
}

#[test]
fn reparent_during_descendant_removing_is_rejected() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    make_script(
        &mut context,
        &sss,
        "S",
        "Script",
        r#"
local w = Instance.new("Folder")
w.Name = "W"
w.Parent = workspace
local a = Instance.new("Folder")
a.Name = "A"
a.Parent = w
w.DescendantRemoving:Connect(function(c)
    if c == a then
        local ok, err = pcall(function() c.Parent = nil end)
        print("reparent during removal", ok, typeof(err))
    end
end)
a.Parent = nil
print("after", a.Parent == nil, #w:GetChildren() == 0)
"#,
    );
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec!["reparent during removal false error", "after true true"]
    );
}

#[test]
fn child_added_during_destroying_is_not_destroyed() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    make_script(
        &mut context,
        &sss,
        "S",
        "Script",
        r#"
local w = Instance.new("Folder")
w.Name = "W"
w.Parent = workspace
local a = Instance.new("Folder")
a.Name = "A"
a.Parent = w
a.Destroying:Connect(function()
    local b = Instance.new("Folder")
    b.Name = "B"
    b.Parent = a
    print("added", #a:GetChildren())
end)
a:Destroy()
local kids = a:GetChildren()
print("after", #kids, kids[1].Name, kids[1].Parent == a)
print("movable", pcall(function() kids[1].Parent = nil end))
"#,
    );
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec!["added 1", "after 1 B true", "movable true"]
    );
}

#[test]
fn uncaught_module_error_reports_the_module_instance() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    let replicated_storage = service(&mut context, "ReplicatedStorage");
    make_script(
        &mut context,
        &replicated_storage,
        "Inner",
        "ModuleScript",
        r#"error("inner boom")"#,
    );
    make_script(
        &mut context,
        &replicated_storage,
        "Outer",
        "ModuleScript",
        r#"return require(game.ReplicatedStorage.Inner)"#,
    );
    make_script(
        &mut context,
        &sss,
        "S",
        "Script",
        r#"
local ScriptContext = game:GetService("ScriptContext")
ScriptContext.Error:Connect(function(message, trace, script)
    print("error script", script.Name, tostring(message):find("inner boom") ~= nil)
end)
require(game.ReplicatedStorage.Outer)
print("unreachable")
"#,
    );
    context.boot();
    assert_eq!(context.printed_lines(), vec!["error script Inner true"]);
    let errors = context.errors();
    assert_eq!(errors.len(), 1);
    assert!(errors[0].message.contains("inner boom"));
    assert_eq!(
        errors[0].script.as_ref().map(rbx_dom::Instance::name),
        Some("Inner".to_owned())
    );
}

#[test]
fn handler_error_during_emission_does_not_stop_the_operation() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    make_script(
        &mut context,
        &sss,
        "S",
        "Script",
        r#"
local ScriptContext = game:GetService("ScriptContext")
ScriptContext.Error:Connect(function(message, trace, script)
    print("error", script.Name, tostring(message):find("child boom") ~= nil)
end)
local folder = Instance.new("Folder")
folder.Name = "F"
folder.Parent = workspace
folder.ChildAdded:Connect(function(child)
    print("added", child.Name)
    error("child boom")
end)
local p = Instance.new("Folder")
p.Name = "P"
p.Parent = folder
print("after", #folder:GetChildren())
"#,
    );
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec!["added P", "error S true", "after 1"]
    );
    let errors = context.errors();
    assert_eq!(errors.len(), 1);
    assert!(errors[0].message.contains("child boom"));
}

#[test]
fn async_module_error_reports_the_module_instance() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    let replicated_storage = service(&mut context, "ReplicatedStorage");
    make_script(
        &mut context,
        &replicated_storage,
        "Inner",
        "ModuleScript",
        r#"
task.wait(1)
error("async boom")
"#,
    );
    make_script(
        &mut context,
        &replicated_storage,
        "Outer",
        "ModuleScript",
        r#"return require(game.ReplicatedStorage.Inner)"#,
    );
    make_script(
        &mut context,
        &sss,
        "S",
        "Script",
        r#"
local ScriptContext = game:GetService("ScriptContext")
ScriptContext.Error:Connect(function(message, trace, script)
    print("error script", script.Name)
end)
require(game.ReplicatedStorage.Outer)
"#,
    );
    context.boot();
    context.advance(1.0);
    assert_eq!(context.printed_lines(), vec!["error script Inner"]);
    let errors = context.errors();
    assert_eq!(errors.len(), 1);
    assert!(errors[0].message.contains("async boom"));
    assert_eq!(
        errors[0].script.as_ref().map(rbx_dom::Instance::name),
        Some("Inner".to_owned())
    );
}

#[test]
fn caught_module_error_does_not_rebind_a_later_failure() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    let replicated_storage = service(&mut context, "ReplicatedStorage");
    make_script(
        &mut context,
        &replicated_storage,
        "Inner",
        "ModuleScript",
        r#"error("inner boom")"#,
    );
    make_script(
        &mut context,
        &sss,
        "S",
        "Script",
        r#"
local ScriptContext = game:GetService("ScriptContext")
ScriptContext.Error:Connect(function(message, trace, script)
    print("error script", script.Name)
end)
local ok = pcall(require, game.ReplicatedStorage.Inner)
print("caught", ok)
error("script boom")
"#,
    );
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec!["caught false", "error script S"]
    );
    let errors = context.errors();
    assert_eq!(errors.len(), 1);
    assert!(errors[0].message.contains("script boom"));
    assert_eq!(
        errors[0].script.as_ref().map(rbx_dom::Instance::name),
        Some("S".to_owned())
    );
}
