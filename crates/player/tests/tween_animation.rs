//! End-to-end tween and animation tests through `player::engine`.
//!
//! Each fixture runs one Luau script over a small place and asserts the
//! observed values at fixed frame counts. The animation test also inspects the
//! `Motor6D.Transform` and `Part1.CFrame` the provider wrote.

use std::f32::consts::FRAC_PI_4;

use player::engine::{self, Engine};
use rbx_dom::{Dom, Instance};
use rbx_math::CFrame;
use rbx_script::ScriptContextKind;
use rbx_variant::{EnumValue, ProtectedString, Variant};

/// The scheduler frame the tests advance: 1/60 s.
const DT: f64 = 1.0 / 60.0;

fn workspace(dom: &Dom) -> Instance {
    dom.root()
        .get_service("Workspace")
        .expect("create Workspace")
        .expect("Workspace is a service")
}

fn service(dom: &Dom, name: &str) -> Instance {
    dom.root()
        .get_service(name)
        .unwrap_or_else(|error| panic!("create {name}: {error}"))
        .unwrap_or_else(|| panic!("{name} is a service"))
}

fn make_part(dom: &Dom, parent: &Instance, name: &str) -> Instance {
    let part = dom
        .new_instance_with_parent("Part", Some(parent))
        .expect("create Part");
    part.set_name(name).expect("name Part");
    set(&part, "Anchored", Variant::Bool(true));
    part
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

fn set(instance: &Instance, property: &str, value: Variant) {
    instance
        .set_property(property, value)
        .unwrap_or_else(|error| panic!("set {property} on {}: {error}", instance.name()));
}

/// Runs the engine for `frames` frames and returns the printed lines.
fn run_place(dom: Dom, frames: u64) -> (Engine, Vec<String>) {
    let mut engine = Engine::new(dom, ScriptContextKind::Server).expect("script host");
    engine.run(frames, DT);
    assert!(
        engine.errors().is_empty(),
        "unexpected errors: {:?}",
        engine.errors()
    );
    let lines = engine
        .output()
        .into_iter()
        .map(|record| record.text)
        .collect();
    (engine, lines)
}

/// A place with one anchored part for tween tests.
fn tween_place(source: &str) -> Dom {
    let dom = Dom::new(engine::PlaceClasses::default());
    let workspace = workspace(&dom);
    let part = make_part(&dom, &workspace, "Part");
    set(&part, "Position", Variant::Vector3(rbx_math::Vector3::ZERO));
    set(
        &part,
        "Color",
        Variant::Color3(rbx_math::Color3::new(0.2, 0.4, 0.6)),
    );
    let scripts = service(&dom, "ServerScriptService");
    make_script(&dom, &scripts, "TweenProbe", source);
    dom
}

const POSITION_TWEEN: &str = r#"
local part = workspace.Part
part.Position = Vector3.new(0, 0, 0)
local service = game:GetService("TweenService")
local info = TweenInfo.new(1, Enum.EasingStyle.Linear, Enum.EasingDirection.Out)
local tween = service:Create(part, info, { Position = Vector3.new(10, 0, 0) })
local completed = nil
tween.Completed:Connect(function(state)
    completed = state
end)
print("defaults", info.Time, info.RepeatCount, info.Reverses, info.DelayTime,
    info.EasingStyle == Enum.EasingStyle.Linear,
    math.abs(service:GetValue(0.5, Enum.EasingStyle.Quad, Enum.EasingDirection.Out) - 0.75) < 1e-5)
tween:Play()
local frame = 0
game:GetService("RunService").Heartbeat:Connect(function()
    frame += 1
    if frame == 30 then
        print("mid", math.abs(part.Position.X - 5) < 1e-4,
            tween.PlaybackState == Enum.PlaybackState.Playing, completed == nil)
    elseif frame == 60 then
        print("end", math.abs(part.Position.X - 10) < 1e-4,
            tween.PlaybackState == Enum.PlaybackState.Completed,
            completed == Enum.PlaybackState.Completed)
    end
end)
"#;

#[test]
fn position_tween_reaches_its_goal_and_completes() {
    let (_, lines) = run_place(tween_place(POSITION_TWEEN), 60);
    assert_eq!(
        lines,
        [
            "defaults 1 0 false 0 true true",
            "mid true true true",
            "end true true true"
        ]
    );
}

const COLOR_TWEEN: &str = r#"
local part = workspace.Part
part.Color = Color3.new(0.2, 0.4, 0.6)
local service = game:GetService("TweenService")
local tween = service:Create(part, TweenInfo.new(1, Enum.EasingStyle.Linear),
    { Color = Color3.new(1, 0.8, 0.2) })
tween:Play()
local frame = 0
game:GetService("RunService").Heartbeat:Connect(function()
    frame += 1
    if frame == 30 then
        local color = part.Color
        print("color", math.abs(color.R - 0.6) < 1e-4,
            math.abs(color.G - 0.6) < 1e-4, math.abs(color.B - 0.4) < 1e-4)
    end
end)
"#;

#[test]
fn color_tween_midpoint_matches_linear_interpolation() {
    let (_, lines) = run_place(tween_place(COLOR_TWEEN), 30);
    assert_eq!(lines, ["color true true true"]);
}

const PAUSE_CANCEL_TWEEN: &str = r#"
local part = workspace.Part
part.Position = Vector3.new(0, 0, 0)
local service = game:GetService("TweenService")
local tween = service:Create(part, TweenInfo.new(1, Enum.EasingStyle.Linear),
    { Position = Vector3.new(100, 0, 0) })
local completed = nil
tween.Completed:Connect(function(state) completed = state end)
tween:Play()
local frame = 0
game:GetService("RunService").Heartbeat:Connect(function()
    frame += 1
    if frame == 15 then
        tween:Pause()
        print("paused", tween.PlaybackState == Enum.PlaybackState.Paused,
            math.abs(part.Position.X - 25) < 1e-4, completed == nil)
    elseif frame == 45 then
        print("frozen", math.abs(part.Position.X - 25) < 1e-4,
            tween.PlaybackState == Enum.PlaybackState.Paused)
        tween:Play()
    elseif frame == 60 then
        print("resumed", math.abs(part.Position.X - 50) < 1e-4,
            tween.PlaybackState == Enum.PlaybackState.Playing)
        tween:Cancel()
        print("cancelled", tween.PlaybackState == Enum.PlaybackState.Cancelled,
            math.abs(part.Position.X - 50) < 1e-4,
            completed == Enum.PlaybackState.Cancelled)
    end
end)
"#;

#[test]
fn pause_freezes_and_cancel_keeps_the_current_value() {
    let (_, lines) = run_place(tween_place(PAUSE_CANCEL_TWEEN), 60);
    assert_eq!(
        lines,
        [
            "paused true true true",
            "frozen true true",
            "resumed true true",
            "cancelled true true true"
        ]
    );
}

const OVERLAPPING_TWEEN: &str = r#"
local part = workspace.Part
part.Position = Vector3.new(0, 0, 0)
local service = game:GetService("TweenService")
local info = TweenInfo.new(1, Enum.EasingStyle.Linear)
local first = service:Create(part, info, { Position = Vector3.new(100, 0, 0) })
local second = service:Create(part, info, { Position = Vector3.new(0, 0, 0) })
local first_completed = nil
first.Completed:Connect(function(state) first_completed = state end)
first:Play()
local frame = 0
game:GetService("RunService").Heartbeat:Connect(function()
    frame += 1
    if frame == 30 then
        second:Play()
        print("conflict", first.PlaybackState == Enum.PlaybackState.Cancelled,
            first_completed == Enum.PlaybackState.Cancelled,
            math.abs(part.Position.X - 50) < 1e-4)
    elseif frame == 60 then
        print("half", math.abs(part.Position.X - 25) < 1e-3,
            second.PlaybackState == Enum.PlaybackState.Playing)
    elseif frame == 90 then
        print("over", math.abs(part.Position.X) < 1e-3,
            second.PlaybackState == Enum.PlaybackState.Completed)
    end
end)
"#;

#[test]
fn overlapping_tween_cancels_the_older_one() {
    let (_, lines) = run_place(tween_place(OVERLAPPING_TWEEN), 90);
    assert_eq!(
        lines,
        [
            "conflict true true true",
            "half true true",
            "over true true"
        ]
    );
}

const ANIMATION: &str = r#"
local model = workspace.Rig
local animator = model.Animator
local animation = workspace.Anim
local track = animator:LoadAnimation(animation)
print("track", math.abs(track.Length - 1) < 1e-6, track.Looped == false,
    track.Priority == Enum.AnimationPriority.Movement)
local played = false
animator.AnimationPlayed:Connect(function(t) played = t == track end)
local stopped = false
local ended = false
track.Stopped:Connect(function() stopped = true end)
track.Ended:Connect(function() ended = true end)
track:Play(0, 1, 1)
print("playing", track.IsPlaying, played, track.TimePosition)
local frame = 0
game:GetService("RunService").Heartbeat:Connect(function()
    frame += 1
    if frame == 30 then
        print("pose", math.abs(track.TimePosition - 0.5) < 1e-3,
            track.IsPlaying, not stopped, not ended)
    elseif frame == 60 then
        print("done", math.abs(track.TimePosition - 1) < 1e-3,
            not track.IsPlaying, stopped, ended)
    end
end)
"#;

/// Builds the animation fixture: a two-part model with one Motor6D and a
/// locally authored `KeyframeSequence` child of the `Animation`.
fn animation_place(source: &str) -> (Dom, Instance, Instance) {
    let dom = Dom::new(engine::PlaceClasses::default());
    let workspace = workspace(&dom);
    let scripts = service(&dom, "ServerScriptService");

    let model = dom
        .new_instance_with_parent("Model", Some(&workspace))
        .expect("create Model");
    model.set_name("Rig").expect("name Model");
    let torso = make_part(&dom, &model, "Torso");
    set(&torso, "CFrame", Variant::CFrame(CFrame::IDENTITY));
    let right_arm = make_part(&dom, &model, "RightArm");
    set(&right_arm, "CFrame", Variant::CFrame(CFrame::IDENTITY));
    let motor = dom
        .new_instance_with_parent("Motor6D", Some(&torso))
        .expect("create Motor6D");
    motor.set_name("RightShoulder").expect("name Motor6D");
    set(&motor, "Part0", Variant::Ref(Some(torso.referent())));
    set(&motor, "Part1", Variant::Ref(Some(right_arm.referent())));
    set(&motor, "C0", Variant::CFrame(CFrame::IDENTITY));
    set(&motor, "C1", Variant::CFrame(CFrame::IDENTITY));
    set(&motor, "Transform", Variant::CFrame(CFrame::IDENTITY));
    let animator = dom
        .new_instance_with_parent("Animator", Some(&model))
        .expect("create Animator");
    animator.set_name("Animator").expect("name Animator");

    let animation = dom
        .new_instance_with_parent("Animation", Some(&workspace))
        .expect("create Animation");
    animation.set_name("Anim").expect("name Animation");
    set(
        &animation,
        "AnimationId",
        Variant::ContentId(Default::default()),
    );
    let sequence = dom
        .new_instance_with_parent("KeyframeSequence", Some(&animation))
        .expect("create KeyframeSequence");
    sequence.set_name("Clip").expect("name KeyframeSequence");
    set(&sequence, "Loop", Variant::Bool(false));
    set(&sequence, "Priority", Variant::Enum(EnumValue(1)));

    let first = dom
        .new_instance_with_parent("Keyframe", Some(&sequence))
        .expect("create Keyframe");
    first.set_name("Frame0").expect("name Keyframe");
    set(&first, "Time", Variant::Float32(0.0));
    let first_pose = dom
        .new_instance_with_parent("Pose", Some(&first))
        .expect("create Pose");
    first_pose.set_name("RightArm").expect("name Pose");
    set(&first_pose, "CFrame", Variant::CFrame(CFrame::IDENTITY));

    let second = dom
        .new_instance_with_parent("Keyframe", Some(&sequence))
        .expect("create Keyframe");
    second.set_name("Frame1").expect("name Keyframe");
    set(&second, "Time", Variant::Float32(1.0));
    let second_pose = dom
        .new_instance_with_parent("Pose", Some(&second))
        .expect("create Pose");
    second_pose.set_name("RightArm").expect("name Pose");
    set(
        &second_pose,
        "CFrame",
        Variant::CFrame(CFrame::angles(0.0, FRAC_PI_4 * 2.0, 0.0)),
    );

    make_script(&dom, &scripts, "AnimationProbe", source);
    (dom, motor, right_arm)
}

#[test]
fn non_looped_track_finishes_and_fires_stopped_and_ended() {
    let (dom, _, _) = animation_place(ANIMATION);
    let (_, lines) = run_place(dom, 60);
    assert_eq!(
        lines,
        [
            "track true true true",
            "playing true true 0",
            "pose true true true true",
            "done true true true true"
        ]
    );
}

#[test]
fn locally_authored_sequence_drives_the_joint() {
    let (dom, motor, right_arm) = animation_place(ANIMATION);
    let (_engine, lines) = run_place(dom, 30);
    assert_eq!(
        lines,
        [
            "track true true true",
            "playing true true 0",
            "pose true true true true"
        ]
    );
    let expected = CFrame::angles(0.0, FRAC_PI_4, 0.0);
    match motor.get_property("Transform") {
        Some(Variant::CFrame(transform)) => assert!(
            transform.fuzzy_eq_with(expected, 1e-3),
            "Motor6D.Transform: {transform:?}"
        ),
        other => panic!("Motor6D.Transform: {other:?}"),
    }
    match right_arm.get_property("CFrame") {
        Some(Variant::CFrame(cframe)) => assert!(
            cframe.fuzzy_eq_with(expected, 1e-3),
            "RightArm.CFrame: {cframe:?}"
        ),
        other => panic!("RightArm.CFrame: {other:?}"),
    }
    // The joint's rest arrangement is not touched.
    assert_eq!(
        motor.get_property("C0"),
        Some(Variant::CFrame(CFrame::IDENTITY))
    );
    assert_eq!(
        motor.get_property("C1"),
        Some(Variant::CFrame(CFrame::IDENTITY))
    );
}

const TRACK_STATE_MACHINE: &str = r#"
local track = workspace.Rig.Animator:LoadAnimation(workspace.Anim)
local stopped, ended = false, false
track.Stopped:Connect(function() stopped = true end)
track.Ended:Connect(function() ended = true end)
track:Play(0, 1, 1)
local frame = 0
game:GetService("RunService").Heartbeat:Connect(function()
    frame += 1
    if frame == 15 then
        track:AdjustSpeed(0)
        print("frozen", track.IsPlaying, math.abs(track.TimePosition - 0.25) < 0.03,
            track.Speed == 0)
    elseif frame == 30 then
        track:AdjustWeight(0.5, 0)
        print("weight", track.WeightTarget == 0.5, track.IsPlaying)
    elseif frame == 45 then
        track:Stop(0.5)
        print("stop", not track.IsPlaying, stopped, not ended, track.WeightTarget == 0)
    elseif frame == 90 then
        print("ended", ended, not track.IsPlaying)
    end
end)
"#;

#[test]
fn track_freezes_fades_and_ends_across_calls() {
    let (dom, _, _) = animation_place(TRACK_STATE_MACHINE);
    let (_, lines) = run_place(dom, 90);
    assert_eq!(
        lines,
        [
            "frozen true true true",
            "weight true true",
            "stop true true true true",
            "ended true true"
        ]
    );
}
