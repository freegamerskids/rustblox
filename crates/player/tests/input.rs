//! End-to-end input tests through the player engine.
//!
//! Each fixture boots a client `LocalScript` over a reflection-backed DOM,
//! pushes normalized `HostEvent` batches with [`Engine::push_input`], and
//! asserts the lines the script printed from engine signals.

use player::engine::{Engine, PlaceClasses};
use rbx_dom::Dom;
use rbx_input::{HostButtonState, HostEvent, HostKey, HostMouseButton};
use rbx_script::ScriptContextKind;
use rbx_variant::{EnumValue, ProtectedString, Variant};

const DT: f64 = 1.0 / 60.0;

fn set(instance: &rbx_dom::Instance, property: &str, value: Variant) {
    instance
        .load_property(property, value)
        .unwrap_or_else(|error| panic!("set {property}: {error}"));
}

/// Builds a client engine whose `LocalScript` runs from a root `PlayerScripts`
/// container. `StarterGui` is the GUI root the fixtures use.
fn client(source: &str) -> Engine {
    client_configured(source, |_| {})
}

fn client_configured(source: &str, configure: impl FnOnce(&Dom)) -> Engine {
    let dom = Dom::new(PlaceClasses::default());
    let root = dom.root();
    let player_scripts = dom
        .create_for_load("PlayerScripts")
        .expect("PlayerScripts is loadable");
    player_scripts
        .set_parent(Some(&root))
        .expect("PlayerScripts is parentable");
    let script = dom
        .new_instance_with_parent("LocalScript", Some(&player_scripts))
        .expect("create LocalScript");
    script.set_name("Client").expect("name LocalScript");
    set(
        &script,
        "Source",
        Variant::ProtectedString(ProtectedString(source.to_owned())),
    );
    configure(&dom);
    let mut engine = Engine::new(dom, ScriptContextKind::Client).expect("client engine");
    engine.boot();
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
    engine
}

fn lines(engine: &mut Engine) -> Vec<String> {
    engine
        .take_output()
        .into_iter()
        .map(|record| record.text)
        .collect()
}

fn key(physical: HostKey, down: bool) -> HostEvent {
    HostEvent::Key {
        physical,
        state: if down {
            HostButtonState::Down
        } else {
            HostButtonState::Up
        },
        repeat: false,
    }
}

#[test]
fn cas_stack_order_pass_and_sink_match_the_spec_vector() {
    let mut engine = client(
        r#"
local CAS = game:GetService("ContextActionService")
local UIS = game:GetService("UserInputService")

local function make(name, result)
    return function(_, state)
        print(name .. ":" .. state.Name)
        return result
    end
end

CAS:BindAction("mediumPass", make("mediumPass", Enum.ContextActionResult.Pass), false, Enum.KeyCode.F)
CAS:BindAction("mediumSink", make("mediumSink", Enum.ContextActionResult.Sink), false, Enum.KeyCode.F)
CAS:BindActionAtPriority("highPass", make("highPass", Enum.ContextActionResult.Pass), false, 3000, Enum.KeyCode.F)
CAS:BindActionAtPriority("lowSink", make("lowSink", Enum.ContextActionResult.Sink), false, 1000, Enum.KeyCode.F)

CAS:BindAction("lifoOld", make("lifoOld", Enum.ContextActionResult.Sink), false, Enum.KeyCode.G)
CAS:BindAction("lifoNew", make("lifoNew", Enum.ContextActionResult.Sink), false, Enum.KeyCode.G)

CAS:BindActionAtPriority("highOld", make("highOld", Enum.ContextActionResult.Pass), false, 3000, Enum.KeyCode.H)
CAS:BindAction("mediumNew", make("mediumNew", Enum.ContextActionResult.Sink), false, Enum.KeyCode.H)

CAS:UnbindAction("lifoOld")
local info = CAS:GetAllBoundActionInfo()
local count = 0
for _ in info do
    count = count + 1
end
print("bindings:" .. count)
local high = info["highPass"]
print("info:" .. tostring(high.priorityLevel) .. ":" .. #high.inputTypes
    .. ":" .. tostring(high.createTouchButton) .. ":" .. tostring(high.stackOrder))

CAS:BindActivate(Enum.UserInputType.Keyboard, Enum.KeyCode.Q)
CAS:UnbindActivate(Enum.UserInputType.Keyboard, Enum.KeyCode.Q)
print("button:" .. tostring(CAS:GetButton("mediumPass") == nil))
CAS:SetTitle("mediumPass", "Go")
CAS:SetImage("mediumPass", "rbxassetid://1")
CAS:SetDescription("mediumPass", "desc")
CAS:SetPosition("mediumPass", UDim2.new(0, 1, 0, 2))
print("button:" .. tostring(CAS:GetButton("mediumPass") == nil))

UIS.InputBegan:Connect(function(input, processed)
    print("began:" .. input.KeyCode.Name .. ":" .. tostring(processed))
end)
UIS.InputEnded:Connect(function(input, processed)
    print("ended:" .. input.KeyCode.Name .. ":" .. tostring(processed))
end)
"#,
    );
    assert_eq!(
        lines(&mut engine),
        [
            "bindings:7",
            "info:3000:1:false:2",
            "button:true",
            "button:true"
        ]
    );

    engine.push_input(vec![key(HostKey::KeyF, true)]);
    engine.advance(DT);
    assert_eq!(
        lines(&mut engine),
        ["highPass:Begin", "mediumSink:Begin", "began:F:true"]
    );

    engine.push_input(vec![key(HostKey::KeyG, true)]);
    engine.advance(DT);
    assert_eq!(lines(&mut engine), ["lifoNew:Begin", "began:G:true"]);

    engine.push_input(vec![key(HostKey::KeyH, true)]);
    engine.advance(DT);
    assert_eq!(
        lines(&mut engine),
        ["highOld:Begin", "mediumNew:Begin", "began:H:true"]
    );

    // Participants receive the matching release so Begin/End stay paired.
    engine.push_input(vec![key(HostKey::KeyF, false)]);
    engine.advance(DT);
    assert_eq!(
        lines(&mut engine),
        ["highPass:End", "mediumSink:End", "ended:F:true"]
    );
}

#[test]
fn gui_button_activate_sink_blocks_cas_and_marks_processed() {
    let mut engine = client(
        r#"
local CAS = game:GetService("ContextActionService")
local UIS = game:GetService("UserInputService")

local screen = Instance.new("ScreenGui")
screen.Parent = game:GetService("StarterGui")
local button = Instance.new("TextButton")
button.Size = UDim2.fromOffset(100, 50)
button.Position = UDim2.fromOffset(0, 0)
button.Parent = screen

CAS:BindAction("mouse", function(_, state)
    print("cas:" .. state.Name)
    return Enum.ContextActionResult.Sink
end, false, Enum.UserInputType.MouseButton1)
UIS.InputBegan:Connect(function(input, processed)
    print("began:" .. input.UserInputType.Name .. ":" .. tostring(processed))
end)
UIS.InputEnded:Connect(function(input, processed)
    print("ended:" .. input.UserInputType.Name .. ":" .. tostring(processed))
end)
"#,
    );

    engine.push_input(vec![HostEvent::CursorMove {
        x: 10.0,
        y: 10.0,
        dx: 0.0,
        dy: 0.0,
    }]);
    engine.advance(DT);
    assert_eq!(lines(&mut engine), [] as [&str; 0]);

    engine.push_input(vec![HostEvent::MouseButton {
        button: HostMouseButton::Left,
        state: HostButtonState::Down,
    }]);
    engine.advance(DT);
    assert_eq!(lines(&mut engine), ["began:MouseButton1:true"]);

    engine.push_input(vec![HostEvent::MouseButton {
        button: HostMouseButton::Left,
        state: HostButtonState::Up,
    }]);
    engine.advance(DT);
    assert_eq!(lines(&mut engine), ["ended:MouseButton1:true"]);
}

#[test]
fn input_object_identity_is_shared_across_phases() {
    let mut engine = client(
        r#"
local UIS = game:GetService("UserInputService")
local first = nil

UIS.InputBegan:Connect(function(input)
    if first == nil then
        first = input
    end
    print("began:" .. input.KeyCode.Name .. ":" .. tostring(input == first))
    input:GetPropertyChangedSignal("UserInputState"):Connect(function()
        print("state-changed:" .. input.UserInputState.Name)
    end)
end)
UIS.InputEnded:Connect(function(input)
    print("ended:" .. input.KeyCode.Name .. ":" .. tostring(input == first))
end)
"#,
    );

    engine.push_input(vec![key(HostKey::KeyA, true)]);
    engine.advance(DT);
    assert_eq!(lines(&mut engine), ["began:A:true"]);

    engine.push_input(vec![key(HostKey::KeyA, false)]);
    engine.advance(DT);
    assert_eq!(lines(&mut engine), ["state-changed:End", "ended:A:true"]);
}

#[test]
fn last_input_type_and_preferred_input_track_the_device() {
    let mut engine = client(
        r#"
local UIS = game:GetService("UserInputService")

UIS.LastInputTypeChanged:Connect(function(kind)
    print("last:" .. kind.Name)
end)
UIS:GetPropertyChangedSignal("PreferredInput"):Connect(function()
    print("preferred:" .. UIS.PreferredInput.Name)
end)
print("initial:" .. UIS:GetLastInputType().Name .. ":" .. UIS.PreferredInput.Name)
"#,
    );
    assert_eq!(lines(&mut engine), ["initial:None:KeyboardAndMouse"]);

    engine.push_input(vec![
        HostEvent::Touch {
            id: 1,
            phase: rbx_input::HostTouchPhase::Start,
            x: 10.0,
            y: 10.0,
        },
        HostEvent::Touch {
            id: 1,
            phase: rbx_input::HostTouchPhase::End,
            x: 10.0,
            y: 10.0,
        },
    ]);
    engine.advance(DT);
    assert_eq!(lines(&mut engine), ["last:Touch", "preferred:Touch"]);

    engine.push_input(vec![HostEvent::CursorMove {
        x: 10.0,
        y: 10.0,
        dx: 1.0,
        dy: 0.0,
    }]);
    engine.advance(DT);
    assert_eq!(
        lines(&mut engine),
        ["last:MouseMovement", "preferred:KeyboardAndMouse"]
    );
}

#[test]
fn mouse_queries_and_properties_follow_the_engine_state() {
    let mut engine = client(
        r#"
local UIS = game:GetService("UserInputService")

print("icon:" .. tostring(UIS.MouseIconEnabled)
    .. ":" .. tostring(UIS.MouseDeltaSensitivity))
UIS.MouseIconEnabled = false
UIS.MouseBehavior = Enum.MouseBehavior.LockCenter
UIS.MouseDeltaSensitivity = 2
print("icon2:" .. tostring(UIS.MouseIconEnabled)
    .. ":" .. tostring(UIS.MouseDeltaSensitivity)
    .. ":" .. UIS.MouseBehavior.Name)

UIS.InputBegan:Connect(function(input)
    print("began:" .. input.KeyCode.Name .. ":"
        .. tostring(UIS:IsKeyDown(Enum.KeyCode.A))
        .. ":" .. #UIS:GetKeysPressed())
end)
UIS.InputEnded:Connect(function(input)
    print("ended:" .. input.KeyCode.Name .. ":"
        .. tostring(UIS:IsKeyDown(Enum.KeyCode.A))
        .. ":" .. #UIS:GetKeysPressed())
end)
UIS.InputChanged:Connect(function(input)
    if input.UserInputType == Enum.UserInputType.MouseMovement then
        local delta = UIS:GetMouseDelta()
        print("move:" .. string.format("%.0f", delta.X)
            .. ":" .. string.format("%.0f", delta.Y))
    end
end)
"#,
    );
    assert_eq!(
        lines(&mut engine),
        ["icon:true:1", "icon2:false:2:LockCenter"]
    );

    engine.push_input(vec![key(HostKey::KeyA, true)]);
    engine.advance(DT);
    assert_eq!(lines(&mut engine), ["began:A:true:1"]);

    engine.push_input(vec![HostEvent::CursorMove {
        x: 100.0,
        y: 100.0,
        dx: 5.0,
        dy: 3.0,
    }]);
    engine.advance(DT);
    assert_eq!(lines(&mut engine), ["move:10:6"]);

    engine.push_input(vec![key(HostKey::KeyA, false)]);
    engine.advance(DT);
    assert_eq!(lines(&mut engine), ["ended:A:false:0"]);
}

#[test]
fn touch_positions_are_in_gui_space_and_object_is_live() {
    let mut engine = client(
        r#"
local UIS = game:GetService("UserInputService")
local first = nil

UIS.InputBegan:Connect(function(input)
    first = input
    print("began:" .. string.format("%.0f", input.Position.X) .. ","
        .. string.format("%.0f", input.Position.Y))
    input:GetPropertyChangedSignal("Position"):Connect(function()
        print("moved:" .. string.format("%.0f", input.Position.X) .. ","
            .. string.format("%.0f", input.Position.Y))
    end)
end)
UIS.TouchStarted:Connect(function(touch, processed)
    print("touch-started:" .. tostring(touch == first) .. ":" .. tostring(processed))
end)
UIS.InputChanged:Connect(function(input)
    print("changed:" .. tostring(input == first)
        .. ":" .. string.format("%.0f", input.Delta.X)
        .. "," .. string.format("%.0f", input.Delta.Y))
end)
UIS.TouchMoved:Connect(function(_, processed)
    print("touch-moved:" .. tostring(processed))
end)
UIS.InputEnded:Connect(function(input)
    print("ended:" .. tostring(input == first))
end)
UIS.TouchEnded:Connect(function(_, processed)
    print("touch-ended:" .. tostring(processed))
end)
"#,
    );

    engine.push_input(vec![HostEvent::Touch {
        id: 7,
        phase: rbx_input::HostTouchPhase::Start,
        x: 100.0,
        y: 100.0,
    }]);
    engine.advance(DT);
    assert_eq!(
        lines(&mut engine),
        ["began:100,100", "touch-started:true:false"]
    );

    engine.push_input(vec![HostEvent::Touch {
        id: 7,
        phase: rbx_input::HostTouchPhase::Move,
        x: 120.0,
        y: 130.0,
    }]);
    engine.advance(DT);
    assert_eq!(
        lines(&mut engine),
        ["moved:120,130", "changed:true:20,30", "touch-moved:false"]
    );

    engine.push_input(vec![HostEvent::Touch {
        id: 7,
        phase: rbx_input::HostTouchPhase::End,
        x: 120.0,
        y: 130.0,
    }]);
    engine.advance(DT);
    assert_eq!(lines(&mut engine), ["ended:true", "touch-ended:false"]);
}

#[test]
fn a_completed_tap_fires_touch_tap_after_touch_ended() {
    let mut engine = client(
        r#"
local UIS = game:GetService("UserInputService")

UIS.TouchStarted:Connect(function(_, processed)
    print("started:" .. tostring(processed))
end)
UIS.TouchEnded:Connect(function(_, processed)
    print("ended:" .. tostring(processed))
end)
UIS.TouchTap:Connect(function(positions, processed)
    print("tap:" .. #positions .. ":" .. tostring(processed))
end)
"#,
    );

    engine.push_input(vec![
        HostEvent::Touch {
            id: 1,
            phase: rbx_input::HostTouchPhase::Start,
            x: 300.0,
            y: 400.0,
        },
        HostEvent::Touch {
            id: 1,
            phase: rbx_input::HostTouchPhase::End,
            x: 300.0,
            y: 400.0,
        },
    ]);
    engine.advance(DT);
    assert_eq!(
        lines(&mut engine),
        ["started:false", "ended:false", "tap:1:false"]
    );
}

#[test]
fn gamepad_connection_buttons_and_queries_are_exposed() {
    let mut engine = client(
        r#"
local UIS = game:GetService("UserInputService")

UIS.GamepadConnected:Connect(function(pad)
    print("connected:" .. pad.Name .. ":" .. #UIS:GetConnectedGamepads())
end)
UIS.GamepadDisconnected:Connect(function(pad)
    print("disconnected:" .. pad.Name .. ":" .. #UIS:GetConnectedGamepads())
end)
UIS.InputBegan:Connect(function(input)
    print("began:" .. input.KeyCode.Name .. ":"
        .. input.UserInputType.Name .. ":"
        .. tostring(UIS:IsGamepadButtonDown(input.UserInputType, input.KeyCode)))
end)
UIS.InputEnded:Connect(function(input)
    print("ended:" .. input.KeyCode.Name .. ":"
        .. tostring(UIS:IsGamepadButtonDown(input.UserInputType, input.KeyCode)))
end)
"#,
    );

    engine.push_input(vec![
        HostEvent::GamepadConnected {
            slot: 1,
            kind: rbx_input::GamepadKind::Xbox,
        },
        HostEvent::GamepadButton {
            slot: 1,
            button: rbx_input::HostGamepadButton::South,
            value: 1.0,
        },
    ]);
    engine.advance(DT);
    assert_eq!(
        lines(&mut engine),
        ["connected:Gamepad1:1", "began:ButtonA:Gamepad1:true"]
    );

    engine.push_input(vec![HostEvent::GamepadButton {
        slot: 1,
        button: rbx_input::HostGamepadButton::South,
        value: 0.0,
    }]);
    engine.advance(DT);
    assert_eq!(lines(&mut engine), ["ended:ButtonA:false"]);

    engine.push_input(vec![HostEvent::GamepadDisconnected { slot: 1 }]);
    engine.advance(DT);
    assert_eq!(lines(&mut engine), ["disconnected:Gamepad1:0"]);
}

#[test]
fn deferred_signals_observe_the_live_input_object() {
    let source = r#"
local UIS = game:GetService("UserInputService")

UIS.InputBegan:Connect(function(input, processed)
    print("Began handler:state=" .. input.UserInputState.Name
        .. ":gpe=" .. tostring(processed))
end)
UIS.InputEnded:Connect(function(input, processed)
    print("End handler:state=" .. input.UserInputState.Name
        .. ":gpe=" .. tostring(processed))
end)
"#;
    let mut engine = client_configured(source, |dom| {
        let workspace = dom
            .root()
            .get_service("Workspace")
            .expect("Workspace exists")
            .expect("Workspace is a service");
        workspace
            .load_property("SignalBehavior", Variant::Enum(EnumValue(2)))
            .expect("SignalBehavior is scriptable for the host");
    });

    engine.push_input(vec![
        HostEvent::CursorMove {
            x: 100.0,
            y: 100.0,
            dx: 0.0,
            dy: 0.0,
        },
        HostEvent::MouseButton {
            button: HostMouseButton::Left,
            state: HostButtonState::Down,
        },
        HostEvent::MouseButton {
            button: HostMouseButton::Left,
            state: HostButtonState::Up,
        },
    ]);
    engine.advance(DT);
    assert_eq!(
        lines(&mut engine),
        [
            "Began handler:state=End:gpe=false",
            "End handler:state=End:gpe=false",
        ]
    );
}

#[test]
fn focus_loss_cancels_reports_the_held_objects() {
    let mut engine = client(
        r#"
local CAS = game:GetService("ContextActionService")
local UIS = game:GetService("UserInputService")

CAS:BindAction("F", function(_, state)
    print("CAS.F:" .. state.Name)
    return Enum.ContextActionResult.Sink
end, false, Enum.KeyCode.F)
UIS.InputEnded:Connect(function(input, processed)
    print("UIS.End:" .. input.UserInputType.Name .. ":"
        .. input.UserInputState.Name .. ":" .. tostring(processed))
end)
UIS.WindowFocusReleased:Connect(function()
    print("WindowFocusReleased:keys=" .. #UIS:GetKeysPressed()
        .. ":mouse=" .. #UIS:GetMouseButtonsPressed())
end)
UIS.WindowFocused:Connect(function()
    print("WindowFocused")
end)
"#,
    );

    engine.push_input(vec![
        key(HostKey::KeyF, true),
        HostEvent::MouseButton {
            button: HostMouseButton::Left,
            state: HostButtonState::Down,
        },
        HostEvent::WindowFocus { focused: false },
        HostEvent::WindowFocus { focused: true },
    ]);
    engine.advance(DT);
    assert_eq!(
        lines(&mut engine),
        [
            "CAS.F:Begin",
            "CAS.F:Cancel",
            "UIS.End:Keyboard:Cancel:true",
            "UIS.End:MouseButton1:Cancel:false",
            "WindowFocusReleased:keys=0:mouse=0",
            "WindowFocused",
        ]
    );

    // The physical release after focus regain reaches no layer.
    engine.push_input(vec![key(HostKey::KeyF, false)]);
    engine.advance(DT);
    assert_eq!(lines(&mut engine), [] as [&str; 0]);
}

#[test]
fn v2_gui_cas_uis_interleaving_vector() {
    let mut engine = client(
        r#"
local UIS = game:GetService("UserInputService")
local CAS = game:GetService("ContextActionService")

local screen = Instance.new("ScreenGui")
screen.Parent = game:GetService("StarterGui")

local frame = Instance.new("Frame")
frame.Size = UDim2.fromOffset(400, 400)
frame.Position = UDim2.fromOffset(0, 0)
frame.InputSink = Enum.InputSink.None
frame.Parent = screen

local button = Instance.new("TextButton")
button.Size = UDim2.fromOffset(100, 50)
button.Position = UDim2.fromOffset(400, 0)
button.Parent = screen

frame.InputBegan:Connect(function(input)
    print("frame.InputBegan:" .. input.UserInputType.Name)
end)
frame.InputChanged:Connect(function(input)
    print("frame.InputChanged:" .. input.UserInputType.Name)
end)
frame.InputEnded:Connect(function(input)
    print("frame.InputEnded:" .. input.UserInputType.Name)
end)
button.InputBegan:Connect(function(input)
    print("button.InputBegan:" .. input.UserInputType.Name)
end)
button.InputEnded:Connect(function(input)
    print("button.InputEnded:" .. input.UserInputType.Name)
end)
button.MouseButton1Click:Connect(function()
    print("button.MouseButton1Click")
end)
button.Activated:Connect(function()
    print("button.Activated")
end)

CAS:BindAction("MouseAction", function(_, state)
    print("CAS:" .. state.Name)
    return Enum.ContextActionResult.Sink
end, false, Enum.UserInputType.MouseButton1)

UIS.InputBegan:Connect(function(_, processed)
    print("UIS.InputBegan:" .. tostring(processed))
end)
UIS.InputChanged:Connect(function(_, processed)
    print("UIS.InputChanged:" .. tostring(processed))
end)
UIS.InputEnded:Connect(function(_, processed)
    print("UIS.InputEnded:" .. tostring(processed))
end)
"#,
    );

    let batches = [
        vec![HostEvent::CursorMove {
            x: 50.0,
            y: 50.0,
            dx: 0.0,
            dy: 0.0,
        }],
        vec![HostEvent::MouseButton {
            button: HostMouseButton::Left,
            state: HostButtonState::Down,
        }],
        vec![HostEvent::MouseButton {
            button: HostMouseButton::Left,
            state: HostButtonState::Up,
        }],
        vec![HostEvent::CursorMove {
            x: 450.0,
            y: 25.0,
            dx: 400.0,
            dy: -25.0,
        }],
        vec![HostEvent::MouseButton {
            button: HostMouseButton::Left,
            state: HostButtonState::Down,
        }],
        vec![HostEvent::MouseButton {
            button: HostMouseButton::Left,
            state: HostButtonState::Up,
        }],
    ];
    let expected = [
        vec!["frame.InputChanged:MouseMovement", "UIS.InputChanged:false"],
        vec![
            "frame.InputBegan:MouseButton1",
            "CAS:Begin",
            "UIS.InputBegan:true",
        ],
        vec![
            "frame.InputEnded:MouseButton1",
            "CAS:End",
            "UIS.InputEnded:true",
        ],
        vec!["UIS.InputChanged:false"],
        vec!["button.InputBegan:MouseButton1", "UIS.InputBegan:true"],
        vec![
            "button.InputEnded:MouseButton1",
            "button.MouseButton1Click",
            "button.Activated",
            "UIS.InputEnded:true",
        ],
    ];
    for (events, expected_lines) in batches.into_iter().zip(expected) {
        engine.push_input(events);
        engine.advance(DT);
        assert_eq!(lines(&mut engine), expected_lines);
    }
}
