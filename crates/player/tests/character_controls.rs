//! Behavioural tests for the native default camera, controls and procedural
//! animation (`docs/spec/humanoid-character.md` sections 3.12-3.14).

use player::engine::{self, Engine};
use rbx_dom::{Dom, Instance};
use rbx_input::{
    GamepadKind, HostButtonState, HostEvent, HostGamepadAxis, HostGamepadButton, HostKey,
    HostTouchPhase,
};
use rbx_math::{CFrame, Vector3};
use rbx_script::{CharacterService, ScriptContextKind};
use rbx_variant::{EnumValue, Ref, Variant};

const DT: f64 = 1.0 / 240.0;
const EPS: f32 = 1.0e-3;

fn vec(x: f32, y: f32, z: f32) -> Vector3 {
    Vector3::new(x, y, z)
}

fn set(instance: &Instance, property: &str, value: Variant) {
    instance
        .load_property(property, value)
        .unwrap_or_else(|error| panic!("set {property}: {error}"));
}

fn get_cframe(instance: &Instance) -> CFrame {
    match instance.get_property("CFrame") {
        Some(Variant::CFrame(value)) => value,
        other => panic!("CFrame = {other:?}"),
    }
}

fn get_transform(instance: &Instance) -> CFrame {
    match instance.get_property("Transform") {
        Some(Variant::CFrame(value)) => value,
        other => panic!("Transform = {other:?}"),
    }
}

fn get_vec(instance: &Instance, property: &str) -> Vector3 {
    match instance.get_property(property) {
        Some(Variant::Vector3(value)) => value,
        other => panic!("{property} = {other:?}"),
    }
}

fn get_f32(instance: &Instance, property: &str) -> f32 {
    match instance.get_property(property) {
        Some(Variant::Float32(value)) => value,
        Some(Variant::Float64(value)) => value as f32,
        other => panic!("{property} = {other:?}"),
    }
}

fn get_ref(instance: &Instance, property: &str) -> Option<Ref> {
    match instance.get_property(property) {
        Some(Variant::Ref(referent)) => referent,
        other => panic!("{property} = {other:?}"),
    }
}

fn assert_vec(actual: Vector3, expected: Vector3, tolerance: f32, label: &str) {
    assert!(
        (actual - expected).magnitude() <= tolerance,
        "{label}: {actual:?} != {expected:?}"
    );
}

fn horizontal(value: Vector3) -> Vector3 {
    Vector3::new(value.x, 0.0, value.z)
}

fn add_floor(dom: &Dom) -> Instance {
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let floor = dom.create_for_load("Part").unwrap();
    set(&floor, "Name", Variant::String("Floor".to_owned()));
    set(&floor, "Anchored", Variant::Bool(true));
    set(&floor, "Size", Variant::Vector3(vec(500.0, 1.0, 500.0)));
    set(
        &floor,
        "CFrame",
        Variant::CFrame(CFrame::new(0.0, -0.5, 0.0)),
    );
    floor.set_parent(Some(&workspace)).unwrap();
    floor
}

fn add_wall(dom: &Dom, near_face: f32) -> Instance {
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let wall = dom.create_for_load("Part").unwrap();
    set(&wall, "Name", Variant::String("Wall".to_owned()));
    set(&wall, "Anchored", Variant::Bool(true));
    set(&wall, "Size", Variant::Vector3(vec(20.0, 12.0, 0.2)));
    set(
        &wall,
        "CFrame",
        Variant::CFrame(CFrame::new(0.0, 4.5, near_face + 0.1)),
    );
    wall.set_parent(Some(&workspace)).unwrap();
    wall
}

fn add_player(dom: &Dom, name: &str) -> Instance {
    let players = dom.root().get_service("Players").unwrap().unwrap();
    let player = dom.create_for_load("Player").unwrap();
    set(&player, "Name", Variant::String(name.to_owned()));
    player.set_parent(Some(&players)).unwrap();
    player
}

fn add_spawn(dom: &Dom) {
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let spawn = dom.create_for_load("SpawnLocation").unwrap();
    set(&spawn, "Name", Variant::String("Spawn".to_owned()));
    set(&spawn, "Neutral", Variant::Bool(true));
    set(&spawn, "Size", Variant::Vector3(vec(1.0, 1.0, 1.0)));
    set(
        &spawn,
        "CFrame",
        Variant::CFrame(CFrame::new(0.0, 0.5, 0.0)),
    );
    spawn.set_parent(Some(&workspace)).unwrap();
}

fn find_child(engine: &Engine, name: &str) -> Instance {
    engine
        .context()
        .dom()
        .root()
        .get_service("Workspace")
        .unwrap()
        .unwrap()
        .find_first_child(name, false)
        .unwrap_or_else(|| panic!("{name} is not in Workspace"))
}

fn find_descendant(model: &Instance, name: &str) -> Instance {
    model
        .descendants()
        .into_iter()
        .find(|descendant| descendant.name() == name)
        .unwrap_or_else(|| panic!("{name} is not in the character"))
}

fn find_player(engine: &Engine, name: &str) -> Instance {
    engine
        .context()
        .dom()
        .root()
        .get_service("Players")
        .unwrap()
        .unwrap()
        .find_first_child(name, false)
        .unwrap()
}

fn yaw_of(cframe: CFrame) -> f32 {
    let look = cframe.look_vector();
    (-look.x).atan2(-look.z)
}
fn current_camera(engine: &Engine) -> Instance {
    let workspace = engine
        .context()
        .dom()
        .root()
        .get_service("Workspace")
        .unwrap()
        .unwrap();
    let referent = get_ref(&workspace, "CurrentCamera").expect("a current camera");
    engine.context().dom().instance(referent).unwrap()
}

fn key(state: HostButtonState, physical: HostKey) -> HostEvent {
    HostEvent::Key {
        physical,
        state,
        repeat: false,
    }
}

/// Builds a server host with a preset player character on a floor.
fn preset_character(root_cframe: CFrame) -> (Engine, Instance, Instance) {
    let dom = Dom::new(engine::PlaceClasses::default());
    add_floor(&dom);
    let players = dom.root().get_service("Players").unwrap().unwrap();
    let player = add_player(&dom, "Player1");
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let model = engine::build_default_character_at(&dom, "Player1", root_cframe).unwrap();
    model.set_parent(Some(&workspace)).unwrap();
    let humanoid = model.find_first_child_of_class("Humanoid").unwrap();
    let mut engine = Engine::new(dom, ScriptContextKind::Server).unwrap();
    set(&players, "CharacterAutoLoads", Variant::Bool(false));
    set(&player, "Character", Variant::Ref(Some(model.referent())));
    set(
        &player,
        "DevComputerMovementMode",
        Variant::Enum(EnumValue(3)),
    );
    engine.set_local_player(Some(player.referent()));
    engine.boot();
    engine.advance(DT);
    (engine, player, humanoid)
}

/// Builds a server host whose player character spawns from a SpawnLocation.
fn spawned_character() -> (Engine, Instance, Instance, Instance) {
    let dom = Dom::new(engine::PlaceClasses::default());
    add_floor(&dom);
    let player = add_player(&dom, "Player1");
    add_spawn(&dom);
    let mut engine = Engine::new(dom, ScriptContextKind::Server).unwrap();
    engine.set_local_player(Some(player.referent()));
    engine.boot();
    engine.advance(DT);
    let model = find_child(&engine, "Player1");
    let humanoid = model.find_first_child_of_class("Humanoid").unwrap();
    let root = model.find_first_child("HumanoidRootPart", false).unwrap();
    (engine, model, humanoid, root)
}

#[test]
fn camera_matches_the_spec_vectors() {
    let (mut engine, _player, _humanoid) = preset_character(CFrame::new(0.0, 3.0, 0.0));
    let camera = current_camera(&engine);
    let cframe = get_cframe(&camera);
    assert_vec(cframe.position(), vec(0.0, 4.5, 12.5), EPS, "C1 position");
    assert_vec(cframe.look_vector(), vec(0.0, 0.0, -1.0), EPS, "C1 look");
    let focus = match camera.get_property("Focus") {
        Some(Variant::CFrame(focus)) => focus,
        other => panic!("Focus = {other:?}"),
    };
    assert_vec(focus.position(), vec(0.0, 4.5, 0.0), EPS, "C1 focus");

    let controller = engine.player_controller_mut().unwrap();
    controller.camera_mut().set_yaw(std::f32::consts::FRAC_PI_2);
    engine.advance(DT);
    let camera = current_camera(&engine);
    assert_vec(
        get_cframe(&camera).position(),
        vec(12.5, 4.5, 0.0),
        EPS,
        "C2 yaw",
    );
    assert_vec(
        get_cframe(&camera).look_vector(),
        vec(-1.0, 0.0, 0.0),
        EPS,
        "C2 look",
    );

    let controller = engine.player_controller_mut().unwrap();
    controller.camera_mut().set_yaw(0.0);
    controller.camera_mut().set_pitch(100.0_f32.to_radians());
    assert!(
        (controller.camera().pitch() - 80.0_f32.to_radians()).abs() < 1.0e-6,
        "C4 pitch clamps"
    );
    engine.advance(DT);
    let camera = current_camera(&engine);
    let position = get_cframe(&camera).position();
    assert_vec(position, vec(0.0, 16.810_1, 2.170_6), 2.0e-3, "C3 pitch");

    let controller = engine.player_controller_mut().unwrap();
    controller.camera_mut().set_pitch(0.0);
    controller.camera_mut().set_distance(12.5);
    controller.camera_mut().zoom(1.0);
    assert!((controller.camera().distance() - 13.75).abs() < 1.0e-5);
    engine.advance(DT);
    assert_vec(
        get_cframe(&current_camera(&engine)).position(),
        vec(0.0, 4.5, 13.75),
        EPS,
        "C5 zoom out",
    );

    let controller = engine.player_controller_mut().unwrap();
    controller.camera_mut().set_distance(12.5);
    controller.camera_mut().zoom(-1.0);
    assert!((controller.camera().distance() - 11.363_636).abs() < 1.0e-4);
    controller.camera_mut().zoom(100.0);
    assert!((controller.camera().distance() - 128.0).abs() < 1.0e-5);
    controller.camera_mut().zoom(-100.0);
    assert!((controller.camera().distance() - 0.5).abs() < 1.0e-5);

    let controller = engine.player_controller_mut().unwrap();
    controller.camera_mut().set_distance(0.99);
    engine.advance(DT);
    let camera = current_camera(&engine);
    assert_vec(
        get_cframe(&camera).position(),
        vec(0.0, 4.5, 0.0),
        EPS,
        "C9 first person",
    );
    let model = find_child(&engine, "Player1");
    let torso = model.find_first_child("Torso", false).unwrap();
    assert!((get_f32(&torso, "LocalTransparencyModifier") - 1.0).abs() < 1.0e-6);

    let controller = engine.player_controller_mut().unwrap();
    controller.camera_mut().set_distance(1.0);
    engine.advance(DT);
    assert!((get_f32(&torso, "LocalTransparencyModifier") - 0.0).abs() < 1.0e-6);

    // C11: CameraOffset moves the focus in root object space.
    let humanoid = model.find_first_child_of_class("Humanoid").unwrap();
    engine
        .player_controller_mut()
        .unwrap()
        .camera_mut()
        .set_distance(12.5);
    set(
        &humanoid,
        "CameraOffset",
        Variant::Vector3(vec(0.0, 2.0, 0.0)),
    );
    engine.advance(DT);
    let camera = current_camera(&engine);
    assert_vec(
        get_cframe(&camera).position(),
        vec(0.0, 6.5, 12.5),
        EPS,
        "C11 offset",
    );

    // C12: a rotated root rotates a local offset.
    set(
        &humanoid,
        "CameraOffset",
        Variant::Vector3(vec(0.0, 0.0, -2.0)),
    );
    set(
        &model.find_first_child("HumanoidRootPart", false).unwrap(),
        "CFrame",
        Variant::CFrame(
            CFrame::from_orientation(0.0, std::f32::consts::FRAC_PI_2, 0.0) + vec(0.0, 3.0, 0.0),
        ),
    );
    engine.advance(DT);
    let focus = match current_camera(&engine).get_property("Focus") {
        Some(Variant::CFrame(focus)) => focus,
        other => panic!("Focus = {other:?}"),
    };
    assert_vec(
        focus.position(),
        vec(-2.0, 4.5, 0.0),
        EPS,
        "C12 rotated offset",
    );

    // C20: the controller never writes FieldOfView.
    assert!((get_f32(&current_camera(&engine), "FieldOfView") - 70.0).abs() < 1.0e-6);
}

#[test]
fn camera_follows_other_subjects_and_honours_scriptable() {
    let (mut engine, _player, _humanoid) = preset_character(CFrame::new(0.0, 3.0, 0.0));
    let dom = engine.context().dom();
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let part = dom.create_for_load("Part").unwrap();
    set(&part, "Anchored", Variant::Bool(true));
    set(
        &part,
        "CFrame",
        Variant::CFrame(CFrame::new(20.0, 0.0, 0.0)),
    );
    set(&part, "Size", Variant::Vector3(vec(2.0, 2.0, 2.0)));
    part.set_parent(Some(&workspace)).unwrap();
    let camera = current_camera(&engine);
    set(&camera, "CameraType", Variant::Enum(EnumValue(5)));
    set(
        &camera,
        "CameraSubject",
        Variant::Ref(Some(part.referent())),
    );
    engine.advance(DT);
    let cframe = get_cframe(&current_camera(&engine));
    assert_vec(
        cframe.position(),
        vec(20.0, 0.0, 12.5),
        EPS,
        "C19 part subject",
    );
    let focus = match current_camera(&engine).get_property("Focus") {
        Some(Variant::CFrame(focus)) => focus,
        other => panic!("Focus = {other:?}"),
    };
    assert_vec(focus.position(), vec(20.0, 0.0, 0.0), EPS, "C19 focus");

    // C18: Scriptable leaves the camera alone.
    set(&camera, "CameraType", Variant::Enum(EnumValue(6)));
    set(
        &camera,
        "CFrame",
        Variant::CFrame(CFrame::new(1.0, 2.0, 3.0)),
    );
    set(
        &camera,
        "Focus",
        Variant::CFrame(CFrame::new(4.0, 5.0, 6.0)),
    );
    engine.advance(DT);
    assert_vec(
        get_cframe(&current_camera(&engine)).position(),
        vec(1.0, 2.0, 3.0),
        1.0e-6,
        "C18 scriptable CFrame",
    );
    let focus = match current_camera(&engine).get_property("Focus") {
        Some(Variant::CFrame(focus)) => focus,
        other => panic!("Focus = {other:?}"),
    };
    assert_vec(focus.position(), vec(4.0, 5.0, 6.0), 1.0e-6, "C18 focus");
}

#[test]
fn camera_first_person_and_lock_mode() {
    let (mut engine, player, _humanoid) = preset_character(CFrame::new(0.0, 3.0, 0.0));
    set(&player, "CameraMode", Variant::Enum(EnumValue(1)));
    engine.advance(DT);
    let camera = current_camera(&engine);
    assert_vec(
        get_cframe(&camera).position(),
        vec(0.0, 4.5, 0.0),
        EPS,
        "C17 first person",
    );
    let model = find_child(&engine, "Player1");
    let humanoid = model.find_first_child_of_class("Humanoid").unwrap();
    let _ = humanoid;
    assert!(
        (get_f32(
            &model.find_first_child("Head", false).unwrap(),
            "LocalTransparencyModifier"
        ) - 1.0)
            .abs()
            < 1.0e-6
    );
    let camera = current_camera(&engine);
    let _ = camera;
}

#[test]
fn camera_collision_pulls_in_front_of_walls() {
    let (mut engine, _player, _humanoid) = preset_character(CFrame::new(0.0, 3.0, 0.0));
    add_wall(engine.context().dom().as_ref(), 5.0);
    engine.advance(DT);
    let camera = current_camera(&engine);
    let focus = match camera.get_property("Focus") {
        Some(Variant::CFrame(focus)) => focus.position(),
        other => panic!("Focus = {other:?}"),
    };
    assert!(
        ((get_cframe(&camera).position() - focus).magnitude() - 4.75).abs() < EPS,
        "C15 wall at five studs"
    );

    let (mut engine, _player, _humanoid) = preset_character(CFrame::new(0.0, 3.0, 0.0));
    add_wall(engine.context().dom().as_ref(), 0.4);
    engine.advance(DT);
    let camera = current_camera(&engine);
    let focus = match camera.get_property("Focus") {
        Some(Variant::CFrame(focus)) => focus.position(),
        other => panic!("Focus = {other:?}"),
    };
    assert!(
        ((get_cframe(&camera).position() - focus).magnitude() - 0.5).abs() < EPS,
        "C16 wall at zero point four"
    );
}

#[test]
fn controls_move_relative_to_the_camera() {
    // K1: W at yaw 0.
    let (mut engine, _model, _humanoid, root) = spawned_character();
    engine.push_input(vec![key(HostButtonState::Down, HostKey::KeyW)]);
    engine.advance(DT);
    let humanoid = _model.find_first_child_of_class("Humanoid").unwrap();
    assert_vec(
        get_vec(&humanoid, "MoveDirection"),
        vec(0.0, 0.0, -1.0),
        EPS,
        "K1 direction",
    );
    let start = get_cframe(&root).position();
    for _ in 0..240 {
        engine.advance(DT);
    }
    let end = get_cframe(&root).position();
    assert_vec(
        horizontal(end - start),
        vec(0.0, 0.0, -16.0),
        2.0e-3,
        "K1 distance",
    );

    // K2: W at yaw pi/2.
    let (mut engine, _model, _humanoid, root) = spawned_character();
    engine
        .player_controller_mut()
        .unwrap()
        .camera_mut()
        .set_yaw(std::f32::consts::FRAC_PI_2);
    engine.push_input(vec![key(HostButtonState::Down, HostKey::KeyW)]);
    engine.advance(DT);
    let humanoid = _model.find_first_child_of_class("Humanoid").unwrap();
    assert_vec(
        get_vec(&humanoid, "MoveDirection"),
        vec(-1.0, 0.0, 0.0),
        EPS,
        "K2 direction",
    );
    let start = get_cframe(&root).position();
    for _ in 0..240 {
        engine.advance(DT);
    }
    assert_vec(
        horizontal(get_cframe(&root).position() - start),
        vec(-16.0, 0.0, 0.0),
        2.0e-3,
        "K2 distance",
    );

    // K3: W+D is diagonal at the full speed.
    let (mut engine, _model, _humanoid, root) = spawned_character();
    engine.push_input(vec![
        key(HostButtonState::Down, HostKey::KeyW),
        key(HostButtonState::Down, HostKey::KeyD),
    ]);
    engine.advance(DT);
    let humanoid = _model.find_first_child_of_class("Humanoid").unwrap();
    assert_vec(
        get_vec(&humanoid, "MoveDirection"),
        Vector3::new(
            std::f32::consts::FRAC_1_SQRT_2,
            0.0,
            -std::f32::consts::FRAC_1_SQRT_2,
        ),
        EPS,
        "K3 direction",
    );
    let start = get_cframe(&root).position();
    for _ in 0..240 {
        engine.advance(DT);
    }
    assert!((horizontal(get_cframe(&root).position() - start).magnitude() - 16.0).abs() < 2.0e-3);

    // K4: W+S cancels.
    let (mut engine, _model, _humanoid, root) = spawned_character();
    engine.push_input(vec![
        key(HostButtonState::Down, HostKey::KeyW),
        key(HostButtonState::Down, HostKey::KeyS),
    ]);
    engine.advance(DT);
    let humanoid = _model.find_first_child_of_class("Humanoid").unwrap();
    assert_vec(
        get_vec(&humanoid, "MoveDirection"),
        Vector3::ZERO,
        EPS,
        "K4",
    );
    let start = get_cframe(&root).position();
    for _ in 0..60 {
        engine.advance(DT);
    }
    assert_vec(
        horizontal(get_cframe(&root).position() - start),
        Vector3::ZERO,
        EPS,
        "K4 no movement",
    );

    // K5: A moves left.
    let (mut engine, _model, _humanoid, root) = spawned_character();
    engine.push_input(vec![key(HostButtonState::Down, HostKey::KeyA)]);
    engine.advance(DT);
    let humanoid = _model.find_first_child_of_class("Humanoid").unwrap();
    assert_vec(
        get_vec(&humanoid, "MoveDirection"),
        vec(-1.0, 0.0, 0.0),
        EPS,
        "K5",
    );
    let _ = root;
}

#[test]
fn controls_stop_immediately_and_jump() {
    // K6: release stops the next step with no deceleration ramp.
    let (mut engine, _model, _humanoid, root) = spawned_character();
    engine.push_input(vec![key(HostButtonState::Down, HostKey::KeyW)]);
    engine.advance(DT);
    for _ in 0..60 {
        engine.advance(DT);
    }
    engine.push_input(vec![key(HostButtonState::Up, HostKey::KeyW)]);
    engine.advance(DT);
    let humanoid = _model.find_first_child_of_class("Humanoid").unwrap();
    assert_vec(
        get_vec(&humanoid, "MoveDirection"),
        Vector3::ZERO,
        EPS,
        "K6",
    );
    let stopped = get_cframe(&root).position();
    for _ in 0..60 {
        engine.advance(DT);
    }
    assert_vec(get_cframe(&root).position(), stopped, EPS, "K6 stopped");

    // K7: Space jumps; the request is consumed.
    let (mut engine, _model, _humanoid, root) = spawned_character();
    let humanoid = _model.find_first_child_of_class("Humanoid").unwrap();
    for _ in 0..60 {
        engine.advance(DT);
    }
    let start = get_cframe(&root).position();
    engine.push_input(vec![key(HostButtonState::Down, HostKey::Space)]);
    engine.advance(DT);
    engine.push_input(vec![key(HostButtonState::Up, HostKey::Space)]);
    engine.advance(DT);
    assert!(get_cframe(&root).position().y > start.y + 0.1, "K7 no jump");
    engine.advance(DT);
    assert_eq!(humanoid.get_property("Jump"), Some(Variant::Bool(false)));

    // K9: a disabled Jumping state ignores the request.
    let (mut engine, model, humanoid, root) = spawned_character();
    for _ in 0..60 {
        engine.advance(DT);
    }
    engine
        .characters()
        .borrow_mut()
        .humanoid_set_state_enabled(humanoid.referent(), 3, false)
        .unwrap();
    let start = get_cframe(&root).position();
    engine.push_input(vec![key(HostButtonState::Down, HostKey::Space)]);
    engine.advance(DT);
    engine.advance(DT);
    assert_vec(get_cframe(&root).position(), start, EPS, "K9 disabled jump");
    assert!(model.find_first_child_of_class("Humanoid").is_some());
}

#[test]
fn controls_support_arrows_and_gamepad() {
    // C14: the right arrow turns the camera at 2 rad/s.
    let (mut engine, _model, _humanoid, _root) = spawned_character();
    engine.push_input(vec![key(HostButtonState::Down, HostKey::ArrowRight)]);
    for _ in 0..240 {
        engine.advance(DT);
    }
    let yaw = engine.player_controller().unwrap().camera().yaw();
    assert!((yaw - 2.0).abs() < 2.0e-3, "C14 yaw {yaw}");

    // Left stick forward moves the character.
    let (mut engine, model, _humanoid, root) = spawned_character();
    engine.push_input(vec![HostEvent::GamepadConnected {
        slot: 1,
        kind: GamepadKind::Xbox,
    }]);
    engine.advance(DT);
    engine.push_input(vec![HostEvent::GamepadAxis {
        slot: 1,
        axis: HostGamepadAxis::LeftY,
        value: -1.0,
    }]);
    engine.advance(DT);
    let humanoid = model.find_first_child_of_class("Humanoid").unwrap();
    assert_vec(
        get_vec(&humanoid, "MoveDirection"),
        vec(0.0, 0.0, -1.0),
        EPS,
        "gamepad direction",
    );
    let start = get_cframe(&root).position();
    for _ in 0..240 {
        engine.advance(DT);
    }
    assert!((horizontal(get_cframe(&root).position() - start).magnitude() - 16.0).abs() < 2.0e-3);

    // Button A jumps.
    let (mut engine, model, _humanoid, root) = spawned_character();
    engine.push_input(vec![HostEvent::GamepadConnected {
        slot: 1,
        kind: GamepadKind::Xbox,
    }]);
    engine.advance(DT);
    for _ in 0..60 {
        engine.advance(DT);
    }
    engine.push_input(vec![HostEvent::GamepadButton {
        slot: 1,
        button: HostGamepadButton::South,
        value: 1.0,
    }]);
    engine.advance(DT);
    let start = get_cframe(&root).position();
    engine.advance(DT);
    assert!(get_cframe(&root).position().y > start.y + 0.1, "A jump");
    let _ = model;
}

#[test]
fn controls_support_touch_stick_and_camera_drag() {
    // The lower-left region is the virtual stick.
    let (mut engine, _model, _humanoid, root) = spawned_character();
    engine.push_input(vec![HostEvent::Touch {
        id: 1,
        phase: HostTouchPhase::Start,
        x: 100.0,
        y: 900.0,
    }]);
    engine.advance(DT);
    engine.push_input(vec![HostEvent::Touch {
        id: 1,
        phase: HostTouchPhase::Move,
        x: 100.0,
        y: 828.0,
    }]);
    engine.advance(DT);
    let humanoid = _model.find_first_child_of_class("Humanoid").unwrap();
    let direction = get_vec(&humanoid, "MoveDirection");
    assert!(
        (direction - vec(0.0, 0.0, -1.0)).magnitude() < EPS,
        "touch stick {direction:?}"
    );
    let start = get_cframe(&root).position();
    for _ in 0..120 {
        engine.advance(DT);
    }
    assert!((horizontal(get_cframe(&root).position() - start).magnitude() - 8.0).abs() < 1.0e-2);

    // A touch outside the stick and jump regions drags the camera.
    let (mut engine, _model, _humanoid, _root) = spawned_character();
    engine.push_input(vec![HostEvent::Touch {
        id: 1,
        phase: HostTouchPhase::Start,
        x: 1000.0,
        y: 500.0,
    }]);
    engine.advance(DT);
    engine.push_input(vec![HostEvent::Touch {
        id: 1,
        phase: HostTouchPhase::Move,
        x: 1100.0,
        y: 500.0,
    }]);
    engine.advance(DT);
    let yaw = engine.player_controller().unwrap().camera().yaw();
    assert!((yaw - 0.5).abs() < 2.0e-3, "touch yaw {yaw}");
}

#[test]
fn procedural_animation_matches_the_spec_targets() {
    // A1: 16 studs/s for 15 worldsteps reaches +30 degrees.
    let dom = Dom::new(engine::PlaceClasses::default());
    add_floor(&dom);
    let player = add_player(&dom, "Player1");
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let model =
        engine::build_default_character_at(&dom, "Player1", CFrame::new(0.0, 3.0, 0.0)).unwrap();
    model.set_parent(Some(&workspace)).unwrap();
    let humanoid = model.find_first_child_of_class("Humanoid").unwrap();
    let mut engine = Engine::new(dom, ScriptContextKind::Server).unwrap();
    let players = engine
        .context()
        .dom()
        .root()
        .get_service("Players")
        .unwrap()
        .unwrap();
    set(&players, "CharacterAutoLoads", Variant::Bool(false));
    set(&player, "Character", Variant::Ref(Some(model.referent())));
    set(
        &player,
        "DevComputerMovementMode",
        Variant::Enum(EnumValue(3)),
    );
    engine.set_local_player(Some(player.referent()));
    engine.boot();
    engine
        .characters()
        .borrow_mut()
        .humanoid_move(humanoid.referent(), vec(0.0, 0.0, -1.0), false)
        .unwrap();
    for _ in 0..15 {
        engine.advance(DT);
    }
    let shoulder = find_descendant(&model, "Left Shoulder");
    let angle = get_transform(&shoulder).to_orientation().0;
    assert!(
        (angle - 30.0_f32.to_radians()).abs() < 2.0e-3,
        "A1 shoulder {angle}"
    );

    // A2: 8 studs/s for 30 worldsteps reaches +15 degrees.
    let dom = Dom::new(engine::PlaceClasses::default());
    add_floor(&dom);
    let player = add_player(&dom, "Player1");
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let model =
        engine::build_default_character_at(&dom, "Player1", CFrame::new(0.0, 3.0, 0.0)).unwrap();
    model.set_parent(Some(&workspace)).unwrap();
    let humanoid = model.find_first_child_of_class("Humanoid").unwrap();
    set(&humanoid, "WalkSpeed", Variant::Float32(8.0));
    let mut engine = Engine::new(dom, ScriptContextKind::Server).unwrap();
    let players = engine
        .context()
        .dom()
        .root()
        .get_service("Players")
        .unwrap()
        .unwrap();
    set(&players, "CharacterAutoLoads", Variant::Bool(false));
    set(&player, "Character", Variant::Ref(Some(model.referent())));
    set(
        &player,
        "DevComputerMovementMode",
        Variant::Enum(EnumValue(3)),
    );
    engine.set_local_player(Some(player.referent()));
    engine.boot();
    engine
        .characters()
        .borrow_mut()
        .humanoid_move(humanoid.referent(), vec(0.0, 0.0, -1.0), false)
        .unwrap();
    for _ in 0..30 {
        engine.advance(DT);
    }
    let shoulder = find_descendant(&model, "Left Shoulder");
    let angle = get_transform(&shoulder).to_orientation().0;
    assert!(
        (angle - 15.0_f32.to_radians()).abs() < 2.0e-3,
        "A2 shoulder {angle}"
    );
}

#[test]
fn procedural_animation_poses_and_holds() {
    let (mut engine, _player, humanoid) = preset_character(CFrame::new(0.0, 3.0, 0.0));
    let model = find_child(&engine, "Player1");
    // A3: idle neck sine at half a cycle.
    for _ in 0..121 {
        engine.advance(DT);
    }
    let neck = find_descendant(&model, "Neck");
    let angle = get_transform(&neck).to_orientation().0;
    assert!(
        (angle - 2.0_f32.to_radians()).abs() < 1.0e-2,
        "A3 neck {angle}"
    );

    // A6: seated hips at +90 degrees.
    engine
        .characters()
        .borrow_mut()
        .humanoid_change_state(humanoid.referent(), 13)
        .unwrap();
    for _ in 0..25 {
        engine.advance(DT);
    }
    let hip = find_descendant(&model, "Left Hip");
    let angle = get_transform(&hip).to_orientation().0;
    assert!(
        (angle - 90.0_f32.to_radians()).abs() < 1.0e-2,
        "A6 hip {angle}"
    );

    // A5: freefall arms out about Z. Lift the character so the state stays
    // airborne for the cross-fade.
    let root = model.find_first_child("HumanoidRootPart", false).unwrap();
    engine
        .context_mut()
        .set_property(
            &root,
            "CFrame",
            Variant::CFrame(CFrame::new(0.0, 20.0, 0.0)),
        )
        .unwrap();
    for _ in 0..2 {
        engine.advance(DT);
    }
    set(&humanoid, "Sit", Variant::Bool(false));
    engine
        .characters()
        .borrow_mut()
        .humanoid_change_state(humanoid.referent(), 5)
        .unwrap();
    for _ in 0..25 {
        engine.advance(DT);
    }
    let shoulder = find_descendant(&model, "Left Shoulder");
    let (_, _, z) = get_transform(&shoulder).to_orientation();
    assert!(
        (z - (-55.0_f32).to_radians()).abs() < 1.0e-2,
        "A5 shoulder z {z}"
    );

    // A7: a dead character holds its last pose.
    let held = get_transform(&find_descendant(&model, "Neck"));
    set(&humanoid, "BreakJointsOnDeath", Variant::Bool(false));
    engine
        .characters()
        .borrow_mut()
        .humanoid_take_damage(humanoid.referent(), 200.0)
        .unwrap();
    for _ in 0..60 {
        engine.advance(DT);
    }
    assert_eq!(get_transform(&find_descendant(&model, "Neck")), held);
}

#[test]
fn controls_mouse_lock_and_script_owned_movement() {
    // K10: Shift locks the mouse and makes movement camera-relative; the
    // character faces the camera yaw.
    let (mut engine, _model, _humanoid, root) = spawned_character();
    for _ in 0..30 {
        engine.advance(DT);
    }
    engine.push_input(vec![key(HostButtonState::Down, HostKey::ShiftLeft)]);
    engine.advance(DT);
    assert!(
        engine.player_controller().unwrap().camera().mouse_locked(),
        "K10 shift locks"
    );
    engine.push_input(vec![key(HostButtonState::Up, HostKey::ShiftLeft)]);
    engine.advance(DT);
    engine
        .player_controller_mut()
        .unwrap()
        .camera_mut()
        .set_yaw(std::f32::consts::FRAC_PI_2);
    engine.push_input(vec![key(HostButtonState::Down, HostKey::KeyW)]);
    engine.advance(DT);
    let start = get_cframe(&root).position();
    for _ in 0..120 {
        engine.advance(DT);
    }
    let end = get_cframe(&root).position();
    assert!(
        (horizontal(end - start) - vec(-8.0, 0.0, 0.0)).magnitude() < 2.0e-2,
        "K10 locked movement {:?}",
        end - start
    );
    assert!(
        (yaw_of(get_cframe(&root)) - std::f32::consts::FRAC_PI_2).abs() < 1.0e-3,
        "K10 facing"
    );

    // K11: Scriptable movement mode leaves Humanoid:Move to scripts.
    let (mut engine, model, _humanoid, _root) = spawned_character();
    let player = find_player(&engine, "Player1");
    set(
        &player,
        "DevComputerMovementMode",
        Variant::Enum(EnumValue(3)),
    );
    let humanoid = model.find_first_child_of_class("Humanoid").unwrap();
    engine
        .characters()
        .borrow_mut()
        .humanoid_move(humanoid.referent(), vec(1.0, 0.0, 0.0), false)
        .unwrap();
    engine.push_input(vec![key(HostButtonState::Down, HostKey::KeyW)]);
    engine.advance(DT);
    engine.advance(DT);
    assert_vec(
        get_vec(&humanoid, "MoveDirection"),
        vec(1.0, 0.0, 0.0),
        EPS,
        "K11 script Move",
    );

    // K12: CreateDefaultPlayerModule = false disables the native controllers.
    let (mut engine, _model, _humanoid, _root) = spawned_character();
    let starter = engine
        .context()
        .dom()
        .root()
        .get_service("StarterPlayer")
        .unwrap()
        .unwrap();
    let camera = current_camera(&engine);
    set(&starter, "CreateDefaultPlayerModule", Variant::Bool(false));
    set(
        &camera,
        "CFrame",
        Variant::CFrame(CFrame::new(3.0, 4.0, 5.0)),
    );
    engine.advance(DT);
    engine.advance(DT);
    assert_vec(
        get_cframe(&current_camera(&engine)).position(),
        vec(3.0, 4.0, 5.0),
        1.0e-6,
        "K12 disabled",
    );
}
#[test]
fn camera_offset_and_bounds_come_from_the_player() {
    let (mut engine, player, _humanoid) = preset_character(CFrame::new(0.0, 3.0, 0.0));
    set(&player, "CameraMinZoomDistance", Variant::Float32(2.0));
    set(&player, "CameraMaxZoomDistance", Variant::Float32(6.0));
    set(
        &player,
        "DevCameraOcclusionMode",
        Variant::Enum(EnumValue(1)),
    );
    engine.advance(DT);
    let controller = engine.player_controller().unwrap();
    let distance = controller.camera().distance();
    assert!((distance - 6.0).abs() < 1.0e-5, "distance {distance}");
    assert_eq!(
        controller.camera().bounds().occlusion_mode,
        1,
        "Player.DevCameraOcclusionMode reaches the camera"
    );
}
