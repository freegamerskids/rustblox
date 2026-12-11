//! Live-script coverage for the instance lookup family, `WaitForChild` /
//! `WaitForDescendant`, the `Player` instance references and the
//! `StarterGui` copy.
//!
//! Every fixture runs the real in-process server/client [`Session`] and its
//! scheduler, so the waits are exercised against the same deferred, timer and
//! replication paths a place uses.

use player::engine::{self, GuiScene, MonospaceFontMetrics, Session};
use rbx_dom::{Dom, Instance};
use rbx_gui::{DrawCommand, Insets as GuiInsets, NodeId, Viewport as GuiViewport};
use rbx_math::Vector2;
use rbx_variant::{ProtectedString, Variant};

const DT: f64 = 1.0 / 60.0;

fn service(dom: &Dom, class: &str) -> Instance {
    dom.root()
        .get_service(class)
        .unwrap_or_else(|error| panic!("create {class}: {error}"))
        .unwrap_or_else(|| panic!("{class} is a service"))
}

fn make(dom: &Dom, class: &str, parent: &Instance, name: &str) -> Instance {
    let instance = dom
        .new_instance_with_parent(class, Some(parent))
        .unwrap_or_else(|error| panic!("create {class} {name}: {error}"));
    instance
        .set_name(name)
        .unwrap_or_else(|error| panic!("name {class} {name}: {error}"));
    instance
}

fn make_script(dom: &Dom, parent: &Instance, name: &str, class: &str, source: &str) {
    let script = make(dom, class, parent, name);
    script
        .load_property(
            "Source",
            Variant::ProtectedString(ProtectedString(source.to_owned())),
        )
        .unwrap_or_else(|error| panic!("source for {name}: {error}"));
}

fn make_session(dom: Dom, clients: usize, source: &str) -> Session {
    let starter_player = service(&dom, "StarterPlayer");
    let starter_scripts = make(
        &dom,
        "StarterPlayerScripts",
        &starter_player,
        "StarterPlayerScripts",
    );
    make_script(&dom, &starter_scripts, "Probe", "LocalScript", source);
    Session::new(dom, clients, DT).expect("session")
}

fn server_script_place(source: &str) -> Dom {
    let dom = Dom::new(engine::PlaceClasses::default());
    let server = service(&dom, "ServerScriptService");
    make_script(&dom, &server, "Probe", "Script", source);
    dom
}

fn players(dom: &Dom) -> Instance {
    service(dom, "Players")
}

fn player_named(dom: &Dom, name: &str) -> Instance {
    players(dom)
        .children()
        .into_iter()
        .find(|player| player.is_a("Player") && player.name() == name)
        .unwrap_or_else(|| panic!("player {name} in the replica"))
}

fn player_gui(player: &Instance) -> Instance {
    player
        .find_first_child_of_class("PlayerGui")
        .unwrap_or_else(|| panic!("{} has a PlayerGui", player.name()))
}

fn printed(session: &mut Session) -> Vec<String> {
    session
        .take_outputs()
        .into_iter()
        .map(|record| record.text)
        .collect()
}

fn assert_no_errors(session: &mut Session) {
    let errors = session.take_errors();
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
    let network = session.take_network_errors();
    assert!(network.is_empty(), "unexpected network errors: {network:?}");
}

/// One LocalScript that waits for its `PlayerGui`, builds a screen with a
/// frame and a text label, and parents the screen last.
const HUD_SCRIPT: &str = r#"
local Players = game:GetService("Players")
local player = Players.LocalPlayer
local playerGui = player:WaitForChild("PlayerGui")
local screen = Instance.new("ScreenGui")
screen.Name = "LiveHud"
local frame = Instance.new("Frame")
frame.Name = "Panel"
frame.Size = UDim2.fromOffset(160, 48)
frame.Parent = screen
local label = Instance.new("TextLabel")
label.Name = "Caption"
label.Text = "hello"
label.Size = UDim2.fromOffset(120, 16)
label.Parent = frame
screen.Parent = playerGui
print("hud", playerGui ~= nil, screen.Parent == playerGui)
"#;

#[test]
fn local_script_waits_for_player_gui_and_draws_the_created_gui() {
    let mut session = make_session(Dom::new(engine::PlaceClasses::default()), 1, HUD_SCRIPT);
    session.advance();
    session.advance();

    let dom = session.client(0).expect("client 1").context().dom();
    let player = player_named(&dom, "Player1");
    let gui = player_gui(&player);
    let screen = gui
        .find_first_child("LiveHud", false)
        .expect("the script created the ScreenGui");
    assert_eq!(screen.class_name(), "ScreenGui");
    let frame = screen
        .find_first_child("Panel", false)
        .expect("the script created the Frame");
    assert_eq!(frame.class_name(), "Frame");
    let label = frame
        .find_first_child("Caption", false)
        .expect("the script created the TextLabel");
    assert_eq!(label.class_name(), "TextLabel");

    let scene = GuiScene::from_dom(&dom);
    let layout = scene.layout(
        &GuiViewport::new(Vector2::new(800.0, 600.0), GuiInsets::default()),
        &MonospaceFontMetrics::default(),
    );
    assert!(
        layout.node(NodeId(frame.referent().get())).is_some(),
        "the frame is a laid-out node"
    );
    assert!(
        layout.node(NodeId(label.referent().get())).is_some(),
        "the text label is a laid-out node"
    );
    let draws = layout.draw_list();
    assert!(
        draws
            .commands
            .iter()
            .any(|command| matches!(command, DrawCommand::Rect(_))),
        "the frame paints a rectangle: {:?}",
        draws.commands
    );
    assert!(
        draws
            .commands
            .iter()
            .any(|command| matches!(command, DrawCommand::Text(_))),
        "the label paints text: {:?}",
        draws.commands
    );

    let lines = printed(&mut session);
    assert!(
        lines.iter().any(|line| line == "hud true true"),
        "expected the script probe line, got {lines:?}"
    );
    assert_no_errors(&mut session);
}

/// A server script waits for a child added by a delayed callback, then checks
/// the zero, positive and destroyed-instance timeout paths and the recursive
/// wait.
const WAIT_SCRIPT: &str = r#"
local Players = game:GetService("Players")
local player = Players:GetChildren()[1]

task.delay(0.05, function()
    local late = Instance.new("Folder")
    late.Name = "Late"
    late.Parent = player
end)

local found = player:WaitForChild("Late")
print("found", found ~= nil, found and found.Name == "Late")
print("existing", player:WaitForChild("Late") == found)
print("zero", player:WaitForChild("Zero", 0) == nil)
print("timeout", player:WaitForChild("Never", 0.05) == nil)

local doomed = Instance.new("Folder")
doomed.Name = "Doomed"
doomed.Parent = workspace
doomed:Destroy()
print("destroyed", doomed:WaitForChild("Anything", 0.05) == nil)

local container = Instance.new("Folder")
container.Name = "Container"
local nested = Instance.new("Folder")
nested.Name = "Deep"
nested.Parent = container
container.Parent = workspace
print("descendant", workspace:WaitForDescendant("Deep") == nested)
print("descendantTimeout", workspace:WaitForDescendant("Nowhere", 0.05) == nil)
"#;

#[test]
fn wait_for_child_wakes_on_late_children_and_times_out() {
    let mut session = make_session(server_script_place(WAIT_SCRIPT), 1, "task.wait(1)");
    // Run long enough for every 0.05 s timer and the delayed creation.
    session.run(30);
    let lines = printed(&mut session);
    let expected = [
        "found true true",
        "existing true",
        "zero true",
        "timeout true",
        "destroyed true",
        "descendant true",
        "descendantTimeout true",
    ];
    for line in expected {
        assert!(
            lines.iter().any(|candidate| candidate == line),
            "missing {line:?} in {lines:?}"
        );
    }
    assert_no_errors(&mut session);
}

/// Verifies the lookup family returns the documented instances in child
/// order.
const LOOKUP_SCRIPT: &str = r#"
local root = Instance.new("Folder")
root.Name = "QueryRoot"
local a = Instance.new("Folder")
a.Name = "A"
a.Parent = root
local b = Instance.new("Folder")
b.Name = "B"
b.Parent = root
local part = Instance.new("Part")
part.Name = "Part"
part.Parent = b

local children = root:GetChildren()
print("children", #children == 2, children[1] == a, children[2] == b)
print("find", root:FindFirstChild("A") == a,
    root:FindFirstChild("Part") == nil,
    root:FindFirstChild("Part", true) == part,
    root:FindFirstChild("Target") == nil)
print("class", root:FindFirstChildOfClass("Folder") == a,
    root:FindFirstChildOfClass("Part") == nil)
print("isa", root:FindFirstChildWhichIsA("Folder") == a,
    root:FindFirstChildWhichIsA("BasePart") == nil,
    root:FindFirstChildWhichIsA("BasePart", true) == part)
"#;

#[test]
fn lookup_methods_return_the_documented_instances() {
    let mut session = make_session(server_script_place(LOOKUP_SCRIPT), 1, "task.wait(1)");
    session.run(2);
    let lines = printed(&mut session);
    for line in [
        "children true true true",
        "find true true true true",
        "class true true",
        "isa true true true",
    ] {
        assert!(
            lines.iter().any(|candidate| candidate == line),
            "missing {line:?} in {lines:?}"
        );
    }
    assert_no_errors(&mut session);
}

/// The `Player` references are readable from a server script and
/// `Character` follows `CharacterAdded`.
const PLAYER_SCRIPT: &str = r#"
local Players = game:GetService("Players")
local player = Players:GetChildren()[1]
print("initial", player.Character == nil)
local gui = player.PlayerGui
print("gui", gui ~= nil, gui.ClassName == "PlayerGui",
    gui.Parent == player, player:FindFirstChild("PlayerGui") == gui)
local ok = pcall(function()
    player.PlayerGui = nil
end)
print("guiReadOnly", not ok)
local character = player.CharacterAdded:Wait()
print("character", player.Character == character,
    character.Name == player.Name, character.Parent == nil)
"#;

#[test]
fn player_gui_and_character_are_readable_and_character_follows_the_event() {
    let mut session = make_session(server_script_place(PLAYER_SCRIPT), 1, "task.wait(1)");
    session.run(3);
    let lines = printed(&mut session);
    let expected = [
        "initial true",
        "gui true true true true",
        "guiReadOnly true",
        "character true true true",
    ];
    for line in expected {
        assert!(
            lines.iter().any(|candidate| candidate == line),
            "missing {line:?} in {lines:?}"
        );
    }
    assert_no_errors(&mut session);
}

fn starter_gui_place() -> Dom {
    let dom = Dom::new(engine::PlaceClasses::default());
    let starter_gui = service(&dom, "StarterGui");
    let screen = make(&dom, "ScreenGui", &starter_gui, "Hud");
    let frame = make(&dom, "Frame", &screen, "Panel");
    frame
        .set_property(
            "Size",
            Variant::UDim2(rbx_math::UDim2::from_offset(100.0, 40.0)),
        )
        .expect("frame size");
    let label = make(&dom, "TextLabel", &frame, "Caption");
    label
        .set_property("Text", Variant::String("hi".to_owned()))
        .expect("label text");
    dom
}

#[test]
fn starter_gui_copies_into_each_players_player_gui() {
    let mut session = Session::new(starter_gui_place(), 2, DT).expect("session");
    let server_dom = session.server().context().dom();
    let mut screens = Vec::new();
    for name in ["Player1", "Player2"] {
        let player = player_named(&server_dom, name);
        let gui = player_gui(&player);
        assert_eq!(gui.class_name(), "PlayerGui");
        let screen = gui
            .find_first_child("Hud", false)
            .unwrap_or_else(|| panic!("{name} PlayerGui has the starter screen"));
        let frame = screen
            .find_first_child("Panel", false)
            .expect("the copied frame");
        assert_eq!(
            frame.get_property("Size"),
            Some(Variant::UDim2(rbx_math::UDim2::from_offset(100.0, 40.0)))
        );
        assert!(frame.find_first_child("Caption", false).is_some());
        screens.push(screen.referent());
    }
    assert_ne!(screens[0], screens[1], "players receive separate copies");

    for index in 0..2 {
        let name = format!("Player{}", index + 1);
        let dom = session.client(index).expect("client").context().dom();
        let player = player_named(&dom, &name);
        let gui = player_gui(&player);
        assert!(
            gui.find_first_child("Hud", false).is_some(),
            "{name} replica has the copied screen"
        );
    }

    // The first server frame loads the character, which clears and
    // repopulates `PlayerGui`; the copy must survive the spawn.
    session.advance();
    session.advance();
    let server_dom = session.server().context().dom();
    let player = player_named(&server_dom, "Player1");
    let gui = player_gui(&player);
    assert!(
        gui.find_first_child("Hud", false).is_some(),
        "PlayerGui is repopulated from StarterGui on spawn"
    );
    assert_no_errors(&mut session);
}
