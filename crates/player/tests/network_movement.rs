//! Networked character movement: client intent drives the server character
//! and the authoritative state comes back to every client.

use player::engine::{self, Session};
use rbx_dom::{Dom, Instance};
use rbx_input::{HostButtonState, HostEvent, HostKey};
use rbx_math::{CFrame, Vector3};
use rbx_variant::Variant;

/// One deterministic simulated frame, matching the native controller tests.
const DT: f64 = 1.0 / 240.0;
const EPS: f32 = 1.0e-3;
/// `HumanoidStateType.Jumping`.
const JUMPING: u32 = 3;
/// `HumanoidStateType.Running`.
const RUNNING: u32 = 8;

fn set(instance: &Instance, property: &str, value: Variant) {
    instance
        .load_property(property, value)
        .unwrap_or_else(|error| panic!("set {property}: {error}"));
}

fn key(state: HostButtonState, physical: HostKey) -> HostEvent {
    HostEvent::Key {
        physical,
        state,
        repeat: false,
    }
}

fn add_floor(dom: &Dom) {
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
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
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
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

fn place() -> Dom {
    let dom = Dom::new(engine::PlaceClasses::default());
    add_floor(&dom);
    add_spawn(&dom);
    dom
}

fn find_workspace_child(dom: &Dom, name: &str) -> Instance {
    dom.root()
        .get_service("Workspace")
        .unwrap()
        .unwrap()
        .find_first_child(name, false)
        .unwrap_or_else(|| panic!("{name} is not in Workspace"))
}

fn find_player(dom: &Dom, name: &str) -> Instance {
    dom.root()
        .get_service("Players")
        .unwrap()
        .unwrap()
        .find_first_child(name, false)
        .unwrap_or_else(|| panic!("{name} is not in Players"))
}

fn character_of(dom: &Dom, name: &str) -> Instance {
    let player = find_player(dom, name);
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

fn humanoid_state(session: &Session, client: usize, character_name: &str) -> Option<u32> {
    let dom = session.client(client)?.context().dom().clone();
    let character = find_workspace_child(&dom, character_name);
    let humanoid = character.find_first_child_of_class("Humanoid")?;
    session
        .client(client)?
        .characters()
        .borrow()
        .state_of(humanoid.referent())
}

#[test]
fn client_movement_reaches_the_authoritative_character() {
    let mut session = Session::new(place(), 1, DT).expect("session");
    session.run(240);

    let server_dom = session.server().context().dom().clone();
    let server_root = root_of(&character_of(&server_dom, "Player1"));
    let client_dom = session.client(0).expect("client").context().dom().clone();
    let client_root = root_of(&find_workspace_child(&client_dom, "Player1"));
    let client_start = position(&client_root);

    session
        .client_mut(0)
        .expect("client")
        .push_input(vec![key(HostButtonState::Down, HostKey::KeyW)]);
    // One frame produces the intent, one sends it, and the third applies it.
    session.run(3);
    let start = position(&server_root);
    session.run(60);
    let moved = horizontal(position(&server_root) - start);
    assert!(
        (moved.magnitude() - 4.0).abs() < 0.02,
        "W moved the server character {moved:?}, expected 4 studs"
    );

    session
        .client_mut(0)
        .expect("client")
        .push_input(vec![key(HostButtonState::Up, HostKey::KeyW)]);
    session.run(4);

    let server_end = position(&server_root);
    let client_end = position(&client_root);
    assert!(
        (client_end - server_end).magnitude() < EPS,
        "the client replica {client_end:?} does not show the server pose {server_end:?}"
    );
    assert!(
        horizontal(client_end - client_start).magnitude() > 3.0,
        "the client never observed the replicated movement"
    );
}

#[test]
fn remote_client_observes_the_jumping_state() {
    let mut session = Session::new(place(), 2, DT).expect("session");
    session.run(240);

    let server_dom = session.server().context().dom().clone();
    let server_character = character_of(&server_dom, "Player1");
    let server_humanoid = server_character
        .find_first_child_of_class("Humanoid")
        .expect("server humanoid");
    assert_eq!(humanoid_state(&session, 1, "Player1"), Some(RUNNING));

    session
        .client_mut(0)
        .expect("client")
        .push_input(vec![key(HostButtonState::Down, HostKey::Space)]);

    let mut observed = false;
    for _ in 0..30 {
        session.run(1);
        if humanoid_state(&session, 1, "Player1") == Some(JUMPING) {
            observed = true;
            break;
        }
    }
    assert!(
        observed,
        "remote client never observed the authoritative Jumping state"
    );
    assert_eq!(
        session
            .server()
            .characters()
            .borrow()
            .state_of(server_humanoid.referent()),
        Some(JUMPING)
    );

    session
        .client_mut(0)
        .expect("client")
        .push_input(vec![key(HostButtonState::Up, HostKey::Space)]);
}

#[test]
fn intent_cannot_move_another_players_character() {
    let mut session = Session::new(place(), 2, DT).expect("session");
    session.run(240);

    let server_dom = session.server().context().dom().clone();
    let first = root_of(&character_of(&server_dom, "Player1"));
    let second = root_of(&character_of(&server_dom, "Player2"));
    let first_start = position(&first);
    let second_start = position(&second);

    session
        .client_mut(0)
        .expect("client")
        .push_input(vec![key(HostButtonState::Down, HostKey::KeyW)]);
    session.run(60);

    assert!(
        horizontal(position(&first) - first_start).magnitude() > 3.0,
        "the sender's character did not move"
    );
    assert!(
        horizontal(position(&second) - second_start).magnitude() < EPS,
        "client 1 moved client 2's character"
    );
}

#[test]
fn magnitude_is_clamped_by_the_server() {
    let dom = place();
    let players = dom.root().get_service("Players").unwrap().unwrap();
    let player = dom.create_for_load("Player").unwrap();
    set(&player, "Name", Variant::String("Player1".to_owned()));
    player.set_parent(Some(&players)).unwrap();
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let model = dom.create_for_load("Model").unwrap();
    set(&model, "Name", Variant::String("Player1".to_owned()));
    model.set_parent(Some(&workspace)).unwrap();
    let humanoid = dom.create_for_load("Humanoid").unwrap();
    humanoid.set_parent(Some(&model)).unwrap();
    set(&player, "Character", Variant::Ref(Some(model.referent())));

    let mut server = rbx_net::ReplicationServer::from_dom(dom.clone());
    let (server_end, client_end) = rbx_net::LoopbackTransport::pair();
    let _id = server.connect(Box::new(server_end), Some(&player)).unwrap();
    let mut client = rbx_net::ReplicationClient::new(Box::new(client_end));
    client.send().unwrap();
    server.receive().unwrap();
    server.send().unwrap();
    client.receive().unwrap();

    client.queue_character_intent(rbx_net::CharacterIntent {
        sequence: 1,
        movement: [1000.0, 0.0, 0.0],
        jump: false,
        rotation: rbx_net::CharacterRotation::MovementRelative,
        root_yaw: None,
    });
    client.send().unwrap();
    server.receive().unwrap();
    let events = server.take_events();
    let intent = events
        .iter()
        .find_map(|event| match event {
            rbx_net::ServerEvent::CharacterIntent {
                humanoid, intent, ..
            } => Some((*humanoid, *intent)),
            _ => None,
        })
        .expect("validated intent");
    assert_eq!(intent.0, humanoid.referent());
    let length = (intent.1.movement[0].powi(2) + intent.1.movement[2].powi(2)).sqrt();
    assert!((length - 1.0).abs() < 1.0e-6, "movement length {length}");
}
