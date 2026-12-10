//! Frame-pipeline vectors from `docs/spec/frame-pipeline.md` that need only
//! primitive values.

mod support;

use rbx_script::ScriptContextKind;
use support::{context as new_context, make_script, service};

fn client_script(context: &mut rbx_script::ScriptContext, name: &str, source: &str) {
    let replicated_first = service(context, "ReplicatedFirst");
    make_script(context, &replicated_first, name, "LocalScript", source);
}

const V1: &str = r#"
local RunService = game:GetService("RunService")

local log = {}
local recording = false

local function add(name)
    if recording then
        table.insert(log, name)
    end
end

RunService:BindToRenderStep("v1:first", Enum.RenderPriority.First.Value, function()
    add("bind:First")
end)
RunService:BindToRenderStep("v1:input", Enum.RenderPriority.Input.Value, function()
    add("bind:Input")
end)
RunService:BindToRenderStep("v1:camera", Enum.RenderPriority.Camera.Value, function()
    add("bind:Camera")
end)
RunService:BindToRenderStep("v1:character", Enum.RenderPriority.Character.Value, function()
    add("bind:Character")
end)
RunService:BindToRenderStep("v1:last", Enum.RenderPriority.Last.Value, function()
    add("bind:Last")
end)

RunService.RenderStepped:Connect(function() add("RenderStepped") end)
RunService.PreRender:Connect(function() add("PreRender") end)
RunService.PreAnimation:Connect(function() add("PreAnimation") end)
RunService.Stepped:Connect(function() add("Stepped") end)
RunService.PreSimulation:Connect(function() add("PreSimulation") end)
RunService.PostSimulation:Connect(function() add("PostSimulation") end)
RunService.Heartbeat:Connect(function() add("Heartbeat") end)

local heartbeats = 0
RunService.Heartbeat:Connect(function()
    heartbeats += 1
    if heartbeats == 1 then
        recording = true
        log = { "Heartbeat" }
    elseif heartbeats == 2 then
        print(table.concat(log, "\n"))
        recording = false
    end
end)
"#;

#[test]
fn v1_client_event_order_immediate() {
    let mut context = new_context(ScriptContextKind::Client);
    client_script(&mut context, "V1", V1);
    context.boot();
    let frame = 1.0 / 60.0;
    context.advance(frame);
    context.advance(frame);
    assert_eq!(
        context.printed_lines(),
        vec![
            "Heartbeat\nbind:First\nbind:Input\nbind:Camera\nbind:Character\nbind:Last\nRenderStepped\nPreRender\nPreAnimation\nStepped\nPreSimulation\nPostSimulation\nHeartbeat"
        ]
    );
}

#[test]
fn v2_render_step_priority_and_name_replacement() {
    let mut context = new_context(ScriptContextKind::Client);
    client_script(
        &mut context,
        "V2",
        r#"
local RunService = game:GetService("RunService")

local log = {}
local function add(label)
    table.insert(log, label)
end

RunService:BindToRenderStep("First", Enum.RenderPriority.First.Value, function() add("First") end)
RunService:BindToRenderStep("Input", Enum.RenderPriority.Input.Value, function() add("Input") end)
RunService:BindToRenderStep("Camera", Enum.RenderPriority.Camera.Value, function() add("Camera-old") end)
RunService:BindToRenderStep("Character", Enum.RenderPriority.Character.Value, function() add("Character") end)
RunService:BindToRenderStep("Last", Enum.RenderPriority.Last.Value, function() add("Last") end)

RunService:BindToRenderStep("Camera", Enum.RenderPriority.Camera.Value, function() add("Camera-new") end)

RunService.PreRender:Once(function()
    print(table.concat(log, ","))
end)
"#,
    );
    context.boot();
    context.advance(1.0 / 60.0);
    assert_eq!(
        context.printed_lines(),
        vec!["First,Input,Camera-new,Character,Last"]
    );
}

#[test]
fn v3_deferred_queue_fifo_and_nested_enqueue() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    make_script(
        &mut context,
        &sss,
        "V3",
        "Script",
        r#"
workspace.SignalBehavior = Enum.SignalBehavior.Deferred

local RunService = game:GetService("RunService")
local part = Instance.new("Part")
part.Name = "A"

local log = {}

part:GetPropertyChangedSignal("Name"):Connect(function()
    table.insert(log, "NameChanged")
end)

RunService.PreSimulation:Connect(function()
    table.insert(log, "PreSimulation:start")
    part.Name = "B"
    table.insert(log, "PreSimulation:end")
end)

RunService.PostSimulation:Once(function()
    table.insert(log, "PostSimulation")
    print(table.concat(log, ","))
end)
"#,
    );
    context.boot();
    context.advance(1.0 / 60.0);
    assert_eq!(
        context.printed_lines(),
        vec!["PreSimulation:start,PreSimulation:end,NameChanged,PostSimulation"]
    );
}

#[test]
fn v4_waiting_thread_resumption_relative_to_post_simulation_and_heartbeat() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    make_script(
        &mut context,
        &sss,
        "V4",
        "Script",
        r#"
workspace.SignalBehavior = Enum.SignalBehavior.Immediate

local RunService = game:GetService("RunService")
local log = {}
local started = false

RunService.PostSimulation:Connect(function()
    table.insert(log, "PostSimulation")
    if not started then
        started = true
        task.spawn(function()
            local elapsed = task.wait(0)
            assert(elapsed > 0)
            table.insert(log, "task.wait")
        end)
    end
end)

RunService.Heartbeat:Connect(function()
    table.insert(log, "Heartbeat")
    if log[#log - 1] == "task.wait" then
        print(table.concat(log, ","))
    end
end)
"#,
    );
    context.boot();
    context.advance(1.0 / 60.0);
    assert_eq!(
        context.printed_lines(),
        vec!["PostSimulation,task.wait,Heartbeat"]
    );
}

#[test]
fn v5_physics_substep_count_and_sim_delta() {
    let source = r#"
local RunService = game:GetService("RunService")
local counts = {}

RunService.PreSimulation:Connect(function(deltaTimeSim)
    table.insert(counts, math.floor(deltaTimeSim * 240 + 0.5))
end)

local printed = false
RunService.Heartbeat:Connect(function()
    if #counts >= 10 and not printed then
        printed = true
        print(table.concat(counts, ","))
    end
end)
"#;
    for (rate, expected) in [
        (60.0, "4,4,4,4,4,4,4,4,4,4"),
        (30.0, "8,8,8,8,8,8,8,8,8,8"),
        (12.0, "16,16,16,16,16,16,16,16,16,16"),
        (5.0, "16,16,16,16,16,16,16,16,16,16"),
    ] {
        let mut context = new_context(ScriptContextKind::Server);
        let sss = service(&mut context, "ServerScriptService");
        make_script(&mut context, &sss, "V5", "Script", source);
        context.boot();
        for _ in 0..10 {
            context.advance(1.0 / rate);
        }
        assert_eq!(
            context.printed_lines(),
            vec![expected.to_owned()],
            "rate {rate}"
        );
    }
}

#[test]
fn v6_server_event_availability_and_order() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    make_script(
        &mut context,
        &sss,
        "V6",
        "Script",
        r#"
local RunService = game:GetService("RunService")

local log = {}
local recording = false
local heartbeats = 0
local ok

local function add(name)
    if recording then
        table.insert(log, name)
    end
end

RunService.RenderStepped:Connect(function() add("RenderStepped") end)
RunService.PreRender:Connect(function() add("PreRender") end)
RunService.PreAnimation:Connect(function() add("PreAnimation") end)
RunService.Stepped:Connect(function() add("Stepped") end)
RunService.PreSimulation:Connect(function() add("PreSimulation") end)
RunService.PostSimulation:Connect(function() add("PostSimulation") end)
RunService.Heartbeat:Connect(function() add("Heartbeat") end)

ok = pcall(function()
    RunService:BindToRenderStep("server-check", 0, function() end)
end)

RunService.Heartbeat:Connect(function()
    heartbeats += 1
    if heartbeats == 1 then
        recording = true
        log = { "Heartbeat" }
    elseif heartbeats == 2 then
        recording = false
        print(table.concat(log, "\n"))
        print(ok)
    end
end)
"#,
    );
    context.boot();
    context.advance(1.0 / 60.0);
    context.advance(1.0 / 60.0);
    assert_eq!(
        context.printed_lines(),
        vec![
            "Heartbeat\nPreAnimation\nStepped\nPreSimulation\nPostSimulation\nHeartbeat",
            "false",
        ]
    );
}
