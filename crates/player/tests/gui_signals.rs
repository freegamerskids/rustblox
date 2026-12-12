//! End-to-end GUI-object signal tests through the player engine.
//!
//! Each fixture boots a client `LocalScript` over a reflection-backed DOM,
//! pushes normalized `HostEvent` batches with [`Engine::push_input`], and
//! asserts the lines the script printed from the GUI class signals.

use player::engine::{Engine, PlaceClasses};
use rbx_dom::Dom;
use rbx_input::{HostButtonState, HostEvent, HostMouseButton};
use rbx_script::ScriptContextKind;
use rbx_variant::{ProtectedString, Variant};

const DT: f64 = 1.0 / 60.0;

fn set(instance: &rbx_dom::Instance, property: &str, value: Variant) {
    instance
        .load_property(property, value)
        .unwrap_or_else(|error| panic!("set {property}: {error}"));
}

fn client(source: &str) -> Engine {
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

fn key(physical: rbx_input::HostKey, down: bool) -> HostEvent {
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

fn move_to(x: f32, y: f32) -> HostEvent {
    HostEvent::CursorMove {
        x,
        y,
        dx: 0.0,
        dy: 0.0,
    }
}

fn mouse(button: HostMouseButton, state: HostButtonState) -> HostEvent {
    HostEvent::MouseButton { button, state }
}

#[test]
fn button_click_fires_the_spec_order_and_button_state() {
    let mut engine = client(
        r#"
local screen = Instance.new("ScreenGui")
screen.Parent = game:GetService("StarterGui")

local button = Instance.new("TextButton")
button.Size = UDim2.fromOffset(100, 50)
button.Position = UDim2.fromOffset(0, 0)
button.Parent = screen

local base = button.BackgroundColor3.R

button.MouseButton1Down:Connect(function(x, y)
    print("down:" .. x .. "," .. y .. ":" .. button.GuiState.Name
        .. ":" .. tostring(button.BackgroundColor3.R < base))
end)
button.MouseButton1Up:Connect(function(x, y)
    print("up:" .. x .. "," .. y .. ":" .. button.GuiState.Name
        .. ":" .. tostring(button.BackgroundColor3.R == base))
end)
button.MouseButton1Click:Connect(function()
    print("click")
end)
button.Activated:Connect(function(input, clickCount)
    print("activated:" .. input.UserInputType.Name .. ":" .. clickCount)
end)
button.InputBegan:Connect(function(input)
    print("input-began:" .. input.UserInputType.Name)
end)
button.InputEnded:Connect(function(input)
    print("input-ended:" .. input.UserInputType.Name)
end)
"#,
    );

    // The top bar now owns the first 40 logical pixels. Use the same inset as
    // the windowed frame driver and aim below it; the GUI-space position the
    // button reports is still (10, 10).
    let inset = engine.gui_inset();
    engine.set_gui_inset(inset);
    engine.push_input(vec![move_to(10.0, 10.0 + inset.y)]);
    engine.advance(DT);
    let _ = lines(&mut engine);

    engine.push_input(vec![mouse(HostMouseButton::Left, HostButtonState::Down)]);
    engine.advance(DT);
    assert_eq!(
        lines(&mut engine),
        ["down:10,10:Press:true", "input-began:MouseButton1"]
    );

    engine.push_input(vec![mouse(HostMouseButton::Left, HostButtonState::Up)]);
    engine.advance(DT);
    assert_eq!(
        lines(&mut engine),
        [
            "up:10,10:Hover:true",
            "input-ended:MouseButton1",
            "click",
            "activated:MouseButton1:0",
        ]
    );
}

#[test]
fn mouse_enter_leave_and_moved_follow_the_pointer() {
    let mut engine = client(
        r#"
local screen = Instance.new("ScreenGui")
screen.Parent = game:GetService("StarterGui")

local frame = Instance.new("Frame")
frame.Size = UDim2.fromOffset(100, 100)
frame.Position = UDim2.fromOffset(0, 0)
frame.Parent = screen

frame.MouseEnter:Connect(function(x, y)
    print("enter:" .. x .. "," .. y)
end)
frame.MouseLeave:Connect(function(x, y)
    print("leave:" .. x .. "," .. y)
end)
frame.MouseMoved:Connect(function(x, y)
    print("moved:" .. x .. "," .. y)
end)
"#,
    );

    engine.push_input(vec![move_to(10.0, 20.0)]);
    engine.advance(DT);
    assert_eq!(lines(&mut engine), ["enter:10,20", "moved:10,20"]);

    engine.push_input(vec![move_to(300.0, 300.0)]);
    engine.advance(DT);
    assert_eq!(lines(&mut engine), ["leave:300,300"]);
}

#[test]
fn text_box_focus_edits_text_and_releases_on_enter() {
    let mut engine = client(
        r#"
local screen = Instance.new("ScreenGui")
screen.Parent = game:GetService("StarterGui")

local box = Instance.new("TextBox")
box.Size = UDim2.fromOffset(200, 40)
box.Position = UDim2.fromOffset(0, 0)
box.Text = ""
box.Parent = screen

box.Focused:Connect(function()
    print("focused")
end)
box.FocusLost:Connect(function(enterPressed, cause)
    print("focus-lost:" .. tostring(enterPressed) .. ":" .. tostring(cause ~= nil)
        .. ":" .. box.Text)
end)
box.InputBegan:Connect(function(input)
    if input.UserInputType == Enum.UserInputType.Keyboard then
        print("key:" .. input.KeyCode.Name)
    end
end)
box:CaptureFocus()
print("captured:" .. tostring(box:IsFocused()))
"#,
    );
    assert_eq!(lines(&mut engine), ["focused", "captured:true"]);

    engine.push_input(vec![key(rbx_input::HostKey::KeyA, true)]);
    engine.advance(DT);
    assert_eq!(lines(&mut engine), ["key:A"]);

    engine.push_input(vec![key(rbx_input::HostKey::KeyA, false)]);
    engine.advance(DT);
    assert_eq!(lines(&mut engine), [] as [&str; 0]);

    engine.push_input(vec![key(rbx_input::HostKey::Enter, true)]);
    engine.advance(DT);
    assert_eq!(lines(&mut engine), ["key:Return", "focus-lost:true:true:a"]);

    engine.push_input(vec![key(rbx_input::HostKey::Enter, false)]);
    engine.advance(DT);
    assert_eq!(lines(&mut engine), [] as [&str; 0]);
}

#[test]
fn a_key_repeat_edits_a_text_box_without_firing_input_began() {
    let mut engine = client(
        r#"
local screen = Instance.new("ScreenGui")
screen.Parent = game:GetService("StarterGui")

local box = Instance.new("TextBox")
box.Name = "EditBox"
box.Size = UDim2.fromOffset(200, 40)
box.Position = UDim2.fromOffset(0, 0)
box.Text = "abc"
box.ClearTextOnFocus = false
box.Parent = screen
box:CaptureFocus()

box.InputBegan:Connect(function(input)
    if input.UserInputType == Enum.UserInputType.Keyboard then
        print("key:" .. input.KeyCode.Name)
    end
end)
"#,
    );
    assert_eq!(lines(&mut engine), [] as [&str; 0]);
    engine.push_input(vec![HostEvent::Key {
        physical: rbx_input::HostKey::Backspace,
        state: HostButtonState::Down,
        repeat: false,
    }]);
    engine.advance(DT);
    assert_eq!(lines(&mut engine), ["key:Backspace"]);
    let text_box = find_descendant_named(&engine, "EditBox").expect("text box");
    assert_eq!(
        text_box.get_property("Text"),
        Some(Variant::String("ab".to_owned()))
    );

    engine.push_input(vec![HostEvent::Key {
        physical: rbx_input::HostKey::Backspace,
        state: HostButtonState::Down,
        repeat: true,
    }]);
    engine.advance(DT);
    assert_eq!(lines(&mut engine), [] as [&str; 0]);
    assert_eq!(
        text_box.get_property("Text"),
        Some(Variant::String("a".to_owned()))
    );
}

#[test]
fn wheel_over_a_scrolling_frame_changes_canvas_position_and_clamps() {
    let mut engine = client(
        r#"
local screen = Instance.new("ScreenGui")
screen.Parent = game:GetService("StarterGui")

local frame = Instance.new("ScrollingFrame")
frame.Name = "PlaceScroll"
frame.Size = UDim2.fromOffset(200, 100)
frame.Position = UDim2.fromOffset(0, 0)
frame.CanvasSize = UDim2.fromOffset(0, 500)
frame.Parent = screen

frame.MouseWheelBackward:Connect(function(x, y)
    print("wheel-back:" .. x .. "," .. y)
end)

function check()
    print("canvas:" .. frame.CanvasPosition.X .. "," .. frame.CanvasPosition.Y)
end
"#,
    );
    let _ = lines(&mut engine);

    engine.push_input(vec![move_to(10.0, 10.0)]);
    engine.advance(DT);
    let _ = lines(&mut engine);

    engine.push_input(vec![HostEvent::Wheel { notches: -1.0 }]);
    engine.advance(DT);
    assert_eq!(lines(&mut engine), ["wheel-back:10,10"]);

    let frame = find_descendant_named(&engine, "PlaceScroll").expect("scrolling frame");
    let position = frame
        .get_property("CanvasPosition")
        .expect("canvas position was written");
    let Variant::Vector2(position) = position else {
        panic!("canvas position has the wrong type");
    };
    assert!(position.y > 0.0 && position.y <= 400.0, "{position:?}");

    engine.push_input(vec![HostEvent::Wheel { notches: -20.0 }]);
    engine.advance(DT);
    let frame = find_descendant_named(&engine, "PlaceScroll").expect("scrolling frame");
    let position = frame
        .get_property("CanvasPosition")
        .expect("canvas position was written");
    let Variant::Vector2(position) = position else {
        panic!("canvas position has the wrong type");
    };
    assert_eq!(position.y, 400.0);
}

#[test]
fn gui_service_selected_object_fires_the_selection_pair() {
    let mut engine = client(
        r#"
local GuiService = game:GetService("GuiService")
local screen = Instance.new("ScreenGui")
screen.Parent = game:GetService("StarterGui")

local first = Instance.new("Frame")
first.Parent = screen
local second = Instance.new("Frame")
second.Parent = screen

first.SelectionGained:Connect(function(direction)
    print("first-gained:" .. direction.Name)
end)
first.SelectionLost:Connect(function(direction)
    print("first-lost:" .. direction.Name)
end)
second.SelectionGained:Connect(function(direction)
    print("second-gained:" .. direction.Name)
end)
second.SelectionLost:Connect(function(direction)
    print("second-lost:" .. direction.Name)
end)

print("initial:" .. tostring(GuiService.SelectedObject))
GuiService.SelectedObject = first
print("first:" .. tostring(GuiService.SelectedObject == first))
GuiService.SelectedObject = second
GuiService.SelectedObject = nil
print("final:" .. tostring(GuiService.SelectedObject))
"#,
    );

    assert_eq!(
        lines(&mut engine),
        [
            "initial:nil",
            "first-gained:None",
            "first:true",
            "first-lost:None",
            "second-gained:None",
            "second-lost:None",
            "final:nil",
        ]
    );
}

/// Finds the first descendant with `class` in the engine's tree.
/// Finds one descendant by its instance name, which disambiguates the core
/// chat log's `ScrollingFrame` from a place frame of the same class.
fn find_descendant_named(engine: &Engine, name: &str) -> Option<rbx_dom::Instance> {
    fn walk(instance: &rbx_dom::Instance, name: &str) -> Option<rbx_dom::Instance> {
        if instance.name() == name {
            return Some(instance.clone());
        }
        for child in instance.children() {
            if let Some(found) = walk(&child, name) {
                return Some(found);
            }
        }
        None
    }
    walk(&engine.data_model(), name)
}

#[test]
fn the_host_writes_the_fullscreen_game_setting() {
    let mut engine = client("");
    assert_eq!(engine.user_game_setting_bool("Fullscreen"), Some(false));
    engine
        .set_user_game_setting("Fullscreen", Variant::Bool(true))
        .expect("fullscreen write");
    assert_eq!(engine.user_game_setting_bool("Fullscreen"), Some(true));
}
