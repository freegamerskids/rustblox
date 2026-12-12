//! Live `play` coverage: the window-independent frame driver over a real
//! UDP join, plus one ignored windowed smoke test.
//!
//! The deterministic test starts a `ServerSession` on a loopback UDP socket,
//! sends a join snapshot with a `Part`, a `Camera` and a `ScreenGui`, and joins
//! a `LiveClient` through a synthetic place ticket. It then drives the same
//! `FrameDriver` the window uses and checks the render input, the GUI draw
//! list and one input-driven camera move.
//!
//! The ignored test opens a real window over the same live replica and needs a
//! display and a GPU adapter.

use std::time::Duration;

use player::client::{FrameDriver, PlayHost, PlayOptions};
use player::engine::PlaceClasses;
use player::engine::auth::{PlaceJoin, PlaceTicket};
use player::engine::live::{LiveClient, PendingJoin};
use rbx_dom::{Dom, Instance};
use rbx_gui::DrawCommand;
use rbx_input::{HostButtonState, HostEvent, HostKey};
use rbx_math::{CFrame, UDim2, Vector2, Vector3};
use rbx_net::roblox::join::{JoinData, JoinSchema, NetValueLimits};
use rbx_net::roblox::{
    Globals, JoinRejection, ServerConfig, ServerSession, TicketRequest, TicketVerdict,
    UdpTransport, VerifiedIdentity, with_remote_events,
};
use rbx_raknet::Address;
use rbx_variant::{EnumValue, ProtectedString, Variant};

const DT: f64 = 1.0 / 60.0;
const SERVER_PEER: u32 = 1;
const PLAYER_ID: i64 = 9;
const PLACE_ID: i64 = 123_456;
const VIEWPORT: Vector2 = Vector2::new(800.0, 600.0);
const PART_POSITION: Vector3 = Vector3::new(10.0, 5.0, -3.0);

const CLASSES: &[&str] = &[
    "Workspace",
    "Part",
    "Camera",
    "Players",
    "Player",
    "ReplicatedFirst",
    "LocalScript",
    "StarterGui",
    "ScreenGui",
    "Frame",
    "TextLabel",
];

fn set(instance: &Instance, property: &str, value: Variant) {
    instance
        .load_property(property, value)
        .unwrap_or_else(|error| panic!("set {property} on {}: {error}", instance.name()));
}

fn make(dom: &Dom, class: &str, parent: &Instance, name: &str) -> Instance {
    let instance = dom
        .create_for_load(class)
        .unwrap_or_else(|error| panic!("create {class}: {error}"));
    set(&instance, "Name", Variant::String(name.to_owned()));
    instance
        .set_parent(Some(parent))
        .unwrap_or_else(|error| panic!("parent {name}: {error}"));
    instance
}

/// The server-side replica: a Part plus camera subject, and one ScreenGui.
fn server_place() -> Dom {
    let dom = Dom::new(PlaceClasses::default());
    let root = dom.root();

    let workspace = root
        .get_service("Workspace")
        .expect("Workspace")
        .expect("Workspace is a service");
    let part = make(&dom, "Part", &workspace, "Part");
    set(&part, "Size", Variant::Vector3(Vector3::new(4.0, 1.0, 2.0)));
    set(
        &part,
        "CFrame",
        Variant::CFrame(CFrame::new(
            PART_POSITION.x,
            PART_POSITION.y,
            PART_POSITION.z,
        )),
    );
    set(&part, "Anchored", Variant::Bool(true));

    let camera = make(&dom, "Camera", &workspace, "Camera");
    set(
        &camera,
        "CFrame",
        Variant::CFrame(CFrame::look_at(Vector3::new(0.0, 5.0, 20.0), Vector3::ZERO)),
    );
    set(&camera, "CameraType", Variant::Enum(EnumValue(5)));
    set(
        &camera,
        "CameraSubject",
        Variant::Ref(Some(part.referent())),
    );
    set(
        &workspace,
        "CurrentCamera",
        Variant::Ref(Some(camera.referent())),
    );

    let players = root
        .get_service("Players")
        .expect("Players")
        .expect("Players is a service");
    let player = make(&dom, "Player", &players, "Player1");
    set(&player, "UserId", Variant::Int64(PLAYER_ID));
    set(&player, "Neutral", Variant::Bool(true));

    let starter_gui = root
        .get_service("StarterGui")
        .expect("StarterGui")
        .expect("StarterGui is a service");
    let screen = make(&dom, "ScreenGui", &starter_gui, "Hud");
    let frame = make(&dom, "Frame", &screen, "Panel");
    set(
        &frame,
        "Size",
        Variant::UDim2(UDim2::from_offset(200.0, 100.0)),
    );
    let label = make(&dom, "TextLabel", &frame, "Message");
    set(
        &label,
        "Size",
        Variant::UDim2(UDim2::from_offset(150.0, 30.0)),
    );
    set(&label, "Text", Variant::String("live".to_owned()));

    // A script makes the boot path exercise the live host, not only the
    // replica import; the printed line stays inside the harness.
    let replicated_first = root
        .get_service("ReplicatedFirst")
        .expect("ReplicatedFirst")
        .expect("ReplicatedFirst is a service");
    let script = make(&dom, "LocalScript", &replicated_first, "Boot");
    set(
        &script,
        "Source",
        Variant::ProtectedString(ProtectedString("print(\"live boot\")".to_owned())),
    );
    dom
}

fn schema() -> JoinSchema {
    let database = rbx_reflection::database();
    let schema = JoinSchema::from_reflection_with_specialized(
        database,
        CLASSES,
        rbx_net::roblox::SPECIALIZED_PROPERTY_NAMES,
    )
    .expect("build schema");
    with_remote_events(schema).expect("add remote events")
}

fn ticket(port: u16) -> PlaceTicket {
    let mut join = PlaceJoin::default();
    join.place_id = PLACE_ID;
    join.user_id = Some(PLAYER_ID);
    join.machine_address = Some("127.0.0.1".to_owned());
    join.server_port = Some(port);
    let join = join.with_session_id(b"live-play-test".to_vec());
    PlaceTicket::from_test_parts(b"TICKET".to_vec(), join, 0)
}

fn accepting_verifier() -> Box<dyn rbx_net::roblox::TicketVerifier> {
    Box::new(|request: &TicketRequest<'_>| {
        if request.ticket == b"TICKET" {
            TicketVerdict::Accepted(VerifiedIdentity {
                player_id: request.player_id,
            })
        } else {
            TicketVerdict::Rejected(JoinRejection::InvalidTicket)
        }
    })
}

/// A server and its joined live client.
struct LiveHarness {
    server: ServerSession,
    client: LiveClient,
}

/// Starts a loopback server, joins a client and finishes the replica.
fn join_live() -> LiveHarness {
    let server_dom = server_place();
    let schema = schema();
    let schema_bytes = schema
        .encode(&NetValueLimits::DEFAULT)
        .expect("encode schema");
    let roots = server_dom.root().children();
    let tree = rbx_formats::dom::dom_to_tree(&roots).expect("export server tree");
    let join_data = JoinData::from_tree(&tree, &schema, SERVER_PEER, &NetValueLimits::DEFAULT)
        .expect("build join data");

    let transport = UdpTransport::bind("127.0.0.1:0").expect("bind server socket");
    let address = transport.local_address().expect("server address");
    let port = match address {
        Address::V4 { port, .. } => port,
        other => panic!("unexpected server address {other:?}"),
    };
    let mut server = ServerSession::new(
        Box::new(transport),
        0x0123_4567_89AB_CDEF,
        ServerConfig {
            schema: schema_bytes,
            globals: Globals {
                peer_id: SERVER_PEER,
                ..Globals::default()
            },
            ..ServerConfig::default()
        },
        accepting_verifier(),
    );

    let ticket = ticket(port);
    let mut pending = PendingJoin::connect(&ticket).expect("open transport");
    let mut now = 100u64;
    for _ in 0..5_000 {
        let _ = server.poll(now).expect("server poll");
        let _ = pending.poll(now).expect("client poll");
        if server.joined().is_some() && pending.is_joined() {
            break;
        }
        now += 1;
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(server.joined().is_some(), "server did not join");
    assert!(pending.is_joined(), "client did not join");

    server
        .send_join_data(now, &join_data, &schema)
        .expect("send join data");
    server
        .send_chain(now, &[(0x10, &[0, 0, 0, 12])])
        .expect("send tag 12");
    server
        .send_chain(now, &[(0x10, &[0, 0, 0, 13])])
        .expect("send tag 13");

    for _ in 0..2_000 {
        let _ = server.poll(now).expect("server poll");
        let _ = pending.poll(now).expect("client poll");
        if pending.is_ready() {
            break;
        }
        now += 1;
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(pending.is_ready(), "client did not receive the join data");
    let client = pending.finish().expect("build client");
    LiveHarness { server, client }
}

/// Makes sure the live replica has a current camera with the Part as subject.
///
/// A join snapshot need not carry `Workspace.CurrentCamera`; the stock client
/// creates its own camera. The controller creates one too, but without a
/// character it has no subject, so this test wires the replicated Part as the
/// explicit `CameraSubject` to make the input-driven move observable.
fn wire_camera(client: &LiveClient) {
    let dom = client.engine().context().dom();
    let workspace = dom
        .root()
        .find_service("Workspace")
        .expect("Workspace")
        .expect("Workspace is a service");
    let camera = workspace
        .children()
        .into_iter()
        .find(|child| child.class_name() == "Camera")
        .unwrap_or_else(|| {
            let camera = dom.create_for_load("Camera").expect("create Camera");
            camera.set_parent(Some(&workspace)).expect("parent Camera");
            camera
        });
    set(&camera, "CameraType", Variant::Enum(EnumValue(5)));
    let part = workspace
        .children()
        .into_iter()
        .find(|child| child.is_a("BasePart") && child.name() == "Part")
        .expect("replica Part");
    set(
        &camera,
        "CameraSubject",
        Variant::Ref(Some(part.referent())),
    );
    workspace
        .load_property("CurrentCamera", Variant::Ref(Some(camera.referent())))
        .expect("set CurrentCamera");
}

fn arrow_right() -> HostEvent {
    HostEvent::Key {
        physical: HostKey::ArrowRight,
        state: HostButtonState::Down,
        repeat: false,
    }
}

#[test]
fn a_headless_play_frame_draws_the_live_replica_and_moves_the_camera() {
    let LiveHarness { server, client } = join_live();
    wire_camera(&client);
    let mut host: Box<dyn PlayHost> = Box::new(client);
    let boot = host.drain_output();
    assert_eq!(boot.stdout, vec!["[client1] live boot".to_owned()]);
    assert!(boot.stderr.is_empty(), "unexpected live stderr: {boot:?}");

    let mut driver = FrameDriver::new(VIEWPORT);
    driver
        .set_viewport(&mut *host, VIEWPORT)
        .expect("client size");
    let camera_viewport = host
        .engine()
        .context()
        .dom()
        .root()
        .find_service("Workspace")
        .expect("Workspace")
        .expect("Workspace is a service")
        .get_property("CurrentCamera");
    let Some(Variant::Ref(Some(camera_referent))) = camera_viewport else {
        panic!("the live camera disappeared");
    };
    let camera = host
        .engine()
        .context()
        .dom()
        .instance(camera_referent)
        .expect("live Camera");
    assert_eq!(
        camera.get_property("ViewportSize"),
        Some(Variant::Vector2(VIEWPORT))
    );
    let font = player::engine::MonospaceFontMetrics::default();

    let first = driver
        .advance(&mut *host, DT, Vec::new(), &font)
        .expect("first live frame");
    assert_eq!(first.frame_index, 0);
    assert!((first.frame_delta - DT as f32).abs() < 1e-6);
    assert_eq!(first.viewport, VIEWPORT);

    let part = first
        .input
        .scene
        .parts
        .iter()
        .find(|part| part.path.contains("Part"))
        .expect("the replica Part reaches the render input");
    let position = part.cframe.position();
    assert!(
        (position - PART_POSITION).magnitude() < 0.05,
        "replica Part is at {position:?}, not {PART_POSITION:?}"
    );
    let camera = first
        .input
        .camera
        .as_ref()
        .expect("the current camera produces a render camera");
    let before = camera.cframe.position();
    assert!(
        first
            .gui
            .draw_list
            .commands
            .iter()
            .any(|command| matches!(command, DrawCommand::Text(_))),
        "the ScreenGui TextLabel reaches the draw list"
    );
    assert!(
        first
            .gui
            .draw_list
            .commands
            .iter()
            .any(|command| matches!(command, DrawCommand::Rect(_))),
        "the ScreenGui Frame rectangle reaches the draw list"
    );

    let second = driver
        .advance(&mut *host, DT, vec![arrow_right()], &font)
        .expect("second live frame");
    let after = second
        .input
        .camera
        .as_ref()
        .expect("the second frame keeps the camera")
        .cframe
        .position();
    assert!(
        (after - before).magnitude() > 0.01,
        "ArrowRight moved the camera from {before:?} to {after:?}"
    );

    // Keep the server alive for the whole client run; no further polling is
    // needed because the join is complete.
    let _server = server;
}

#[cfg(any(
    target_os = "linux",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly"
))]
fn test_event_loop() -> Result<winit::event_loop::EventLoop<()>, winit::error::EventLoopError> {
    use winit::platform::wayland::EventLoopBuilderExtWayland;
    use winit::platform::x11::EventLoopBuilderExtX11;
    let mut builder = winit::event_loop::EventLoop::builder();
    EventLoopBuilderExtX11::with_any_thread(&mut builder, true);
    EventLoopBuilderExtWayland::with_any_thread(&mut builder, true);
    builder.build()
}

#[cfg(any(
    target_os = "linux",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly"
))]
#[test]
#[ignore = "requires a window system (X11 or Wayland), a GPU adapter and a live replica"]
fn a_windowed_live_play_presents_frames() {
    let LiveHarness { server, client } = join_live();
    wire_camera(&client);
    let options = PlayOptions {
        place: std::path::PathBuf::new(),
        width: 64,
        height: 64,
        fps_cap: 0,
        session_clients: 1,
        content_dir: None,
        fetch_assets: false,
        asset_cache_dir: "rbx-assets-cache".into(),
        user_id: None,
        credential_file: None,
        content_packages: false,
        content_cache_dir: "rbx-corescripts-cache".into(),
        client_version: None,
        mute: true,
        audio: player::client::AudioMode::default(),
        audio_capture: None,
        corescripts_dir: None,
        corescripts_source: None,
        corescripts_origin: rbx_coregui::CoreScriptOrigin::default(),
        playerscripts: player::engine::PlayerScriptsMode::default(),
        locale: "en-us".to_owned(),
        flag_overrides: Vec::new(),
        touch: false,
        max_frames: Some(2),
    };
    let event_loop = match test_event_loop() {
        Ok(event_loop) => event_loop,
        Err(error) => {
            eprintln!("skipping the windowed live test: no window system: {error}");
            return;
        }
    };
    let mut stdout = std::io::sink();
    let mut stderr = std::io::sink();
    match player::client::run_play_live_with_event_loop(
        client,
        options,
        event_loop,
        &mut stdout,
        &mut stderr,
    ) {
        Ok(()) => {}
        Err(
            player::client::PlayError::Display(_)
            | player::client::PlayError::Window(_)
            | player::client::PlayError::Gpu(_)
            | player::client::PlayError::Surface(_),
        ) => {
            eprintln!("skipping the windowed live test: no display or GPU adapter");
            return;
        }
        Err(other) => panic!("windowed live play failed: {other}"),
    }
    let _server = server;
}
