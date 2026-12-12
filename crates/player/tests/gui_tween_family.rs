//! End-to-end tests for the deprecated `GuiObject:TweenPosition`,
//! `TweenSize` and `TweenSizeAndPosition` family.
//!
//! Each fixture runs one Luau script over a small server place and asserts the
//! transition geometry, the `override` conflict rules and the `TweenStatus`
//! the completion callback observes. The callbacks run at the frame's tween
//! advance, before `Heartbeat`, so a script can print them in order.

use player::engine::{self, Engine};
use rbx_dom::{Dom, Instance};
use rbx_script::ScriptContextKind;
use rbx_variant::{ProtectedString, Variant};

const DT: f64 = 1.0 / 60.0;

fn service(dom: &Dom, name: &str) -> Instance {
    dom.root()
        .get_service(name)
        .unwrap_or_else(|error| panic!("create {name}: {error}"))
        .unwrap_or_else(|| panic!("{name} is a service"))
}

fn set(instance: &Instance, property: &str, value: Variant) {
    instance
        .set_property(property, value)
        .unwrap_or_else(|error| panic!("set {property} on {}: {error}", instance.name()));
}

fn make_script(dom: &Dom, parent: &Instance, name: &str, source: &str) {
    let script = dom
        .new_instance_with_parent("Script", Some(parent))
        .expect("create Script");
    script.set_name(name).expect("name Script");
    set(
        &script,
        "Source",
        Variant::ProtectedString(ProtectedString(source.to_owned())),
    );
}

/// Runs the engine for `frames` frames and returns the printed lines.
fn run_place(dom: Dom, frames: u64) -> Vec<String> {
    let mut engine = Engine::new(dom, ScriptContextKind::Server).expect("script host");
    engine.run(frames, DT);
    assert!(
        engine.errors().is_empty(),
        "unexpected errors: {:?}",
        engine.errors()
    );
    engine
        .output()
        .into_iter()
        .map(|record| record.text)
        .collect()
}

/// A place whose script owns one `Frame` named `Target`.
fn frame_place(source: &str) -> Dom {
    let dom = Dom::new(engine::PlaceClasses::default());
    let workspace = service(&dom, "Workspace");
    let scripts = service(&dom, "ServerScriptService");
    make_script(&dom, &scripts, "GuiTweenProbe", source);
    drop(workspace);
    dom
}

const COMPLETION: &str = r#"
local target = Instance.new("Frame")
target.Parent = workspace
target.Position = UDim2.fromOffset(0, 0)
local started = target:TweenPosition(
    UDim2.fromOffset(100, 0),
    Enum.EasingDirection.Out,
    Enum.EasingStyle.Linear,
    1,
    false,
    function(status)
        print("callback", status == Enum.TweenStatus.Completed)
    end)
print("started", started)
local frame = 0
game:GetService("RunService").Heartbeat:Connect(function()
    frame += 1
    if frame == 30 then
        print("mid", math.abs(target.Position.X.Offset - 50) < 1,
            target.Position.Y.Offset == 0)
    elseif frame == 60 then
        print("end", target.Position.X.Offset == 100)
    end
end)
"#;

#[test]
fn tween_position_completes_and_reports_completed() {
    let lines = run_place(frame_place(COMPLETION), 60);
    assert_eq!(
        lines,
        ["started true", "mid true true", "callback true", "end true"]
    );
}

const DEFAULTS: &str = r#"
local target = Instance.new("Frame")
target.Parent = workspace
target.Position = UDim2.fromOffset(0, 0)
-- Omitted direction/style/time default to Out/Quad/1; the quadratic curve
-- reaches 0.75 at the halfway point.
local started = target:TweenPosition(UDim2.fromOffset(100, 0))
print("started", started)
local frame = 0
game:GetService("RunService").Heartbeat:Connect(function()
    frame += 1
    if frame == 30 then
        -- `Quad, Out` reaches 0.75 at the halfway point; `Linear` would be 50.
        print("mid", math.abs(target.Position.X.Offset - 75) < 1)
    elseif frame == 60 then
        print("end", target.Position.X.Offset == 100)
    end
end)
"#;

#[test]
fn tween_position_uses_the_documented_defaults() {
    let lines = run_place(frame_place(DEFAULTS), 60);
    assert_eq!(lines, ["started true", "mid true", "end true"]);
}

const OVERRIDE_FALSE: &str = r#"
local target = Instance.new("Frame")
target.Parent = workspace
target.Position = UDim2.fromOffset(0, 0)
target.Size = UDim2.fromOffset(10, 10)
local completed = nil
target:TweenPosition(UDim2.fromOffset(100, 0), Enum.EasingDirection.Out,
    Enum.EasingStyle.Linear, 1, false, function(status) completed = status end)
local frame = 0
game:GetService("RunService").Heartbeat:Connect(function()
    frame += 1
    if frame == 10 then
        local blocked = target:TweenPosition(UDim2.fromOffset(0, 0),
            Enum.EasingDirection.Out, Enum.EasingStyle.Linear, 1)
        -- A tween on a different property is not a conflict.
        local sizeStarted = target:TweenSize(UDim2.fromOffset(50, 50),
            Enum.EasingDirection.Out, Enum.EasingStyle.Linear, 1)
        print("blocked", blocked == false, sizeStarted == true)
    elseif frame == 60 then
        print("kept", target.Position.X.Offset == 100,
            completed == Enum.TweenStatus.Completed)
    elseif frame == 75 then
        -- The `TweenSize` started at frame 10 reaches its goal unopposed.
        print("size", target.Size.X.Offset == 50, target.Size.Y.Offset == 50)
    end
end)
"#;

#[test]
fn override_false_keeps_the_running_tween() {
    let lines = run_place(frame_place(OVERRIDE_FALSE), 75);
    assert_eq!(
        lines,
        ["blocked true true", "kept true true", "size true true"]
    );
}

const OVERRIDE_TRUE: &str = r#"
local target = Instance.new("Frame")
target.Parent = workspace
target.Position = UDim2.fromOffset(0, 0)
local first = nil
target:TweenPosition(UDim2.fromOffset(100, 0), Enum.EasingDirection.Out,
    Enum.EasingStyle.Linear, 1, false, function(status) first = status end)
local second = nil
local frame = 0
game:GetService("RunService").Heartbeat:Connect(function()
    frame += 1
    if frame == 30 then
        local started = target:TweenPosition(UDim2.fromOffset(0, 0),
            Enum.EasingDirection.Out, Enum.EasingStyle.Linear, 1, true,
            function(status) second = status end)
        -- The superseded callback runs synchronously inside the override
        -- call, before the replacement returns.
        print("started", started, first == Enum.TweenStatus.Canceled,
            math.abs(target.Position.X.Offset - 50) < 1)
    elseif frame == 60 then
        print("mid", math.abs(target.Position.X.Offset - 25) < 1)
    elseif frame == 90 then
        print("end", target.Position.X.Offset == 0,
            second == Enum.TweenStatus.Completed)
    end
end)
"#;

#[test]
fn override_true_cancels_the_superseded_tween_with_canceled() {
    let lines = run_place(frame_place(OVERRIDE_TRUE), 90);
    assert_eq!(
        lines,
        ["started true true true", "mid true", "end true true"]
    );
}

const SIZE_AND_POSITION: &str = r#"
local target = Instance.new("Frame")
target.Parent = workspace
target.Position = UDim2.fromOffset(0, 0)
target.Size = UDim2.fromOffset(100, 100)
local completed = nil
local started = target:TweenSizeAndPosition(
    UDim2.fromOffset(200, 100),
    UDim2.fromOffset(50, 60),
    Enum.EasingDirection.Out,
    Enum.EasingStyle.Linear,
    1,
    false,
    function(status) completed = status end)
print("started", started)
local frame = 0
game:GetService("RunService").Heartbeat:Connect(function()
    frame += 1
    if frame == 10 then
        -- Both owned properties conflict with a plain position tween.
        local blocked = target:TweenPosition(UDim2.fromOffset(0, 0),
            Enum.EasingDirection.Out, Enum.EasingStyle.Linear, 1)
        print("blocked", blocked == false)
    elseif frame == 30 then
        print("mid", math.abs(target.Size.X.Offset - 150) < 1,
            math.abs(target.Size.Y.Offset - 100) < 1,
            math.abs(target.Position.X.Offset - 25) < 1,
            math.abs(target.Position.Y.Offset - 30) < 1)
    elseif frame == 60 then
        print("end", target.Size.X.Offset == 200, target.Size.Y.Offset == 100,
            target.Position.X.Offset == 50, target.Position.Y.Offset == 60,
            completed == Enum.TweenStatus.Completed)
    end
end)
"#;

#[test]
fn tween_size_and_position_owns_both_channels() {
    let lines = run_place(frame_place(SIZE_AND_POSITION), 60);
    assert_eq!(
        lines,
        [
            "started true",
            "blocked true",
            "mid true true true true",
            "end true true true true true"
        ]
    );
}
