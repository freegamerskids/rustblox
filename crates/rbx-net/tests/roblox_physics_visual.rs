//! End-to-end coverage for the `0x85` physics channel and the specialised
//! visual/network-state property channel over the in-memory session.

use std::cell::RefCell;
use std::rc::Rc;

use rbx_dom::{Dom, Instance};
use rbx_math::{CFrame, Color3, Vector3};
use rbx_net::roblox::join::{SchemaClass, SchemaEnum, SchemaProperty, WireType};
use rbx_net::roblox::{
    ApplicationHandler, ApplicationMessage, ChildBody, ClientConfig, ClientSession, Error, Globals,
    HistoryFrame, HumanoidState, Impairment, JoinDataLimits, JoinSchema, MemoryTransport,
    NetworkStateTracker, NetworkStateUpdate, PhysicsDirection, PhysicsMessage, PhysicsPacket,
    PhysicsReplica, PhysicsSnapshot, Referent, ServerBody, ServerConfig, ServerSession,
    TicketRequest, TicketVerdict, TicketVerifier, VerifiedIdentity, VisualProperty, VisualQueue,
    VisualReplica, VisualUpdate, schema_with_specialized,
};
use rbx_variant::{EnumValue, Variant};

type Captured = Rc<RefCell<Vec<(u8, Vec<u8>)>>>;

fn captured_handler() -> (Captured, Box<dyn ApplicationHandler>) {
    let log: Captured = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&log);
    let handler: Box<dyn ApplicationHandler> = Box::new(move |message: ApplicationMessage<'_>| {
        let (id, body) = match message {
            ApplicationMessage::ChainItem { id, body }
            | ApplicationMessage::Message { id, body } => (id, body),
            ApplicationMessage::ChainRemainder { id, rest } => (id, rest),
            ApplicationMessage::CompressedBatch { bytes } => (0x16, bytes),
            ApplicationMessage::Schema { bytes, .. } => (0x97, bytes),
        };
        sink.borrow_mut().push((id, body.to_vec()));
    });
    (log, handler)
}

fn accepting_verifier() -> Box<dyn TicketVerifier> {
    Box::new(|request: &TicketRequest<'_>| {
        if request.ticket == b"TICKET" {
            TicketVerdict::Accepted(VerifiedIdentity {
                player_id: request.player_id,
            })
        } else {
            TicketVerdict::Rejected(rbx_net::roblox::JoinRejection::InvalidTicket)
        }
    })
}

struct Harness {
    client: ClientSession,
    server: ServerSession,
    schema: JoinSchema,
    log: Captured,
    now: u64,
}

impl Harness {
    fn new() -> Self {
        let schema =
            schema_with_specialized(rbx_reflection::database(), &["Model", "Part", "Humanoid"])
                .expect("specialised schema");
        Self::with_schema(schema)
    }

    fn with_schema(schema: JoinSchema) -> Self {
        let limits = JoinDataLimits::DEFAULT;
        let bytes = schema.encode(&limits).expect("schema bytes");
        let schema = JoinSchema::decode(&bytes, &limits).expect("schema decode");
        let (client_transport, server_transport) =
            MemoryTransport::pair_with(11, Impairment::perfect());
        let client = ClientSession::new(
            Box::new(client_transport),
            MemoryTransport::SERVER,
            0x0123_4567_89AB_CDEF,
            ClientConfig {
                ticket: b"TICKET".to_vec(),
                player_id: 12_345,
                ..ClientConfig::default()
            },
        );
        let server = ServerSession::new(
            Box::new(server_transport),
            0x0FED_CBA9_8765_4321,
            ServerConfig {
                schema: bytes,
                globals: Globals {
                    peer_id: 1,
                    ..Globals::default()
                },
                ..ServerConfig::default()
            },
            accepting_verifier(),
        );
        let (log, handler) = captured_handler();
        let mut harness = Self {
            client,
            server,
            schema,
            log,
            now: 0,
        };
        harness.client.set_application_handler(handler);
        let (_, server_handler) = captured_handler();
        harness.server.set_application_handler(server_handler);
        harness.join();
        harness
    }

    fn poll(&mut self) -> Result<(), Error> {
        self.now += 1;
        let now = self.now;
        self.client.poll(now)?;
        self.server.poll(now)?;
        Ok(())
    }

    fn join(&mut self) {
        for _ in 0..60_000 {
            if self.client.is_joined() && self.server.is_joined() {
                return;
            }
            self.poll().expect("poll during join");
        }
        panic!(
            "join did not complete: client={:?} server={:?}",
            self.client.state(),
            self.server.state()
        );
    }

    fn settle(&mut self) {
        for _ in 0..96 {
            self.poll().expect("poll");
        }
    }

    fn physics_messages(&self) -> Vec<PhysicsMessage> {
        self.log
            .borrow()
            .iter()
            .filter(|(id, _)| matches!(id, 0x85 | 0x1B))
            .map(|(id, body)| {
                let mut message = Vec::with_capacity(body.len() + 1);
                message.push(*id);
                message.extend_from_slice(body);
                PhysicsMessage::decode(
                    &message,
                    PhysicsDirection::ServerToClient,
                    &rbx_net::roblox::PhysicsLimits::DEFAULT,
                )
                .expect("physics message")
            })
            .collect()
    }

    fn property_bodies(&self) -> Vec<Vec<u8>> {
        self.log
            .borrow()
            .iter()
            .filter(|(id, _)| *id == 0x03)
            .map(|(_, body)| body.clone())
            .collect()
    }

    fn clear_log(&self) {
        self.log.borrow_mut().clear();
    }
}

fn referent(instance: &Instance) -> Referent {
    Referent {
        peer: 1,
        instance: instance.referent().get() as u32,
    }
}

fn frame_of(instance: &Instance) -> rbx_net::roblox::PhysicsFrame {
    let cframe = match instance.get_property_for_load("CFrame") {
        Some(Variant::CFrame(cframe)) => cframe,
        _ => panic!("CFrame"),
    };
    let linear = match instance.get_property_for_load("AssemblyLinearVelocity") {
        Some(Variant::Vector3(value)) => value,
        _ => Vector3::ZERO,
    };
    let angular = match instance.get_property_for_load("AssemblyAngularVelocity") {
        Some(Variant::Vector3(value)) => value,
        _ => Vector3::ZERO,
    };
    rbx_net::roblox::PhysicsFrame::new(cframe, linear, angular)
}

struct ServerWorld {
    model: Instance,
    root: Instance,
    child: Instance,
}

fn server_world() -> ServerWorld {
    let dom = Dom::with_reflection();
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let model = dom
        .new_instance_with_parent("Model", Some(&workspace))
        .unwrap();
    let _humanoid = dom
        .new_instance_with_parent("Humanoid", Some(&model))
        .unwrap();
    let root = dom.new_instance_with_parent("Part", Some(&model)).unwrap();
    root.set_property("Name", Variant::String("Root".to_owned()))
        .unwrap();
    root.set_property("CFrame", Variant::CFrame(CFrame::new(10.0, 20.0, 30.0)))
        .unwrap();
    root.set_property(
        "AssemblyLinearVelocity",
        Variant::Vector3(Vector3::new(1.5, -0.5, 2.0)),
    )
    .unwrap();
    root.set_property(
        "AssemblyAngularVelocity",
        Variant::Vector3(Vector3::new(0.25, 0.5, -0.25)),
    )
    .unwrap();
    root.set_property("Size", Variant::Vector3(Vector3::new(4.0, 5.0, 6.0)))
        .unwrap();
    root.set_property("Color", Variant::Color3(Color3::new(0.2, 0.4, 0.6)))
        .unwrap();
    let child = dom.new_instance_with_parent("Part", Some(&root)).unwrap();
    child
        .set_property("Name", Variant::String("Child".to_owned()))
        .unwrap();
    child
        .set_property("CFrame", Variant::CFrame(CFrame::new(2.0, 3.0, 4.0)))
        .unwrap();
    let _ = dom;
    ServerWorld { model, root, child }
}

struct ClientWorld {
    dom: Dom,
    humanoid: Instance,
    root: Instance,
    child: Instance,
}

fn client_world() -> ClientWorld {
    let dom = Dom::with_reflection();
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let model = dom
        .new_instance_with_parent("Model", Some(&workspace))
        .unwrap();
    let humanoid = dom
        .new_instance_with_parent("Humanoid", Some(&model))
        .unwrap();
    let root = dom.new_instance_with_parent("Part", Some(&model)).unwrap();
    let child = dom.new_instance_with_parent("Part", Some(&root)).unwrap();
    ClientWorld {
        dom,
        humanoid,
        root,
        child,
    }
}

fn snapshot(server: &ServerWorld) -> PhysicsSnapshot {
    let root_frame = frame_of(&server.root);
    let child_frame = frame_of(&server.child);
    let mut body = ServerBody::new(referent(&server.root), HumanoidState::Jumping);
    body.history.push(HistoryFrame::new(0.05, root_frame));
    body.history.push(HistoryFrame::new(0.05, root_frame));
    body.children
        .push(ChildBody::new(referent(&server.child), child_frame));
    let mut snapshot = PhysicsSnapshot::new();
    snapshot.push(body);
    snapshot
}

#[test]
fn physics_snapshot_reaches_replica_without_echo() {
    let mut harness = Harness::new();
    let server = server_world();
    let client = client_world();

    let mut replica = PhysicsReplica::new(1);
    replica.bind(referent(&server.root), client.root.referent());
    replica.bind(referent(&server.child), client.child.referent());

    harness.clear_log();
    harness
        .server
        .send_physics_snapshot(harness.now + 1, &snapshot(&server))
        .expect("send snapshot");
    harness.settle();

    let messages = harness.physics_messages();
    assert_eq!(messages.len(), 1, "one assembly packet");
    let packet = &messages[0].packet;
    let PhysicsPacket::Server(bodies) = packet else {
        panic!("server physics packet");
    };
    assert_eq!(bodies.len(), 1);
    let report = replica.apply(&client.dom, packet).expect("apply");
    assert!(report.skipped.is_empty(), "skipped: {:?}", report.skipped);
    assert_eq!(report.applied.len(), 2, "root and child");
    assert_eq!(report.humanoids.len(), 1);

    let root_frame = match client.root.get_property_for_load("CFrame") {
        Some(Variant::CFrame(cframe)) => cframe,
        _ => panic!("client root CFrame"),
    };
    let server_frame = frame_of(&server.root);
    assert!(
        root_frame.fuzzy_eq_with(server_frame.cframe, 0.02),
        "root cframe {root_frame:?} vs {:?}",
        server_frame.cframe
    );
    let linear = match client.root.get_property_for_load("AssemblyLinearVelocity") {
        Some(Variant::Vector3(value)) => value,
        _ => panic!("linear velocity"),
    };
    assert!((linear.x - server_frame.linear_velocity.x).abs() < 0.01);
    assert!((linear.y - server_frame.linear_velocity.y).abs() < 0.01);
    assert!((linear.z - server_frame.linear_velocity.z).abs() < 0.01);
    assert_eq!(
        client
            .humanoid
            .get_property_for_load("NetworkHumanoidState"),
        Some(Variant::Enum(EnumValue(3)))
    );
    let child_frame = match client.child.get_property_for_load("CFrame") {
        Some(Variant::CFrame(cframe)) => cframe,
        _ => panic!("child cframe"),
    };
    assert!(child_frame.fuzzy_eq_with(CFrame::new(2.0, 3.0, 4.0), 0.02));

    // Applying a remote frame must not produce an upload.
    assert!(
        replica
            .encode_upload(
                &client.dom,
                &[referent(&server.root)],
                &rbx_net::roblox::PhysicsLimits::DEFAULT,
            )
            .expect("upload")
            .is_none(),
        "remote state echoed back"
    );

    // A local move is an upload, and its body carries the new transform.
    client
        .root
        .set_property("CFrame", Variant::CFrame(CFrame::new(50.0, 20.0, 30.0)))
        .unwrap();
    let upload = replica
        .encode_upload(
            &client.dom,
            &[referent(&server.root)],
            &rbx_net::roblox::PhysicsLimits::DEFAULT,
        )
        .expect("upload")
        .expect("local move");
    let PhysicsPacket::Client(bodies) = upload else {
        panic!("client upload");
    };
    assert_eq!(bodies.len(), 1);
    assert!(
        bodies[0]
            .frame
            .cframe
            .fuzzy_eq_with(CFrame::new(50.0, 20.0, 30.0), 0.02)
    );
    assert!(
        replica
            .encode_upload(
                &client.dom,
                &[referent(&server.root)],
                &rbx_net::roblox::PhysicsLimits::DEFAULT,
            )
            .expect("upload")
            .is_none(),
        "one local move produced two uploads"
    );
    let _ = client.child;
}

#[test]
fn visual_properties_reach_replica_and_coalesce() {
    let mut harness = Harness::new();
    let server = server_world();
    let client = client_world();
    let mut replica = VisualReplica::new(1);
    replica.bind(referent(&server.root), client.root.referent());
    replica.bind(referent(&server.child), client.child.referent());

    // The join set excludes the NotReplicated visual properties.
    let tree = rbx_formats::dom::dom_to_tree([&server.model]).expect("tree");
    let join =
        rbx_net::roblox::JoinData::from_tree(&tree, &harness.schema, 1, &JoinDataLimits::DEFAULT)
            .expect("join data");
    for instance in &join.instances {
        assert!(
            !instance.properties.contains_key("Size") && !instance.properties.contains_key("Color"),
            "join creation set carried a visual property"
        );
    }

    let mut queue = VisualQueue::new();
    queue.push(
        "Part",
        VisualUpdate::new(
            referent(&server.root),
            VisualProperty::Size,
            Variant::Vector3(Vector3::new(4.0, 5.0, 6.0)),
        ),
    );
    queue.push(
        "Part",
        VisualUpdate::new(
            referent(&server.root),
            VisualProperty::Size,
            Variant::Vector3(Vector3::new(7.0, 8.0, 9.0)),
        ),
    );
    queue.push(
        "Part",
        VisualUpdate::new(
            referent(&server.root),
            VisualProperty::Color,
            Variant::Color3(Color3::new(0.1, 0.2, 0.3)),
        ),
    );
    assert_eq!(queue.len(), 2, "Size coalesces to one entry");

    harness.clear_log();
    harness
        .server
        .send_visual_queue(
            harness.now + 1,
            &harness.schema,
            &queue,
            &JoinDataLimits::DEFAULT,
        )
        .expect("send visuals");
    harness.settle();
    let bodies = harness.property_bodies();
    assert_eq!(bodies.len(), 1, "one chain remainder");
    let mut applied = 0;
    for body in &bodies {
        applied += replica
            .apply_chain(&client.dom, &harness.schema, body, &JoinDataLimits::DEFAULT)
            .expect("apply");
    }
    assert_eq!(applied, 2);
    assert_eq!(
        client.root.get_property_for_load("Size"),
        Some(Variant::Vector3(Vector3::new(7.0, 8.0, 9.0)))
    );
    assert_eq!(
        client.root.get_property_for_load("Color"),
        Some(Variant::Color3(Color3::new(0.1, 0.2, 0.3)))
    );
    assert_eq!(
        replica.applied(client.root.referent(), VisualProperty::Size),
        Some(&Variant::Vector3(Vector3::new(7.0, 8.0, 9.0)))
    );

    // Re-encoding the same queue is deterministic and keeps the order.
    let again = queue
        .encode_bodies(&harness.schema, &JoinDataLimits::DEFAULT)
        .expect("encode");
    assert_eq!(again.len(), 2);
    for body in &again {
        let decoded = VisualUpdate::decode_body(&harness.schema, body, &JoinDataLimits::DEFAULT)
            .expect("decode again");
        assert!(matches!(
            decoded.property,
            VisualProperty::Size | VisualProperty::Color
        ));
    }
}

#[test]
fn colliding_visual_properties_use_class_relative_global_entries() {
    let schema = JoinSchema::default()
        .with_enums(vec![SchemaEnum::new("PartType", 3)])
        .expect("enums")
        .with_classes(vec![
            SchemaClass::new("Other").with_properties(vec![
                SchemaProperty::new("Color", WireType::BRICK_COLOR),
                SchemaProperty::new("Shape", WireType::FLOAT),
                SchemaProperty::new("Size", WireType::UDIM2),
            ]),
            SchemaClass::new("Part").with_properties(vec![
                SchemaProperty::new("Size", WireType::SIMPLE_VECTOR3),
                SchemaProperty::new("Color", WireType::COLOR3),
                SchemaProperty::new("Shape", WireType::ENUM).with_enum_id(0),
            ]),
        ])
        .expect("colliding schema");
    let limits = JoinDataLimits::DEFAULT;
    let bytes = schema.encode(&limits).expect("schema bytes");
    let schema = JoinSchema::decode(&bytes, &limits).expect("schema round-trip");

    // The two classes keep separate declarations for the same names.
    assert_eq!(
        schema
            .global_property_for_class("Other", "Color")
            .map(|property| property.wire_type()),
        Some(WireType::BRICK_COLOR)
    );
    assert_eq!(
        schema
            .global_property_for_class("Part", "Color")
            .map(|property| property.wire_type()),
        Some(WireType::COLOR3)
    );
    assert_ne!(
        schema.global_property_index_for_class("Other", "Color"),
        schema.global_property_index_for_class("Part", "Color")
    );
    assert_eq!(
        schema
            .global_property_for_class("Part", "Shape")
            .map(|property| property.wire_type()),
        Some(WireType::ENUM)
    );
    assert_ne!(
        schema.global_property_index_for_class("Other", "Shape"),
        schema.global_property_index_for_class("Part", "Shape")
    );
    assert_eq!(
        schema
            .global_property_for_class("Part", "Size")
            .map(|property| property.wire_type()),
        Some(WireType::SIMPLE_VECTOR3)
    );
    assert_eq!(
        schema
            .global_property_for_class("Other", "Size")
            .map(|property| property.wire_type()),
        Some(WireType::UDIM2)
    );
    assert_ne!(
        schema.global_property_index_for_class("Other", "Size"),
        schema.global_property_index_for_class("Part", "Size")
    );

    let mut harness = Harness::with_schema(schema);
    let server = server_world();
    let client = client_world();
    let mut replica = VisualReplica::new(1);
    replica.bind(referent(&server.root), client.root.referent());
    replica.bind(referent(&server.child), client.child.referent());

    let mut queue = VisualQueue::new();
    queue.push(
        "Part",
        VisualUpdate::new(
            referent(&server.root),
            VisualProperty::Color,
            Variant::Color3(Color3::new(0.7, 0.8, 0.9)),
        ),
    );
    queue.push(
        "Part",
        VisualUpdate::new(
            referent(&server.root),
            VisualProperty::Shape,
            Variant::Enum(EnumValue(2)),
        ),
    );

    harness.clear_log();
    harness
        .server
        .send_visual_queue(harness.now + 1, &harness.schema, &queue, &limits)
        .expect("send visuals");
    harness.settle();
    let bodies = harness.property_bodies();
    assert_eq!(bodies.len(), 1, "one chain remainder");
    assert!(
        harness.log.borrow().iter().all(|(id, _)| *id != 0x0B),
        "a creation record was needed"
    );
    let applied = replica
        .apply_chain(&client.dom, &harness.schema, &bodies[0], &limits)
        .expect("apply visuals");
    assert_eq!(applied, 2, "colour and shape applied");
    assert_eq!(
        client.root.get_property_for_load("Color"),
        Some(Variant::Color3(Color3::new(0.7, 0.8, 0.9)))
    );
    assert_eq!(
        client.root.get_property_for_load("Shape"),
        Some(Variant::Enum(EnumValue(2)))
    );
}

#[test]
fn color_wire_type_follows_the_class_entry() {
    let schema = JoinSchema::new(vec![
        SchemaClass::new("Part")
            .with_properties(vec![SchemaProperty::new("Color", WireType::COLOR3)]),
        SchemaClass::new("MeshPart")
            .with_properties(vec![SchemaProperty::new("Color", WireType::COLOR3UINT8)]),
    ])
    .expect("schema");
    assert_eq!(
        schema
            .global_property_for_class("Part", "Color")
            .map(|property| property.wire_type()),
        Some(WireType::COLOR3)
    );
    assert_eq!(
        schema
            .global_property_for_class("MeshPart", "Color")
            .map(|property| property.wire_type()),
        Some(WireType::COLOR3UINT8)
    );
    assert_ne!(
        schema.global_property_index_for_class("Part", "Color"),
        schema.global_property_index_for_class("MeshPart", "Color")
    );

    let limits = JoinDataLimits::DEFAULT;
    let referent = Referent {
        peer: 1,
        instance: 7,
    };
    let floating = Variant::Color3(Color3::new(0.25, 0.5, 0.75));
    let body = VisualUpdate::new(referent, VisualProperty::Color, floating.clone())
        .encode_body(&schema, "Part", &limits)
        .expect("encode Color3");
    let decoded = VisualUpdate::decode_body(&schema, &body, &limits).expect("decode Color3");
    assert_eq!(decoded.value, floating);

    let bytes = Variant::Color3uint8(rbx_variant::Color3uint8 {
        r: 10,
        g: 20,
        b: 30,
    });
    let body = VisualUpdate::new(referent, VisualProperty::Color, bytes.clone())
        .encode_body(&schema, "MeshPart", &limits)
        .expect("encode Color3uint8");
    let decoded = VisualUpdate::decode_body(&schema, &body, &limits).expect("decode Color3uint8");
    assert_eq!(decoded.value, bytes);
}

#[test]
fn humanoid_and_network_state_reach_replica() {
    let mut harness = Harness::new();
    let server = server_world();
    let client = client_world();
    let mut physics = PhysicsReplica::new(1);
    physics.bind(referent(&server.root), client.root.referent());
    physics.bind(referent(&server.child), client.child.referent());

    let mut body = ServerBody::new(referent(&server.root), HumanoidState::Running);
    body.history
        .push(HistoryFrame::new(0.05, frame_of(&server.root)));
    body.omit_child_list = true;
    let packet = PhysicsPacket::Server(vec![body]);
    harness.clear_log();
    harness
        .server
        .send_physics(harness.now + 1, &packet)
        .expect("send physics");
    harness.settle();
    let messages = harness.physics_messages();
    assert_eq!(messages.len(), 1);
    let report = physics
        .apply(&client.dom, &messages[0].packet)
        .expect("apply physics");
    assert_eq!(report.humanoids.len(), 1);
    assert_eq!(
        client
            .humanoid
            .get_property_for_load("NetworkHumanoidState"),
        Some(Variant::Enum(EnumValue(8)))
    );

    let mut tracker = NetworkStateTracker::new(1);
    tracker.bind(referent(&server.root), client.root.referent());
    let mut update = NetworkStateUpdate::new(referent(&server.root));
    update.owner = Some(0);
    update.sleeping = Some(true);
    harness.clear_log();
    harness
        .server
        .send_network_state(
            harness.now + 1,
            &harness.schema,
            "Part",
            &update,
            &JoinDataLimits::DEFAULT,
        )
        .expect("send network state");
    harness.settle();
    let bodies = harness.property_bodies();
    assert_eq!(bodies.len(), 1, "one chain remainder");
    let mut applied = 0;
    for body in &bodies {
        applied += tracker
            .apply_chain(&client.dom, &harness.schema, body, &JoinDataLimits::DEFAULT)
            .expect("apply network state");
    }
    assert_eq!(applied, 2, "owner and sleeping");
    assert_eq!(tracker.owner(client.root.referent()), Some(0));
    assert_eq!(tracker.sleeping(client.root.referent()), Some(true));
    assert_eq!(
        client.root.get_property_for_load("NetworkIsSleeping"),
        Some(Variant::Bool(true))
    );

    // A transition to another state reaches the same Humanoid.
    let mut body = ServerBody::new(referent(&server.root), HumanoidState::Dead);
    body.history
        .push(HistoryFrame::new(0.05, frame_of(&server.root)));
    body.omit_child_list = true;
    harness.clear_log();
    harness
        .server
        .send_physics(harness.now + 1, &PhysicsPacket::Server(vec![body]))
        .expect("send physics");
    harness.settle();
    let messages = harness.physics_messages();
    physics
        .apply(&client.dom, &messages[0].packet)
        .expect("apply transition");
    assert_eq!(
        client
            .humanoid
            .get_property_for_load("NetworkHumanoidState"),
        Some(Variant::Enum(EnumValue(15)))
    );

    // A server that does not interpolate may send `historyCount = 0`; the
    // humanoid state is still authoritative.
    let mut body = ServerBody::new(referent(&server.root), HumanoidState::Physics);
    body.omit_child_list = true;
    harness.clear_log();
    harness
        .server
        .send_physics(harness.now + 1, &PhysicsPacket::Server(vec![body]))
        .expect("send state-only physics");
    harness.settle();
    let messages = harness.physics_messages();
    physics
        .apply(&client.dom, &messages[0].packet)
        .expect("apply state-only");
    assert_eq!(
        client
            .humanoid
            .get_property_for_load("NetworkHumanoidState"),
        Some(Variant::Enum(EnumValue(16)))
    );
}

#[test]
fn malformed_specialised_bodies_never_panic() {
    let harness = Harness::new();
    let mut visual = VisualReplica::new(1);
    let mut tracker = NetworkStateTracker::new(1);
    let empty = Dom::with_reflection();
    let limits = JoinDataLimits::DEFAULT;
    let mut state = 0x1357_9BDFu32;
    for length in 0..64usize {
        let bytes = vec![0u8; length];
        let _ = visual.apply(&empty, &harness.schema, &bytes, &limits);
        let _ = tracker.apply(&empty, &harness.schema, &bytes, &limits);
    }
    for _ in 0..1_000 {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let length = (state as usize) % 64;
        let mut bytes = vec![0u8; length];
        for byte in &mut bytes {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *byte = (state >> 24) as u8;
        }
        let _ = visual.apply(&empty, &harness.schema, &bytes, &limits);
        let _ = tracker.apply(&empty, &harness.schema, &bytes, &limits);
    }
}
