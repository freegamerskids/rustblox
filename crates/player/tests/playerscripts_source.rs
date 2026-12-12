//! The Roblox `PlayerScripts` source path and the default character scripts.
//!
//! The default tests use a synthetic Studio project. The real-package test is
//! ignored because it needs the git-ignored `source/PlayerScripts` cache and,
//! for animation, a content `avatar/scripts` tree.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use player::engine::{self, Session};
use rbx_dom::{Dom, Instance};
use rbx_input::{HostButtonState, HostEvent, HostKey};
use rbx_math::{CFrame, Vector3};
use rbx_variant::{ProtectedString, Variant};

const DT: f64 = 1.0 / 240.0;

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

fn base_place() -> Dom {
    let dom = Dom::new(engine::PlaceClasses::default());
    let workspace = service(&dom, "Workspace");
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
    let _ = service(&dom, "StarterPlayer");
    dom
}

fn player_of(dom: &Dom, name: &str) -> Instance {
    service(dom, "Players")
        .find_first_child(name, false)
        .unwrap_or_else(|| panic!("{name} is not in Players"))
}

fn character_of(dom: &Dom, name: &str) -> Instance {
    let player = player_of(dom, name);
    match player.get_property("Character") {
        Some(Variant::Ref(Some(referent))) => dom.instance(referent).expect("live character"),
        other => panic!("{name}.Character = {other:?}"),
    }
}

fn position(part: &Instance) -> Vector3 {
    match part.get_property("CFrame") {
        Some(Variant::CFrame(cframe)) => cframe.position(),
        other => panic!("CFrame = {other:?}"),
    }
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

fn write_fixture_project(root: &Path) {
    fs::create_dir_all(root).expect("fixture root");
    fs::write(
        root.join("default.rbxp"),
        r#"{
            // The synthetic project uses the same conventions as the package.
            "instanceHierarchy": {"tree": {"StarterPlayerScripts": {
                "$className": "Folder",
                "PlayerModule": {
                    "$className": "ModuleScript",
                    "$path": "Module.lua",
                },
            }}},
        }"#,
    )
    .expect("project");
    fs::write(
        root.join("PlayerScriptsLoader.rbxp"),
        r#"{"instanceHierarchy":{"tree":{"StarterPlayer":{"StarterPlayerScripts":{
            "PlayerScriptsLoader": {"$className":"LocalScript","$path":"Loader.lua"}}}}}}"#,
    )
    .expect("loader project");
    fs::write(
        root.join("Module.lua"),
        "local module = {}\n\
         function module:GetControls()\n\
             print(\"synthetic-controls\")\n\
             return {}\n\
         end\n\
         function module:GetCameras() return {} end\n\
         function module:GetClickToMoveController() return {} end\n\
         return module\n",
    )
    .expect("module");
    fs::write(
        root.join("Loader.lua"),
        "local module = require(script.Parent:WaitForChild(\"PlayerModule\"))\n\
         module:GetControls()\n",
    )
    .expect("loader");
}

#[test]
fn synthetic_source_installs_and_starts_the_loader() {
    let root =
        std::env::temp_dir().join(format!("rbx-player-scripts-source-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    write_fixture_project(&root);
    let source = rbx_coregui::player_scripts::load(&root).expect("load source");
    let dom = base_place();
    engine::install_player_scripts_template(&dom, Some(&source)).expect("install template");
    let mut session = Session::new(dom, 1, DT).expect("session");
    session.run(120);
    let lines = outputs(&mut session);
    assert!(
        lines.iter().any(|line| line == "synthetic-controls"),
        "missing the loader output in {lines:?}"
    );
    let client = session.client(0).expect("client");
    assert!(client.player_module_installed());
    let client_dom = client.context().dom().clone();
    let scripts = player_of(&client_dom, "Player1")
        .find_first_child_of_class("PlayerScripts")
        .expect("PlayerScripts");
    let module = scripts
        .find_first_child("PlayerModule", false)
        .expect("PlayerModule");
    assert_eq!(module.class_name(), "ModuleScript");
    assert!(
        scripts
            .find_first_child("PlayerScriptsLoader", false)
            .is_some_and(|loader| loader.class_name() == "LocalScript")
    );
    assert!(session.take_errors().is_empty());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn starter_character_local_scripts_are_cloned_and_start() {
    let dom = base_place();
    let starter = service(&dom, "StarterPlayer");
    let scripts = match starter.find_first_child_of_class("StarterCharacterScripts") {
        Some(existing) => existing,
        None => {
            let created = dom.create_for_load("StarterCharacterScripts").unwrap();
            created.set_parent(Some(&starter)).unwrap();
            created
        }
    };
    let marker = dom.create_for_load("LocalScript").unwrap();
    marker.set_name("CharMarker").unwrap();
    set(
        &marker,
        "Source",
        Variant::ProtectedString(ProtectedString("print(\"char-marker\")\n".to_owned())),
    );
    marker.set_parent(Some(&scripts)).unwrap();

    let mut session = Session::new(dom, 1, DT).expect("session");
    session.run(120);
    let lines = outputs(&mut session);
    assert!(
        lines.iter().any(|line| line == "char-marker"),
        "StarterCharacterScripts LocalScript should run on the client; outputs {lines:?}"
    );
    let server_dom = session.server().context().dom().clone();
    assert!(
        character_of(&server_dom, "Player1")
            .find_first_child("CharMarker", false)
            .is_some(),
        "the server clones StarterCharacterScripts into the character"
    );
    let errors = session.take_errors();
    assert!(errors.is_empty(), "{errors:?}");
}

fn cache_source() -> PathBuf {
    std::env::var_os("RBX_PLAYER_SCRIPTS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../rbx-corescripts-cache/0.750.0.7502041/source/PlayerScripts")
        })
}

fn avatar_scripts() -> Option<PathBuf> {
    std::env::var_os("RBX_AVATAR_SCRIPTS").map(PathBuf::from)
}

/// Installs a probe into `StarterPlayerScripts` that reports the camera
/// controller state the real `PlayerModule` exposes.
fn add_camera_probe(dom: &Dom) {
    let starter = service(dom, "StarterPlayer");
    let scripts = starter
        .find_first_child_of_class("StarterPlayerScripts")
        .expect("StarterPlayerScripts");
    let probe = dom.create_for_load("LocalScript").unwrap();
    probe.set_name("Probe").unwrap();
    set(
        &probe,
        "Source",
        Variant::ProtectedString(ProtectedString(
            r#"
local Players = game:GetService("Players")
local RunService = game:GetService("RunService")
local UserInputService = game:GetService("UserInputService")
local PathfindingService = game:GetService("PathfindingService")
local path = PathfindingService:CreatePath({AgentRadius = 2, AgentHeight = 5, AgentCanJump = true})
path:ComputeAsync(Vector3.new(0, 0, 0), Vector3.new(10, 0, 0))
print("path", path.Status == Enum.PathStatus.Success, #path:GetWaypoints(), path:GetWaypoints()[2].Position.X)
local direct = PathWaypoint.new(Vector3.new(1, 2, 3), Enum.PathWaypointAction.Jump)
print("pathwaypoint", direct.Position.Y, direct.Action == Enum.PathWaypointAction.Jump)
local lastBehavior = nil
RunService.RenderStepped:Connect(function()
    local behavior = UserInputService.MouseBehavior
    if behavior ~= lastBehavior then
        lastBehavior = behavior
        print("mousebehavior", behavior.Name)
    end
end)
"#
            .to_owned(),
        )),
    );
    probe.set_parent(Some(&scripts)).unwrap();
}

#[test]
#[ignore = "needs Roblox PlayerScripts source and asset delivery"]
fn real_player_module_moves_camera_and_shift_locks() {
    let root = cache_source();
    let source = rbx_coregui::player_scripts::load(&root)
        .unwrap_or_else(|error| panic!("load {}: {error}", root.display()));
    let character_scripts = avatar_scripts().and_then(|root| engine::load_character_scripts(&root));
    let dom = base_place();
    engine::install_player_scripts_template(&dom, Some(&source)).expect("install template");
    add_camera_probe(&dom);
    let mut characters = character_scripts;
    if let Some(scripts) = characters.as_mut() {
        scripts.capture_starter_scripts(&dom);
    }
    let content = {
        let config = engine::ContentConfig::resolve(Path::new("playerscripts.rbxl"), None)
            .expect("content config")
            .with_remote(engine::RemoteConfig::new(
                true,
                std::env::temp_dir().join("rbx-assets-cache-playerscripts"),
            ));
        Rc::new(RefCell::new(
            engine::ContentHost::new(&config).expect("content host"),
        ))
    };
    let mut session = Session::with_content_and_setups(
        dom,
        1,
        DT,
        Some(content),
        |server| server.set_character_scripts(characters.clone()),
        |client| client.set_character_scripts(characters.clone()),
    )
    .expect("session");
    session
        .client_mut(0)
        .expect("client")
        .set_client_size(rbx_math::Vector2::new(1280.0, 720.0))
        .expect("client size");
    session.run(240);
    let server_dom = session.server().context().dom().clone();
    let root_part = character_of(&server_dom, "Player1")
        .find_first_child("HumanoidRootPart", false)
        .expect("HumanoidRootPart");
    let start = position(&root_part);
    session
        .client_mut(0)
        .expect("client")
        .push_input(vec![key(HostButtonState::Down, HostKey::KeyW)]);
    session.run(480);
    let moved = position(&root_part) - start;
    let horizontal = Vector3::new(moved.x, 0.0, moved.z);
    assert!(
        horizontal.magnitude() > 20.0,
        "W should move the character for two seconds, moved {horizontal:?}"
    );
    let errors = session.take_errors();
    assert!(
        errors.is_empty(),
        "the real PlayerModule raised an error: {errors:?}"
    );

    let client_dom = session.client(0).expect("client").context().dom().clone();
    let workspace = service(&client_dom, "Workspace");
    let camera = match workspace.get_property("CurrentCamera") {
        Some(Variant::Ref(Some(referent))) => client_dom.instance(referent).expect("camera"),
        other => panic!("CurrentCamera = {other:?}"),
    };
    let focus = match camera.get_property("Focus") {
        Some(Variant::CFrame(value)) => value.position(),
        other => panic!("Focus = {other:?}"),
    };
    let client_character = character_of(&client_dom, "Player1");
    let client_humanoid = client_character
        .find_first_child_of_class("Humanoid")
        .expect("Humanoid");
    match camera.get_property("CameraSubject") {
        Some(Variant::Ref(Some(subject))) => {
            assert_eq!(subject, client_humanoid.referent(), "camera subject")
        }
        other => panic!("CameraSubject = {other:?}"),
    }
    let character_root = client_character
        .find_first_child("HumanoidRootPart", false)
        .expect("root");
    let root_position = position(&character_root);
    assert!(
        (focus - root_position).magnitude() < 3.0,
        "camera focus should follow the character: {focus:?} vs {root_position:?}"
    );
    let before = match camera.get_property("CFrame") {
        Some(Variant::CFrame(value)) => (value.position() - focus).magnitude(),
        other => panic!("CFrame = {other:?}"),
    };
    session
        .client_mut(0)
        .expect("client")
        .push_input(vec![HostEvent::Wheel { notches: 3.0 }]);
    session.run(60);
    let after = match camera.get_property("CFrame") {
        Some(Variant::CFrame(value)) => (value.position() - focus).magnitude(),
        other => panic!("CFrame = {other:?}"),
    };
    assert!(
        (after - before).abs() > 0.1,
        "the wheel should zoom the camera: {before} -> {after}"
    );

    session
        .client_mut(0)
        .expect("client")
        .push_input(vec![key(HostButtonState::Down, HostKey::ShiftLeft)]);
    session.advance();
    session
        .client_mut(0)
        .expect("client")
        .push_input(vec![key(HostButtonState::Up, HostKey::ShiftLeft)]);
    session.run(30);
    // Leave shift lock so the click's screen position is not the locked
    // cursor origin.
    session
        .client_mut(0)
        .expect("client")
        .push_input(vec![key(HostButtonState::Down, HostKey::ShiftLeft)]);
    session.advance();
    session
        .client_mut(0)
        .expect("client")
        .push_input(vec![key(HostButtonState::Up, HostKey::ShiftLeft)]);
    session.run(10);

    let lines = outputs(&mut session);
    let errors = session.take_errors();
    assert!(
        lines.iter().any(|line| line == "path true 2 10"),
        "PathfindingService should produce a straight path; outputs {lines:?} errors {errors:?}"
    );
    assert!(
        lines.iter().any(|line| line == "pathwaypoint 2 true"),
        "PathWaypoint.new should expose Position/Action; outputs {lines:?}"
    );
    assert!(
        lines.iter().any(|line| line == "mousebehavior LockCenter"),
        "LeftShift should lock the mouse to the centre; outputs {lines:?} errors {errors:?}"
    );
    assert!(errors.is_empty(), "{errors:?}");
}
