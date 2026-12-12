//! Live client coverage over a local UDP rustblox server.
//!
//! The deterministic test starts a real `ServerSession` on a loopback UDP
//! socket, sends a small join snapshot, answers a remote event and streams a
//! `0x85` CFrame change. The client completes the real RakNet/application
//! join, imports the snapshot and runs a `LocalScript` served in
//! `ReplicatedFirst` plus one copied from `StarterPlayerScripts`.
//!
//! The live test is ignored: it needs network access and a credential.

use std::collections::HashMap;
use std::time::Duration;

use player::engine::PlaceClasses;
use player::engine::auth::{PlaceJoin, PlaceTicket};
use player::engine::live::{LiveClient, PendingJoin};
use rbx_dom::{Dom, Instance};
use rbx_math::{CFrame, Vector3};
use rbx_net::roblox::join::{JoinData, JoinSchema, NetValueLimits};
use rbx_net::roblox::{
    Globals, HistoryFrame, HumanoidState, JoinRejection, PhysicsFrame, PhysicsPacket, Referent,
    RemoteArgs, RemoteDelivery, RemoteInstance, RemoteInstances, RemoteKind, RemoteValue,
    ServerBody, ServerConfig, ServerSession, TicketRequest, TicketVerdict, UdpTransport,
    VerifiedIdentity, with_remote_events,
};
use rbx_raknet::Address;
use rbx_variant::{ProtectedString, Variant};

const DT: f64 = 1.0 / 60.0;
const SERVER_PEER: u32 = 1;
const PLAYER_ID: i64 = 9;
const PLACE_ID: i64 = 123_456;

const CLIENT_SOURCE: &str = r#"
local players = game:GetService("Players")
print("client", players.LocalPlayer.Name)
local remote = game:GetService("ReplicatedStorage"):FindFirstChild("Ping")
remote.OnClientEvent:Connect(function(text)
    print("reply", text)
end)
remote:FireServer("hello")
task.wait(0.2)
local part = workspace:FindFirstChild("Part")
local position = part.CFrame.Position
print(string.format("pos %.2f %.2f %.2f", position.X, position.Y, position.Z))
"#;

const STARTER_SOURCE: &str = "print(\"starter\")\n";

fn set(instance: &Instance, property: &str, value: Variant) {
    instance
        .load_property(property, value)
        .unwrap_or_else(|error| panic!("set {property} on {}: {error}", instance.name()));
}

fn make_script(dom: &Dom, parent: &Instance, name: &str, source: &str) -> Instance {
    let script = dom
        .create_for_load("LocalScript")
        .unwrap_or_else(|error| panic!("create {name}: {error}"));
    set(&script, "Name", Variant::String(name.to_owned()));
    set(
        &script,
        "Source",
        Variant::ProtectedString(ProtectedString(source.to_owned())),
    );
    script
        .set_parent(Some(parent))
        .unwrap_or_else(|error| panic!("parent {name}: {error}"));
    script
}

/// The server-side place: a Part, a RemoteEvent, a ReplicatedFirst
/// LocalScript and a StarterPlayerScripts template.
fn server_place() -> (Dom, Instance) {
    let dom = Dom::new(PlaceClasses::default());
    let root = dom.root();
    let replicated_first = root
        .get_service("ReplicatedFirst")
        .expect("ReplicatedFirst")
        .expect("ReplicatedFirst is a service");
    make_script(&dom, &replicated_first, "Client", CLIENT_SOURCE);

    let replicated_storage = root
        .get_service("ReplicatedStorage")
        .expect("ReplicatedStorage")
        .expect("ReplicatedStorage is a service");
    let remote = dom
        .create_for_load("RemoteEvent")
        .expect("create RemoteEvent");
    set(&remote, "Name", Variant::String("Ping".to_owned()));
    remote
        .set_parent(Some(&replicated_storage))
        .expect("parent RemoteEvent");

    let players = root
        .get_service("Players")
        .expect("Players")
        .expect("Players is a service");
    let player = dom.create_for_load("Player").expect("create Player");
    set(&player, "Name", Variant::String("Player1".to_owned()));
    set(&player, "UserId", Variant::Int64(PLAYER_ID));
    set(&player, "Neutral", Variant::Bool(true));
    player.set_parent(Some(&players)).expect("parent Player");

    let workspace = root
        .get_service("Workspace")
        .expect("Workspace")
        .expect("Workspace is a service");
    let part = dom.create_for_load("Part").expect("create Part");
    set(&part, "Name", Variant::String("Part".to_owned()));
    set(&part, "Size", Variant::Vector3(Vector3::new(4.0, 1.0, 2.0)));
    set(&part, "CFrame", Variant::CFrame(CFrame::new(0.0, 0.0, 0.0)));
    set(&part, "Anchored", Variant::Bool(true));
    part.set_parent(Some(&workspace)).expect("parent Part");

    let starter = root
        .get_service("StarterPlayer")
        .expect("StarterPlayer")
        .expect("StarterPlayer is a service");
    let starter_scripts = dom
        .create_for_load("StarterPlayerScripts")
        .expect("create StarterPlayerScripts");
    starter_scripts
        .set_parent(Some(&starter))
        .expect("parent StarterPlayerScripts");
    make_script(&dom, &starter_scripts, "Starter", STARTER_SOURCE);
    (dom, remote)
}

fn schema() -> JoinSchema {
    let database = rbx_reflection::database();
    let schema = JoinSchema::from_reflection_with_specialized(
        database,
        &[
            "Workspace",
            "Part",
            "Players",
            "Player",
            "ReplicatedFirst",
            "ReplicatedStorage",
            "LocalScript",
            "RemoteEvent",
            "StarterPlayer",
            "StarterPlayerScripts",
        ],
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
    let join = join.with_session_id(b"live-join-test".to_vec());
    PlaceTicket::from_test_parts(b"TICKET".to_vec(), join, 0)
}

/// Maps the server DOM's refs to the serialized referents the join snapshot
/// carries. `dom_to_tree` assigns preorder referents, so the two are not
/// interchangeable.
#[derive(Debug, Default)]
struct TestInstances {
    forward: HashMap<Referent, rbx_variant::Ref>,
    reverse: HashMap<rbx_variant::Ref, Referent>,
}

impl TestInstances {
    fn from_pairs(pairs: &[(Referent, rbx_variant::Ref)]) -> Self {
        let mut instances = Self::default();
        for (referent, reference) in pairs {
            instances.forward.insert(*referent, *reference);
            instances.reverse.insert(*reference, *referent);
        }
        instances
    }
}

impl RemoteInstances for TestInstances {
    fn resolve(&self, referent: Referent) -> Option<rbx_variant::Ref> {
        self.forward.get(&referent).copied()
    }

    fn referent_for(&self, reference: rbx_variant::Ref) -> Option<Referent> {
        self.reverse.get(&reference).copied()
    }
}

fn tree_ref_for(tree: &rbx_formats::Tree, class: &str, name: &str) -> rbx_variant::Ref {
    tree.items
        .iter()
        .find_map(|(referent, item)| {
            (item.class == class
                && item
                    .properties
                    .get("Name")
                    .is_some_and(|value| matches!(value, Variant::String(text) if text == name)))
            .then_some(*referent)
        })
        .unwrap_or_else(|| panic!("the join tree has no {class} named {name}"))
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

#[test]
fn a_live_client_joins_over_udp_and_runs_its_scripts() {
    let (server_dom, remote) = server_place();
    let schema = schema();
    let schema_bytes = schema
        .encode(&NetValueLimits::DEFAULT)
        .expect("encode schema");
    let roots = server_dom.root().children();
    let tree = rbx_formats::dom::dom_to_tree(&roots).expect("export server tree");
    let part_tree_ref = tree_ref_for(&tree, "Part", "Part");
    let remote_tree_ref = tree_ref_for(&tree, "RemoteEvent", "Ping");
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

    let remote_ref = remote.referent();
    let remote_referent = Referent {
        peer: SERVER_PEER,
        instance: remote_tree_ref.get() as u32,
    };
    server
        .enable_remotes(
            schema.clone(),
            Box::new(TestInstances::from_pairs(&[(remote_referent, remote_ref)])),
        )
        .expect("server remotes");
    server
        .remote_mut()
        .set_event_handler(RemoteInstance::new(remote_ref, RemoteKind::Event), true)
        .expect("server event handler");

    server
        .send_join_data(now, &join_data, &schema)
        .expect("send join data");
    server
        .send_chain(now, &[(0x10, &[0, 0, 0, 12])])
        .expect("send tag 12");
    server
        .send_chain(now, &[(0x10, &[0, 0, 0, 13])])
        .expect("send tag 13");
    let mut body = ServerBody::new(
        Referent {
            peer: SERVER_PEER,
            instance: part_tree_ref.get() as u32,
        },
        HumanoidState::Physics,
    );
    body.history.push(HistoryFrame {
        interval: 0.0,
        frame: PhysicsFrame::at(CFrame::new(10.0, 20.0, 30.0)),
    });
    server
        .send_physics(now, &PhysicsPacket::Server(vec![body]))
        .expect("send physics");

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
    let mut client = pending.finish().expect("build client");

    let mut output = Vec::new();
    drain(&mut client, &mut output);
    let mut answered = false;
    for _ in 0..60 {
        client.advance(DT);
        drain(&mut client, &mut output);
        let now = client.now_ms();
        let _ = server.poll(now).expect("server poll");
        for delivery in server.remote_mut().take_events() {
            let RemoteDelivery::Event { args, .. } = delivery else {
                continue;
            };
            assert_eq!(args.values, vec![RemoteValue::String(b"hello".to_vec())]);
            server
                .remote_mut()
                .fire_client(
                    player_ref(&server_dom),
                    RemoteInstance::new(remote_ref, RemoteKind::Event),
                    RemoteArgs::plain(vec![RemoteValue::String(b"pong".to_vec())]),
                )
                .expect("fire reply");
            answered = true;
        }
        server.send_remotes(now).expect("send remotes");
        let _ = server.poll(now).expect("server poll after send");
    }
    assert!(answered, "the server never received the client event");
    assert_eq!(
        output,
        vec![
            "client Player1",
            "starter",
            "reply pong",
            "pos 10.00 20.00 30.00",
        ]
    );

    let dom = client.engine().context().dom();
    let replica = dom
        .root()
        .find_service("Workspace")
        .expect("Workspace")
        .expect("Workspace service")
        .children()
        .into_iter()
        .find(|child| child.class_name() == "Part" && child.name() == "Part")
        .expect("replica Part");
    let Some(Variant::CFrame(replica_frame)) = replica.get_property("CFrame") else {
        panic!("replica part has no CFrame");
    };
    let position = replica_frame.position();
    assert!(
        (position.x - 10.0).abs() < 0.05
            && (position.y - 20.0).abs() < 0.05
            && (position.z - 30.0).abs() < 0.05,
        "replica position {position:?} is not the quantised server CFrame"
    );
}

fn player_ref(dom: &Dom) -> rbx_variant::Ref {
    let players = dom
        .root()
        .find_service("Players")
        .expect("Players")
        .expect("Players service");
    players
        .children()
        .into_iter()
        .find(|child| child.is_a("Player"))
        .expect("Player")
        .referent()
}

fn drain(client: &mut LiveClient, output: &mut Vec<String>) {
    for record in client.take_output() {
        match record.kind {
            rbx_script::OutputKind::Print => output.push(record.text),
            rbx_script::OutputKind::Warn => eprintln!("warning: {}", record.text),
        }
    }
    for record in client.take_errors() {
        eprintln!("error: {}", record.message);
    }
    for error in client.take_network_errors() {
        eprintln!("network: {error}");
    }
}

/// Joins a public place from the environment and prints the replica's root
/// child count.
#[test]
#[ignore = "needs network and a credential"]
fn live_join_from_the_environment_prints_the_root_child_count() {
    use player::engine::auth::{
        LiveTicketProvider, PlaceTarget, SystemTicketClock, TicketProvider, UreqTicketHttp,
        load_credential,
    };

    let Some(place) = std::env::var("RUSTBLOX_LIVE_PLACE_ID").ok() else {
        eprintln!("RUSTBLOX_LIVE_PLACE_ID is unset; skipping the live join");
        return;
    };
    let place_id = place.parse::<i64>().expect("RUSTBLOX_LIVE_PLACE_ID");
    let credential = match load_credential(None) {
        Ok(credential) => credential,
        Err(error) => {
            eprintln!("no live credential: {error}");
            return;
        }
    };
    let mut provider = LiveTicketProvider::new(UreqTicketHttp::new(), SystemTicketClock);
    let ticket = provider
        .place_ticket(&credential, &PlaceTarget::matchmaking(place_id))
        .expect("acquire place ticket");
    let mut client = LiveClient::connect(&ticket).expect("join the live place");
    let frames = std::env::var("RUSTBLOX_LIVE_FRAMES")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(30);
    client.run(frames, DT);
    for record in client.take_output() {
        println!("{}", record.text);
    }
    println!("root children: {}", client.root_child_count());
}
