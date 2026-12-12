//! End-to-end tests for the runtime-content script surface: curve sampling,
//! the deprecated `Camera` helpers and the legacy `Chat` wrappers.
//!
//! Each fixture runs one Luau script over a small place and asserts the printed
//! observations.

use player::engine::{self, Engine};
use rbx_dom::{Dom, Instance};
use rbx_script::ScriptContextKind;
use rbx_variant::{ProtectedString, Variant};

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

fn make_script(dom: &Dom, parent: &Instance, name: &str, source: &str, kind: ScriptContextKind) {
    let script = dom
        .new_instance_with_parent("Script", Some(parent))
        .expect("create Script");
    script.set_name(name).expect("name Script");
    let _ = script.set_property(
        "Source",
        Variant::ProtectedString(ProtectedString(source.to_owned())),
    );
    if kind == ScriptContextKind::Client {
        let _ = script.set_property("RunContext", Variant::Enum(rbx_variant::EnumValue(2)));
    }
}

fn run_place(dom: Dom, kind: ScriptContextKind, frames: u64) -> Vec<String> {
    let mut engine = Engine::new(dom, kind).expect("script host");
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

fn place(source: &str, kind: ScriptContextKind) -> Dom {
    let dom = Dom::new(engine::PlaceClasses::default());
    let _ = workspace(&dom);
    let scripts = service(&dom, "ServerScriptService");
    make_script(&dom, &scripts, "Probe", source, kind);
    dom
}

const CURVES: &str = r#"
local function near(a, b)
    return math.abs(a - b) < 1e-4
end
local f = Instance.new("FloatCurve")
print("empty", f.Length, f:GetValueAtTime(0.5) == nil)
local first = f:InsertKey(FloatCurveKey.new(0, 0, Enum.KeyInterpolationMode.Linear))
local second = f:InsertKey(FloatCurveKey.new(1, 10, Enum.KeyInterpolationMode.Linear))
print("insert", first[1], first[2], second[1], second[2], f.Length)
print("linear", near(f:GetValueAtTime(0.25), 2.5), near(f:GetValueAtTime(0.5), 5))
local indices = f:GetKeyIndicesAtTime(0.5)
print("indices", indices[1], indices[2])
local atKey = f:GetKeyIndicesAtTime(1)
print("atkey", atKey[1], atKey[2])
print("ends", near(f:GetValueAtTime(-1), 0), near(f:GetValueAtTime(2), 10))
print("copy", f:GetKeyAtIndex(2).Value, f:GetKeys()[1].Time)
print("remove", f:RemoveKeyAtIndex(2), f.Length)
local cubic = Instance.new("FloatCurve")
cubic:SetKeys({
    FloatCurveKey.new(0, 0, Enum.KeyInterpolationMode.Cubic),
    FloatCurveKey.new(1, 10, Enum.KeyInterpolationMode.Cubic),
})
print("cubic", near(cubic:GetValueAtTime(0.5), 5), near(cubic:GetValueAtTime(0.25), 1.5625))
local value = Instance.new("ValueCurve")
print("valueempty", value:GetValueAtTime(0) == nil, value.ValueType)
value:InsertKey(ValueCurveKey.new(0, 0, Enum.KeyInterpolationMode.Linear))
value:InsertKey(ValueCurveKey.new(1, 10, Enum.KeyInterpolationMode.Linear))
print("value", near(value:GetValueAtTime(0.5), 5), value.ValueType)
local mixed = value:InsertKeyValue(2, "text")
print("mixed", mixed[1], mixed[2], value.Length)
local rotation = Instance.new("RotationCurve")
rotation:InsertKey(RotationCurveKey.new(0, CFrame.identity, Enum.KeyInterpolationMode.Linear))
rotation:InsertKey(RotationCurveKey.new(
    1, CFrame.Angles(0, math.rad(90), 0), Enum.KeyInterpolationMode.Linear))
local mid = rotation:GetValueAtTime(0.5)
local expected = CFrame.Angles(0, math.rad(45), 0)
print("rotation", (mid.LookVector - expected.LookVector).Magnitude < 1e-3)
print("rotationempty", Instance.new("RotationCurve"):GetValueAtTime(0) == CFrame.identity)
local markers = Instance.new("MarkerCurve")
print("markers", markers.Length, #markers:GetMarkers())
local added = markers:InsertMarkerAtTime(0.5, "hit")
local replaced = markers:InsertMarkerAtTime(0.5, "hit2")
print("marker", added[1], added[2], replaced[1], markers:GetMarkerAtIndex(1).Value)
print("markerremove", markers:RemoveMarkerAtIndex(1), markers.Length)
"#;

#[test]
fn curves_sample_and_reject_mixed_types() {
    let lines = run_place(
        place(CURVES, ScriptContextKind::Server),
        ScriptContextKind::Server,
        2,
    );
    assert_eq!(
        lines,
        [
            "empty 0 true",
            "insert true 1 true 2 2",
            "linear true true",
            "indices 1 2",
            "atkey 2 2",
            "ends true true",
            "copy 10 0",
            "remove 1 1",
            "cubic true true",
            "valueempty true Nil",
            "value true number",
            "mixed false -1 2",
            "rotation true",
            "rotationempty true",
            "markers 0 0",
            "marker true 1 false hit2",
            "markerremove 1 0",
        ]
    );
}

const CAMERA: &str = r#"
local cam = Instance.new("Camera")
cam.CameraType = Enum.CameraType.Scriptable
cam.CFrame = CFrame.lookAt(Vector3.new(0, 10, 10), Vector3.new(0, 0, 0))
cam.Focus = CFrame.new(0, 0, 0)
cam.FieldOfView = 70
cam.Parent = workspace
print("speed", cam:GetPanSpeed(), cam:GetTiltSpeed())
cam:SetRoll(math.rad(30))
print("roll", math.abs(cam:GetRoll() - math.rad(30)) < 1e-5)
local render = cam:GetRenderCFrame()
print("render", (render.UpVector - cam.CFrame.UpVector).Magnitude > 0.1)
local before = cam.CFrame.Position
cam:PanUnits(1)
local after = cam.CFrame.Position
print("pan", math.abs(before.Magnitude - after.Magnitude) < 1e-3,
    math.abs(before.X - after.X) > 1, math.abs(before.Z - after.Z) > 1)
local constrained = cam:TiltUnits(15)
print("tilt", constrained)
cam.CFrame = CFrame.lookAt(Vector3.new(0, 0, 10), Vector3.new(0, 0, 0))
cam:ZoomToExtents(CFrame.new(0, 0, 0), Vector3.new(10, 10, 10))
local onscreen = true
for _, corner in {
    Vector3.new(5, 5, 3), Vector3.new(-5, -5, -3),
    Vector3.new(5, -5, 3), Vector3.new(-5, 5, -3),
} do
    local _, visible = cam:WorldToViewportPoint(corner)
    onscreen = onscreen and visible
end
print("zoom", onscreen)
local wall = Instance.new("Part")
wall.Anchored = true
wall.Size = Vector3.new(4, 4, 4)
wall.Position = Vector3.new(0, 0, 5)
wall.Parent = workspace
cam.CFrame = CFrame.lookAt(Vector3.new(0, 0, 10), Vector3.new(0, 0, 0))
cam.Focus = CFrame.new(0, 0, 0)
local blocking = cam:GetPartsObscuringTarget({Vector3.new(0, 0, 0)}, {})
print("obscure", #blocking, blocking[1] == wall)
local ignored = cam:GetPartsObscuringTarget({Vector3.new(0, 0, 0)}, {wall})
print("ignored", #ignored)
print("cutoff", math.abs(cam:GetLargestCutoffDistance({}) - 7) < 0.2)
local finished = false
cam.InterpolationFinished:Connect(function()
    finished = true
end)
cam:Interpolate(CFrame.new(0, 0, 20), CFrame.new(0, 0, 0), 0.5)
local frame = 0
game:GetService("RunService").Heartbeat:Connect(function()
    frame += 1
    if frame == 45 then
        print("interpolate", finished,
            (cam.CFrame.Position - Vector3.new(0, 0, 20)).Magnitude < 1e-3)
    end
end)
"#;

#[test]
fn camera_helpers_move_and_report() {
    let lines = run_place(
        place(CAMERA, ScriptContextKind::Client),
        ScriptContextKind::Client,
        45,
    );
    assert_eq!(
        lines,
        [
            "speed 0 0",
            "roll true",
            "render true",
            "pan true true true",
            "tilt true",
            "zoom true",
            "obscure 1 true",
            "ignored 0",
            "cutoff true",
            "interpolate true true",
        ]
    );
}

const CHAT: &str = r#"
local Chat = game:GetService("Chat")
local part = Instance.new("Part")
part.Name = "Speaker"
part.Anchored = true
part.Parent = workspace
local chatted = nil
Chat.Chatted:Connect(function(speaker, message, color)
    chatted = speaker.Name .. ":" .. message .. ":" .. color.Name
end)
Chat:Chat(part, "hello")
print("chatted", chatted)
print("filter", Chat:FilterStringAsync("hello", nil, nil))
local received = nil
Chat:RegisterChatCallback(Enum.ChatCallbackType.OnCreatingChatWindow, function()
    return { A = 1 }
end)
local settings = Chat:InvokeChatCallback(Enum.ChatCallbackType.OnCreatingChatWindow)
print("callback", settings.A)
print("canchat", Chat:CanUserChatAsync(1))
"#;

#[test]
fn legacy_chat_wraps_text_chat() {
    let lines = run_place(
        place(CHAT, ScriptContextKind::Client),
        ScriptContextKind::Client,
        2,
    );
    assert_eq!(
        lines,
        [
            "chatted Speaker:hello:Blue",
            "filter hello",
            "callback 1",
            "canchat true"
        ]
    );
}
