//! Behavioural tests for the Luau `PlayerModule` installed by the client boot.
//!
//! The module is a normal `PlayerScripts` ModuleScript; these tests exercise it
//! through a real `Session` so its script-visible calls reach the same input,
//! character and camera providers a windowed client uses.

use player::engine::{self, Session};
use rbx_dom::{Dom, Instance};
use rbx_input::{HostButtonState, HostEvent, HostKey, HostMouseButton};
use rbx_math::{CFrame, Vector2, Vector3};
use rbx_variant::{ProtectedString, Variant};

const DT: f64 = 1.0 / 240.0;
const EPS: f32 = 1.0e-3;

fn set(instance: &Instance, property: &str, value: Variant) {
    instance
        .load_property(property, value)
        .unwrap_or_else(|error| panic!("set {property}: {error}"));
}

fn service(dom: &Dom, class: &str) -> Instance {
    dom.root()
        .get_service(class)
        .unwrap_or_else(|error| panic!("create {class}: {error}"))
        .unwrap_or_else(|| panic!("{class} is a service"))
}

fn make_script(dom: &Dom, parent: &Instance, name: &str, source: &str) -> Instance {
    let script = dom
        .new_instance_with_parent("LocalScript", Some(parent))
        .unwrap_or_else(|error| panic!("create {name}: {error}"));
    script
        .set_name(name)
        .unwrap_or_else(|error| panic!("name {name}: {error}"));
    script
        .load_property(
            "Source",
            Variant::ProtectedString(ProtectedString(source.to_owned())),
        )
        .unwrap_or_else(|error| panic!("source for {name}: {error}"));
    script
}

fn add_floor(dom: &Dom) {
    let workspace = service(dom, "Workspace");
    let floor = dom.create_for_load("Part").unwrap();
    set(&floor, "Name", Variant::String("Floor".to_owned()));
    set(&floor, "Anchored", Variant::Bool(true));
    set(
        &floor,
        "Size",
        Variant::Vector3(Vector3::new(500.0, 1.0, 500.0)),
    );
    set(
        &floor,
        "CFrame",
        Variant::CFrame(CFrame::new(0.0, -0.5, 0.0)),
    );
    floor.set_parent(Some(&workspace)).unwrap();
}

fn add_spawn(dom: &Dom) {
    let workspace = service(dom, "Workspace");
    let spawn = dom.create_for_load("SpawnLocation").unwrap();
    set(&spawn, "Name", Variant::String("Spawn".to_owned()));
    set(&spawn, "Neutral", Variant::Bool(true));
    set(
        &spawn,
        "Size",
        Variant::Vector3(Vector3::new(1.0, 1.0, 1.0)),
    );
    set(
        &spawn,
        "CFrame",
        Variant::CFrame(CFrame::new(0.0, 0.5, 0.0)),
    );
    spawn.set_parent(Some(&workspace)).unwrap();
}

/// A place with a floor, spawn point and `StarterPlayer` service.
fn base_place() -> Dom {
    let dom = Dom::new(engine::PlaceClasses::default());
    add_floor(&dom);
    add_spawn(&dom);
    let _ = service(&dom, "StarterPlayer");
    dom
}

/// A place with a floor and spawn point, optionally with the default player
/// scripts requested.
fn place(create_default_module: bool, probe: Option<&str>) -> Dom {
    let dom = base_place();
    let starter = service(&dom, "StarterPlayer");
    set(
        &starter,
        "CreateDefaultPlayerModule",
        Variant::Bool(create_default_module),
    );
    engine::install_player_module_template(&dom).expect("inject PlayerModule");
    if let Some(source) = probe {
        let starter_scripts = starter
            .find_first_child_of_class("StarterPlayerScripts")
            .expect("the injection created StarterPlayerScripts");
        make_script(&dom, &starter_scripts, "Probe", source);
    }
    dom
}

fn player_of(dom: &Dom, name: &str) -> Instance {
    service(dom, "Players")
        .find_first_child(name, false)
        .unwrap_or_else(|| panic!("{name} is not in Players"))
}

fn player_scripts(dom: &Dom, name: &str) -> Instance {
    player_of(dom, name)
        .find_first_child_of_class("PlayerScripts")
        .unwrap_or_else(|| panic!("{name} has no PlayerScripts"))
}

fn character_of(dom: &Dom, name: &str) -> Instance {
    let player = player_of(dom, name);
    match player.get_property("Character") {
        Some(Variant::Ref(Some(referent))) => dom
            .instance(referent)
            .unwrap_or_else(|| panic!("{name}'s character is destroyed")),
        other => panic!("{name}.Character = {other:?}"),
    }
}

fn root_of(character: &Instance) -> Instance {
    character
        .find_first_child("HumanoidRootPart", false)
        .unwrap_or_else(|| panic!("{} has no HumanoidRootPart", character.name()))
}

fn position(part: &Instance) -> Vector3 {
    match part.get_property("CFrame") {
        Some(Variant::CFrame(cframe)) => cframe.position(),
        other => panic!("CFrame = {other:?}"),
    }
}

fn horizontal(value: Vector3) -> Vector3 {
    Vector3::new(value.x, 0.0, value.z)
}

fn key(state: HostButtonState, physical: HostKey) -> HostEvent {
    HostEvent::Key {
        physical,
        state,
        repeat: false,
    }
}

fn outputs(session: &mut Session) -> Vec<String> {
    session
        .take_outputs()
        .into_iter()
        .map(|record| record.text)
        .collect()
}

fn camera_of(engine: &player::engine::Engine) -> Instance {
    let workspace = engine
        .context()
        .dom()
        .root()
        .get_service("Workspace")
        .unwrap()
        .unwrap();
    let referent = match workspace.get_property("CurrentCamera") {
        Some(Variant::Ref(Some(referent))) => referent,
        other => panic!("CurrentCamera = {other:?}"),
    };
    engine.context().dom().instance(referent).unwrap()
}

const SURFACE_PROBE: &str = r#"
local Players = game:GetService("Players")
local RunService = game:GetService("RunService")
local module = require(Players.LocalPlayer.PlayerScripts:WaitForChild("PlayerModule"))
local controls = module:GetControls()
local cameras = module:GetCameras()
local click = module:GetClickToMoveController()
print("module",
    type(module.GetControls) == "function",
    type(module.GetCameras) == "function",
    type(module.GetClickToMoveController) == "function")
print("controls",
    type(controls.Enable) == "function",
    type(controls.Disable) == "function",
    type(controls.GetMoveVector) == "function",
    type(controls.GetFocusedDirection) == "function",
    type(controls.Select) == "function",
    type(controls.Deselect) == "function",
    type(controls.Move) == "function",
    type(controls.Jump) == "function",
    type(controls.GetButtonState) == "function",
    type(controls.SetButtonState) == "function")
print("cameras",
    cameras:GetActiveCamera() ~= nil,
    cameras:GetCameraType() == Enum.CameraType.Custom,
    type(cameras.GetZoom) == "function",
    type(cameras.SetZoom) == "function",
    type(cameras.GetZoomDistance) == "function",
    type(cameras.SetCameraType) == "function",
    type(cameras.SetCameraSubject) == "function")
print("click", click.ClickToMoveEnabled == false)
click:Enable()
print("click-enabled", click.ClickToMoveEnabled == true)
click:Disable()
print("click-disabled", click.ClickToMoveEnabled == false)
print("button", controls:GetButtonState("Jump") == false)
controls:SetButtonState("Jump", true)
print("button-set", controls:GetButtonState("Jump") == true)
controls:SetButtonState("Jump", false)
print("select", controls:Select("Keyboard"), controls:Deselect())
print("move", controls:GetMoveVector().Magnitude == 0)
print("zoom", cameras:GetZoom() == 12.5 and cameras:GetZoomDistance() > 0)
cameras:SetZoom(20)
print("zoom-set", cameras:GetZoom() == 20 and cameras:GetZoomDistance() == 20)

local reported = false
local function report()
    if reported then
        return
    end
    local character = Players.LocalPlayer.Character
    if character == nil then
        return
    end
    local humanoid = character:FindFirstChildOfClass("Humanoid")
    if humanoid == nil then
        return
    end
    reported = true
    cameras:SetCameraSubject(humanoid)
    print("subject", cameras:GetCameraSubject() == humanoid)
    print("type", cameras.CameraType == Enum.CameraType.Custom)
    controls:Move(Vector3.new(1, 0, 0))
    print("helper-move", humanoid.MoveDirection.Magnitude > 0.9)
    controls:Jump()
    print("helper-jump", humanoid.Jump == true)
end
report()
RunService.RenderStepped:Connect(report)
"#;

#[test]
fn require_exposes_the_three_controllers() {
    let mut session = Session::new(place(true, Some(SURFACE_PROBE)), 1, DT).expect("session");
    session.run(60);
    let lines = outputs(&mut session);
    let errors = session.take_errors();
    for expected in [
        "module true true true",
        "controls true true true true true true true true true true",
        "cameras true true true true true true true",
        "click true",
        "click-enabled true",
        "click-disabled true",
        "button true",
        "button-set true",
        "select true true",
        "move true",
        "zoom true",
        "zoom-set true",
        "subject true",
        "type true",
        "helper-move true",
        "helper-jump true",
    ] {
        assert!(
            lines.iter().any(|line| line == expected),
            "missing {expected:?} in {lines:?}; errors: {errors:?}"
        );
    }
    assert!(
        errors.is_empty(),
        "the PlayerModule probe raised an error: {errors:?}"
    );

    let client = session.client(0).expect("client 1");
    assert!(client.player_module_installed());
    assert!(client.player_module_script().is_some());
    assert!(client.player_scripts_loader().is_some());
    assert!(!client.native_player_controls_active());
    let client_dom = client.context().dom().clone();
    let scripts = player_scripts(&client_dom, "Player1");
    assert!(
        scripts
            .find_first_child("PlayerModule", false)
            .is_some_and(|script| script.class_name() == "ModuleScript"),
        "PlayerModule is a ModuleScript in PlayerScripts"
    );
    assert!(
        scripts
            .find_first_child("PlayerScriptsLoader", false)
            .is_some_and(|script| script.class_name() == "LocalScript"),
        "PlayerScriptsLoader is a LocalScript in PlayerScripts"
    );
}

#[test]
fn w_moves_the_character_through_the_scripted_controls() {
    let mut session = Session::new(place(true, None), 1, DT).expect("session");
    session.run(240);
    let server_dom = session.server().context().dom().clone();
    let server_root = root_of(&character_of(&server_dom, "Player1"));

    session
        .client_mut(0)
        .expect("client")
        .push_input(vec![key(HostButtonState::Down, HostKey::KeyW)]);
    session.run(3);
    let start = position(&server_root);
    session.run(60);
    let moved = horizontal(position(&server_root) - start);
    assert!(
        (moved.magnitude() - 4.0).abs() < 0.02,
        "W moved the scripted character {moved:?}, expected about 4 studs"
    );
    let errors = session.take_errors();
    assert!(
        errors.is_empty(),
        "the scripted controls raised an error: {errors:#?}"
    );
}

#[test]
fn typing_in_chat_does_not_move_the_character() {
    let mut session = Session::new(place(true, None), 1, DT).expect("session");
    session.run(240);
    let server_dom = session.server().context().dom().clone();
    let server_root = root_of(&character_of(&server_dom, "Player1"));
    let client_dom = session.client(0).expect("client").context().dom().clone();
    let core = rbx_coregui::core_gui_root(&client_dom).expect("CoreGui is installed");
    let chat = core
        .find_first_child("CoreChat", false)
        .expect("chat ScreenGui");
    assert_eq!(chat.get_property("Enabled"), Some(Variant::Bool(false)));

    session
        .client_mut(0)
        .expect("client")
        .push_input(vec![key(HostButtonState::Down, HostKey::Enter)]);
    session.advance();
    session
        .client_mut(0)
        .expect("client")
        .push_input(vec![key(HostButtonState::Up, HostKey::Enter)]);
    session.advance();
    assert_eq!(
        chat.get_property("Enabled"),
        Some(Variant::Bool(true)),
        "Return opens the chat panel"
    );

    let start = position(&server_root);
    session
        .client_mut(0)
        .expect("client")
        .push_input(vec![key(HostButtonState::Down, HostKey::KeyW)]);
    session.run(60);
    let moved = horizontal(position(&server_root) - start);
    assert!(
        moved.magnitude() < 1.0e-3,
        "typing W into chat moved the character {moved:?}"
    );
    session
        .client_mut(0)
        .expect("client")
        .push_input(vec![key(HostButtonState::Up, HostKey::KeyW)]);
    session.run(2);

    let client_dom = session.client(0).expect("client").context().dom().clone();
    let chat = rbx_coregui::core_gui_root(&client_dom)
        .expect("CoreGui")
        .find_first_child("CoreChat", false)
        .expect("chat ScreenGui");
    let input = chat
        .descendants()
        .into_iter()
        .find(|candidate| candidate.name() == "ChatInput")
        .expect("chat input");
    assert_eq!(
        input.get_property("Text"),
        Some(Variant::String("w".to_owned())),
        "the key went into the chat input"
    );
    let errors = session.take_errors();
    assert!(errors.is_empty(), "chat focus raised an error: {errors:#?}");
}

const DISABLE_PROBE: &str = r#"
local Players = game:GetService("Players")
local controls = require(Players.LocalPlayer.PlayerScripts:WaitForChild("PlayerModule")):GetControls()
controls:Disable()
print("disabled", controls:GetMoveVector().Magnitude == 0)
"#;

#[test]
fn disabling_the_controls_stops_movement() {
    let mut session = Session::new(place(true, Some(DISABLE_PROBE)), 1, DT).expect("session");
    session.run(240);
    let lines = outputs(&mut session);
    assert!(
        lines.iter().any(|line| line == "disabled true"),
        "missing disabled line in {lines:?}"
    );

    let server_dom = session.server().context().dom().clone();
    let server_root = root_of(&character_of(&server_dom, "Player1"));
    let start = position(&server_root);
    session
        .client_mut(0)
        .expect("client")
        .push_input(vec![key(HostButtonState::Down, HostKey::KeyW)]);
    session.run(120);
    let moved = horizontal(position(&server_root) - start);
    assert!(
        moved.magnitude() < 0.25,
        "disabled controls still moved the character {moved:?}"
    );
    let errors = session.take_errors();
    assert!(
        errors.is_empty(),
        "the disabled controls raised an error: {errors:#?}"
    );
}

const SCRIPTED_CAMERA_PROBE: &str = r#"
local Players = game:GetService("Players")
local cameras = require(Players.LocalPlayer.PlayerScripts:WaitForChild("PlayerModule")):GetCameras()
cameras:SetCameraType(Enum.CameraType.Scriptable)
local camera = cameras:GetActiveCamera()
camera.CFrame = CFrame.lookAt(Vector3.new(20, 30, 40), Vector3.new(0, 0, 0))
print("scripted", camera.CameraType == Enum.CameraType.Scriptable)
"#;

#[test]
fn a_scripted_camera_survives_the_default_cameras() {
    let mut session =
        Session::new(place(true, Some(SCRIPTED_CAMERA_PROBE)), 1, DT).expect("session");
    session.run(60);
    let lines = outputs(&mut session);
    assert!(
        lines.iter().any(|line| line == "scripted true"),
        "missing scripted camera line in {lines:?}"
    );
    let client = session.client(0).expect("client 1");
    let camera = camera_of(client);
    let cframe = match camera.get_property("CFrame") {
        Some(Variant::CFrame(cframe)) => cframe,
        other => panic!("camera CFrame = {other:?}"),
    };
    assert!(
        (cframe.position() - Vector3::new(20.0, 30.0, 40.0)).magnitude() < EPS,
        "the default camera overwrote the scripted CFrame: {:?}",
        cframe.position()
    );
    assert!(matches!(
        camera.get_property("CameraType"),
        Some(Variant::Enum(value)) if value.0 == 6
    ));
    assert!(
        session.take_errors().is_empty(),
        "the scripted camera raised an error"
    );
}

#[test]
fn the_default_camera_follows_the_local_humanoid() {
    let mut session = Session::new(place(true, None), 1, DT).expect("session");
    session.run(120);
    let client = session.client(0).expect("client 1");
    let client_dom = client.context().dom().clone();
    let character = character_of(&client_dom, "Player1");
    let humanoid = character
        .find_first_child_of_class("Humanoid")
        .expect("Humanoid");
    let camera = camera_of(client);
    assert_eq!(
        camera.get_property("CameraSubject"),
        Some(Variant::Ref(Some(humanoid.referent()))),
        "the default camera targets the local Humanoid"
    );
    let cframe = match camera.get_property("CFrame") {
        Some(Variant::CFrame(cframe)) => cframe,
        other => panic!("camera CFrame = {other:?}"),
    };
    let root_position = position(&root_of(&character));
    let distance = (cframe.position() - root_position).magnitude();
    assert!(
        (1.0..=20.0).contains(&distance),
        "the default camera is {distance} studs from the character"
    );
    let errors = session.take_errors();
    assert!(
        errors.is_empty(),
        "the default camera raised an error: {errors:#?}"
    );
}

#[test]
fn create_default_player_module_false_keeps_the_native_controller() {
    let mut session = Session::new(place(false, None), 1, DT).expect("session");
    let client = session.client(0).expect("client 1");
    assert!(!client.player_module_installed());
    assert!(client.native_player_controls_active());
    let client_dom = client.context().dom().clone();
    let scripts = player_scripts(&client_dom, "Player1");
    assert!(
        scripts.find_first_child("PlayerModule", false).is_none(),
        "CreateDefaultPlayerModule=false must not add a PlayerModule"
    );

    session.run(240);
    let server_dom = session.server().context().dom().clone();
    let server_root = root_of(&character_of(&server_dom, "Player1"));
    session
        .client_mut(0)
        .expect("client")
        .push_input(vec![key(HostButtonState::Down, HostKey::KeyW)]);
    session.run(3);
    let start = position(&server_root);
    session.run(60);
    let moved = horizontal(position(&server_root) - start);
    assert!(
        (moved.magnitude() - 4.0).abs() < 0.05,
        "the native controller moved {moved:?}, expected about 4 studs"
    );
}

#[test]
fn a_client_can_request_the_scripted_module_directly() {
    let dom = base_place();
    let session = Session::with_content_and_setups(
        dom,
        1,
        DT,
        None,
        |_| {},
        |client| client.set_scripted_player_module(true),
    )
    .expect("session");
    let client = session.client(0).expect("client 1");
    assert!(client.player_module_installed());
    assert!(client.player_module_created());
    assert!(!client.native_player_controls_active());
}

const CAMERA_MODES_PROBE: &str = r#"
local Players = game:GetService("Players")
local cameras = require(Players.LocalPlayer.PlayerScripts:WaitForChild("PlayerModule")):GetCameras()
task.spawn(function()
    for _, cameraType in ipairs({
        Enum.CameraType.Attach,
        Enum.CameraType.Watch,
        Enum.CameraType.Track,
        Enum.CameraType.Follow,
        Enum.CameraType.Orbital,
        Enum.CameraType.Fixed,
        Enum.CameraType.Custom,
    }) do
        cameras:SetCameraType(cameraType)
        task.wait(0.1)
    end
    print("modes", cameras:GetCameraType() == Enum.CameraType.Custom)
end)
"#;

#[test]
fn every_camera_type_applies_without_errors() {
    let mut session = Session::new(place(true, Some(CAMERA_MODES_PROBE)), 1, DT).expect("session");
    session.run(240);
    let lines = outputs(&mut session);
    assert!(
        lines.iter().any(|line| line == "modes true"),
        "missing camera mode completion line in {lines:?}"
    );
    let errors = session.take_errors();
    assert!(
        errors.is_empty(),
        "a camera mode raised an error: {errors:#?}"
    );
}

const MOVE_VECTOR_PROBE: &str = r#"
local Players = game:GetService("Players")
local RunService = game:GetService("RunService")
local controls = require(Players.LocalPlayer.PlayerScripts:WaitForChild("PlayerModule")):GetControls()
local checked = false
RunService.RenderStepped:Connect(function()
    if checked then
        return
    end
    if Players.LocalPlayer.Character == nil then
        return
    end
    checked = true
    controls:SetButtonState("Forward", true)
end)
RunService.Heartbeat:Connect(function()
    if not checked then
        return
    end
    local move = controls:GetMoveVector()
    if move.Magnitude > 0.9 then
        print("local-move", move.Z < -0.9, controls:GetFocusedDirection().Z > 0.9)
        controls:SetButtonState("Forward", false)
    end
end)
"#;

#[test]
fn get_move_vector_is_camera_local() {
    let mut session = Session::new(place(true, Some(MOVE_VECTOR_PROBE)), 1, DT).expect("session");
    session.run(30);
    let lines = outputs(&mut session);
    assert!(
        lines.iter().any(|line| line == "local-move true true"),
        "missing camera-local move vector line in {lines:?}"
    );
    let errors = session.take_errors();
    assert!(
        errors.is_empty(),
        "the move vector probe raised an error: {errors:#?}"
    );
}

const FIRST_PERSON_PROBE: &str = r#"
local Players = game:GetService("Players")
local cameras = require(Players.LocalPlayer.PlayerScripts:WaitForChild("PlayerModule")):GetCameras()
RunService = game:GetService("RunService")
RunService.RenderStepped:Connect(function()
    local player = Players.LocalPlayer
    if player.Character ~= nil and player.CameraMode ~= Enum.CameraMode.LockFirstPerson then
        player.CameraMode = Enum.CameraMode.LockFirstPerson
        print("first-person")
    end
end)
"#;

#[test]
fn lock_first_person_puts_the_camera_at_the_focus() {
    let mut session = Session::new(place(true, Some(FIRST_PERSON_PROBE)), 1, DT).expect("session");
    session.run(120);
    let lines = outputs(&mut session);
    assert!(
        lines.iter().any(|line| line == "first-person"),
        "the probe never set LockFirstPerson: {lines:?}"
    );
    let client = session.client(0).expect("client 1");
    let client_dom = client.context().dom().clone();
    let character = character_of(&client_dom, "Player1");
    let root_position = position(&root_of(&character));
    let camera = camera_of(client);
    let cframe = match camera.get_property("CFrame") {
        Some(Variant::CFrame(cframe)) => cframe,
        other => panic!("camera CFrame = {other:?}"),
    };
    assert!(
        (cframe.position() - root_position).magnitude() < 3.0,
        "first-person camera is {:?}, root is {root_position:?}",
        cframe.position()
    );
    let errors = session.take_errors();
    assert!(
        errors.is_empty(),
        "first person raised an error: {errors:#?}"
    );
}

const CLICK_PROBE: &str = r#"
local Players = game:GetService("Players")
local module = require(Players.LocalPlayer.PlayerScripts:WaitForChild("PlayerModule"))
local controller = module:GetClickToMoveController()
controller:Enable()
print("click-on", controller.ClickToMoveEnabled == true)
controller:Disable()
Players.LocalPlayer.DevComputerMovementMode = Enum.DevComputerMovementMode.ClickToMove
print("click-mode", controller.ClickToMoveEnabled == true)
"#;

#[test]
fn click_to_move_sets_a_local_walk_goal() {
    let mut session = Session::new(place(true, Some(CLICK_PROBE)), 1, DT).expect("session");
    session.run(120);
    let lines = outputs(&mut session);
    for expected in ["click-on true", "click-mode true"] {
        assert!(
            lines.iter().any(|line| line == expected),
            "missing {expected:?} in {lines:?}"
        );
    }
    let client = session.client_mut(0).expect("client 1");
    client
        .set_client_size(Vector2::new(800.0, 600.0))
        .expect("client size");
    client.push_input(vec![
        HostEvent::CursorMove {
            x: 400.0,
            y: 590.0,
            dx: 0.0,
            dy: 0.0,
        },
        HostEvent::MouseButton {
            button: HostMouseButton::Left,
            state: HostButtonState::Down,
        },
    ]);
    session.run(2);
    session
        .client_mut(0)
        .expect("client")
        .push_input(vec![HostEvent::MouseButton {
            button: HostMouseButton::Left,
            state: HostButtonState::Up,
        }]);
    session.run(2);
    let client = session.client(0).expect("client 1");
    let client_dom = client.context().dom().clone();
    let character = character_of(&client_dom, "Player1");
    let humanoid = character
        .find_first_child_of_class("Humanoid")
        .expect("Humanoid");
    let goal = match humanoid.get_property("WalkToPoint") {
        Some(Variant::Vector3(value)) => value,
        other => panic!("WalkToPoint = {other:?}"),
    };
    assert!(
        goal.magnitude() > 1.0,
        "the click did not produce a walk goal: {goal:?}"
    );
    let errors = session.take_errors();
    assert!(
        errors.is_empty(),
        "click-to-move raised an error: {errors:#?}"
    );
}
