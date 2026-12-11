//! Gamepad GUI-navigation tests through the player engine.
//!
//! Each fixture boots a client `LocalScript`, pushes normalized gamepad
//! `HostEvent` batches with [`Engine::push_input`], and asserts the selection
//! signals and the input-processed flags the script observes.

use player::engine::{Engine, GuiScene, MonospaceFontMetrics, PlaceClasses};
use rbx_dom::Dom;
use rbx_gui::{DrawCommand, Insets, NodeId, Viewport};
use rbx_input::{GamepadKind, HostEvent, HostGamepadAxis, HostGamepadButton};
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

fn connect_pad() -> HostEvent {
    HostEvent::GamepadConnected {
        slot: 1,
        kind: GamepadKind::Xbox,
    }
}

fn dpad(button: HostGamepadButton, down: bool) -> HostEvent {
    HostEvent::GamepadButton {
        slot: 1,
        button,
        value: if down { 1.0 } else { 0.0 },
    }
}

fn axis(axis: HostGamepadAxis, value: f32) -> HostEvent {
    HostEvent::GamepadAxis {
        slot: 1,
        axis,
        value,
    }
}

fn key(physical: rbx_input::HostKey, down: bool) -> HostEvent {
    HostEvent::Key {
        physical,
        state: if down {
            rbx_input::HostButtonState::Down
        } else {
            rbx_input::HostButtonState::Up
        },
        repeat: false,
    }
}

fn press(engine: &mut Engine, event: HostEvent) {
    engine.push_input(vec![event]);
    engine.advance(DT);
}

/// Splits one step's output into GUI selection lines and input-layer lines.
///
/// The two categories are ordered relative to each other only when the
/// synchronous GUI sink is installed; the assertions check each sequence
/// without depending on that.
fn split(engine: &mut Engine) -> (Vec<String>, Vec<String>) {
    let mut selection = Vec::new();
    let mut input = Vec::new();
    for line in lines(engine) {
        if line.starts_with("uis:") || line.starts_with("stick:") {
            input.push(line);
        } else {
            selection.push(line);
        }
    }
    (selection, input)
}

fn assert_events(engine: &mut Engine, selection: &[&str], input: &[&str]) {
    let (actual_selection, actual_input) = split(engine);
    let actual_selection: Vec<&str> = actual_selection.iter().map(String::as_str).collect();
    let actual_input: Vec<&str> = actual_input.iter().map(String::as_str).collect();
    assert_eq!(actual_selection, selection);
    assert_eq!(actual_input, input);
}

fn press_and_release(engine: &mut Engine, button: HostGamepadButton, expected: &[&str]) {
    press(engine, dpad(button, true));
    assert_eq!(lines(engine), expected);
    press(engine, dpad(button, false));
    assert_eq!(lines(engine), [] as [&str; 0]);
}

#[test]
fn dpad_moves_the_selection_across_a_grid() {
    let mut engine = client(
        r#"
local GuiService = game:GetService("GuiService")
GuiService.GuiNavigationEnabled = true

local screen = Instance.new("ScreenGui")
screen.Parent = game:GetService("StarterGui")

local function button(name, x, y)
    local b = Instance.new("TextButton")
    b.Name = name
    b.Size = UDim2.fromOffset(100, 50)
    b.Position = UDim2.fromOffset(x, y)
    b.Selectable = true
    b.Parent = screen
    b.SelectionGained:Connect(function(direction)
        print(name .. ":gained:" .. direction.Name)
    end)
    b.SelectionLost:Connect(function(direction)
        print(name .. ":lost:" .. direction.Name)
    end)
    return b
end

local a = button("a", 0, 0)
button("b", 200, 0)
button("c", 0, 100)
button("d", 200, 100)
GuiService.SelectedObject = a
print("selected:" .. GuiService.SelectedObject.Name)
"#,
    );
    assert_eq!(lines(&mut engine), ["a:gained:None", "selected:a"]);

    press(&mut engine, connect_pad());
    assert_eq!(lines(&mut engine), [] as [&str; 0]);

    press_and_release(
        &mut engine,
        HostGamepadButton::DPadRight,
        &["a:lost:Right", "b:gained:Right"],
    );
    press_and_release(
        &mut engine,
        HostGamepadButton::DPadDown,
        &["b:lost:Down", "d:gained:Down"],
    );
    press_and_release(
        &mut engine,
        HostGamepadButton::DPadLeft,
        &["d:lost:Left", "c:gained:Left"],
    );
    press_and_release(
        &mut engine,
        HostGamepadButton::DPadUp,
        &["c:lost:Up", "a:gained:Up"],
    );
}

#[test]
fn next_selection_overrides_win_over_the_spatial_neighbour() {
    let mut engine = client(
        r#"
local GuiService = game:GetService("GuiService")
GuiService.GuiNavigationEnabled = true

local screen = Instance.new("ScreenGui")
screen.Parent = game:GetService("StarterGui")
local function button(name, x)
    local b = Instance.new("TextButton")
    b.Name = name
    b.Size = UDim2.fromOffset(100, 50)
    b.Position = UDim2.fromOffset(x, 0)
    b.Selectable = true
    b.Parent = screen
    b.SelectionGained:Connect(function(direction)
        print(name .. ":gained:" .. direction.Name)
    end)
    b.SelectionLost:Connect(function(direction)
        print(name .. ":lost:" .. direction.Name)
    end)
    return b
end
local a = button("a", 0)
local b = button("b", 120)
local c = button("c", 300)
a.NextSelectionRight = c
GuiService.SelectedObject = a
"#,
    );
    let _ = lines(&mut engine);

    press(&mut engine, connect_pad());
    press_and_release(
        &mut engine,
        HostGamepadButton::DPadRight,
        &["a:lost:Right", "c:gained:Right"],
    );

    // Without the override, the spatial search skips a non-selectable
    // candidate in the middle.
    let b = find_descendant(&engine, "b").expect("button b");
    set(&b, "Selectable", Variant::Bool(false));
    press_and_release(
        &mut engine,
        HostGamepadButton::DPadLeft,
        &["c:lost:Left", "a:gained:Left"],
    );
    press_and_release(
        &mut engine,
        HostGamepadButton::DPadRight,
        &["a:lost:Right", "c:gained:Right"],
    );
}

#[test]
fn a_activates_the_selected_button_and_b_clears_it() {
    let mut engine = client(
        r#"
local GuiService = game:GetService("GuiService")
local UIS = game:GetService("UserInputService")
GuiService.GuiNavigationEnabled = true

local screen = Instance.new("ScreenGui")
screen.Parent = game:GetService("StarterGui")
local button = Instance.new("TextButton")
button.Name = "play"
button.Size = UDim2.fromOffset(100, 50)
button.Selectable = true
button.Parent = screen

local function selectedName()
    local selected = GuiService.SelectedObject
    return if selected then selected.Name else "nil"
end

button.SelectionGained:Connect(function(direction)
    print("gained:" .. direction.Name)
end)
button.SelectionLost:Connect(function(direction)
    print("lost:" .. direction.Name .. ":" .. selectedName())
end)
button.Activated:Connect(function(input, clickCount)
    print("activated:" .. input.UserInputType.Name .. ":" .. clickCount)
end)
UIS.InputBegan:Connect(function(input, processed)
    print("uis:" .. input.KeyCode.Name .. ":" .. tostring(processed))
end)
GuiService.SelectedObject = button
"#,
    );
    let _ = lines(&mut engine);

    press(&mut engine, connect_pad());
    press(&mut engine, dpad(HostGamepadButton::South, true));
    assert_events(
        &mut engine,
        &["activated:Gamepad1:0"],
        &["uis:ButtonA:true"],
    );
    press(&mut engine, dpad(HostGamepadButton::South, false));
    assert_events(&mut engine, &[], &[]);
    press(&mut engine, dpad(HostGamepadButton::East, true));
    assert_events(&mut engine, &["lost:None:nil"], &["uis:ButtonB:true"]);
    press(&mut engine, dpad(HostGamepadButton::East, false));
    assert_events(&mut engine, &[], &[]);
}

#[test]
fn navigation_is_off_while_gui_navigation_enabled_is_false() {
    let mut engine = client(
        r#"
local GuiService = game:GetService("GuiService")
local UIS = game:GetService("UserInputService")
GuiService.GuiNavigationEnabled = false

local screen = Instance.new("ScreenGui")
screen.Parent = game:GetService("StarterGui")
local a = Instance.new("TextButton")
a.Name = "a"
a.Size = UDim2.fromOffset(100, 50)
a.Selectable = true
a.Parent = screen
local b = Instance.new("TextButton")
b.Name = "b"
b.Size = UDim2.fromOffset(100, 50)
b.Position = UDim2.fromOffset(200, 0)
b.Selectable = true
b.Parent = screen

a.SelectionLost:Connect(function(direction)
    print("a:lost:" .. direction.Name)
end)
UIS.InputBegan:Connect(function(input, processed)
    print("uis:" .. input.KeyCode.Name .. ":" .. tostring(processed))
end)
GuiService.SelectedObject = a
"#,
    );
    let _ = lines(&mut engine);

    press(&mut engine, connect_pad());
    press(&mut engine, dpad(HostGamepadButton::DPadRight, true));
    assert_events(&mut engine, &[], &["uis:DPadRight:false"]);
    press(&mut engine, dpad(HostGamepadButton::DPadRight, false));
    assert_events(&mut engine, &[], &[]);
}

#[test]
fn auto_select_starts_from_the_lowest_selection_order() {
    let mut engine = client(
        r#"
local GuiService = game:GetService("GuiService")
local UIS = game:GetService("UserInputService")
GuiService.GuiNavigationEnabled = true
GuiService.AutoSelectGuiEnabled = true

local screen = Instance.new("ScreenGui")
screen.Parent = game:GetService("StarterGui")
local late = Instance.new("TextButton")
late.Name = "late"
late.Size = UDim2.fromOffset(100, 50)
late.Selectable = true
late.SelectionOrder = 10
late.Parent = screen
local early = Instance.new("TextButton")
early.Name = "early"
early.Size = UDim2.fromOffset(100, 50)
early.Position = UDim2.fromOffset(0, 100)
early.Selectable = true
early.SelectionOrder = 0
early.Parent = screen

late.SelectionGained:Connect(function(direction)
    print("late:gained:" .. direction.Name)
end)
early.SelectionGained:Connect(function(direction)
    print("early:gained:" .. direction.Name)
end)
UIS.InputBegan:Connect(function(input, processed)
    print("uis:" .. input.KeyCode.Name .. ":" .. tostring(processed))
end)
"#,
    );
    let _ = lines(&mut engine);

    press(&mut engine, connect_pad());
    press(&mut engine, dpad(HostGamepadButton::Select, true));
    assert_events(
        &mut engine,
        &["early:gained:None"],
        &["uis:ButtonSelect:true"],
    );
    press(&mut engine, dpad(HostGamepadButton::Select, false));
    assert_events(&mut engine, &[], &[]);

    // The Backslash key is the keyboard equivalent of the Select button.
    press(&mut engine, dpad(HostGamepadButton::East, true));
    let _ = split(&mut engine);
    press(&mut engine, dpad(HostGamepadButton::East, false));
    let _ = split(&mut engine);
    press(&mut engine, key(rbx_input::HostKey::Backslash, true));
    assert_events(&mut engine, &["early:gained:None"], &["uis:BackSlash:true"]);
    press(&mut engine, key(rbx_input::HostKey::Backslash, false));
    assert_events(&mut engine, &[], &[]);
}

#[test]
fn selection_group_stop_confines_and_escape_leaves() {
    let mut engine = client(
        r#"
local GuiService = game:GetService("GuiService")
GuiService.GuiNavigationEnabled = true

local screen = Instance.new("ScreenGui")
screen.Parent = game:GetService("StarterGui")
local group = Instance.new("Frame")
group.Name = "group"
group.Size = UDim2.fromOffset(300, 60)
group.Selectable = false
group.SelectionGroup = true
group.Parent = screen

local function button(name, parent, x)
    local b = Instance.new("TextButton")
    b.Name = name
    b.Size = UDim2.fromOffset(100, 50)
    b.Position = UDim2.fromOffset(x, 0)
    b.Selectable = true
    b.Parent = parent
    b.SelectionGained:Connect(function(direction)
        print(name .. ":gained:" .. direction.Name)
    end)
    b.SelectionLost:Connect(function(direction)
        print(name .. ":lost:" .. direction.Name)
    end)
    return b
end
button("g1", group, 0)
local g2 = button("g2", group, 150)
local outside = button("out", screen, 500)
GuiService.SelectedObject = g2
"#,
    );
    assert_eq!(lines(&mut engine), ["g2:gained:None"]);

    let group_instance = find_descendant(&engine, "group").expect("group frame");
    set(
        &group_instance,
        "SelectionBehaviorRight",
        Variant::Enum(rbx_variant::EnumValue(1)),
    );

    press(&mut engine, connect_pad());
    press_and_release(&mut engine, HostGamepadButton::DPadRight, &[]);

    set(
        &group_instance,
        "SelectionBehaviorRight",
        Variant::Enum(rbx_variant::EnumValue(0)),
    );
    press_and_release(
        &mut engine,
        HostGamepadButton::DPadRight,
        &["g2:lost:Right", "out:gained:Right"],
    );
}

#[test]
fn thumbstick_changes_move_the_selection_once_per_direction() {
    let mut engine = client(
        r#"
local GuiService = game:GetService("GuiService")
local UIS = game:GetService("UserInputService")
GuiService.GuiNavigationEnabled = true

local screen = Instance.new("ScreenGui")
screen.Parent = game:GetService("StarterGui")
local a = Instance.new("TextButton")
a.Name = "a"
a.Size = UDim2.fromOffset(100, 50)
a.Selectable = true
a.Parent = screen
local b = Instance.new("TextButton")
b.Name = "b"
b.Size = UDim2.fromOffset(100, 50)
b.Position = UDim2.fromOffset(200, 0)
b.Selectable = true
b.Parent = screen

a.SelectionLost:Connect(function(direction)
    print("a:lost:" .. direction.Name)
end)
b.SelectionGained:Connect(function(direction)
    print("b:gained:" .. direction.Name)
end)
a.SelectionGained:Connect(function(direction)
    print("a:gained:" .. direction.Name)
end)
UIS.InputChanged:Connect(function(input, processed)
    if input.KeyCode == Enum.KeyCode.Thumbstick1 then
        print("stick:" .. tostring(processed) .. ":" .. input.Position.X)
    end
end)
GuiService.SelectedObject = a
"#,
    );
    let _ = lines(&mut engine);

    press(&mut engine, connect_pad());
    press(&mut engine, axis(HostGamepadAxis::LeftX, 1.0));
    assert_events(
        &mut engine,
        &["a:lost:Right", "b:gained:Right"],
        &["stick:true:1"],
    );

    press(&mut engine, axis(HostGamepadAxis::LeftX, 0.5));
    assert_events(&mut engine, &[], &["stick:true:0.5"]);

    press(&mut engine, axis(HostGamepadAxis::LeftX, 0.0));
    assert_events(&mut engine, &[], &["stick:true:0"]);

    press(&mut engine, axis(HostGamepadAxis::LeftX, -1.0));
    assert_events(&mut engine, &["a:gained:Left"], &["stick:true:-1"]);
}

#[test]
fn the_selection_outline_is_one_stroke_command() {
    let mut engine = client(
        r#"
local GuiService = game:GetService("GuiService")
GuiService.GuiNavigationEnabled = true
local screen = Instance.new("ScreenGui")
screen.Parent = game:GetService("StarterGui")
local button = Instance.new("TextButton")
button.Name = "selected"
button.Size = UDim2.fromOffset(100, 50)
button.Position = UDim2.fromOffset(20, 30)
button.Selectable = true
button.Parent = screen
GuiService.SelectedObject = button
"#,
    );
    assert!(lines(&mut engine).iter().all(|line| !line.is_empty()));

    let button = find_descendant(&engine, "selected").expect("selected button");
    let node = NodeId(button.referent().get());
    let dom = engine.context().dom();
    let scene = GuiScene::from_dom(&dom);
    let viewport = Viewport::new(rbx_math::Vector2::new(1920.0, 1080.0), Insets::default());
    let font = MonospaceFontMetrics::default();
    let layout = scene.layout(&viewport, &font);
    let resolved = layout.node(node).expect("resolved button");

    let list = scene.draw_list_with_selection(&viewport, &font, Some(node));
    let count = list.commands.len();
    assert!(count >= 2);
    let DrawCommand::Stroke(stroke) = &list.commands[count - 1] else {
        panic!("last command is not the selection stroke");
    };
    assert!(matches!(&list.commands[count - 2], DrawCommand::Clip(_)));
    assert_eq!(
        stroke.inner.half_size,
        rbx_math::Vector2::new(
            resolved.absolute_size.x * 0.5,
            resolved.absolute_size.y * 0.5
        )
    );
    assert_eq!(
        stroke.outer.half_size - stroke.inner.half_size,
        rbx_math::Vector2::new(2.0, 2.0)
    );

    // Without a selection the list has no extra command.
    let plain = scene.draw_list(&viewport, &font);
    assert_eq!(plain.commands.len() + 2, count);
}

/// Finds the first descendant with `name` in the engine's tree.
fn find_descendant(engine: &Engine, name: &str) -> Option<rbx_dom::Instance> {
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
