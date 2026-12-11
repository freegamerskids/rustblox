//! End-to-end replication tests over the in-memory loopback transport.

use rbx_dom::{Dom, Instance, SignalKind, SignalTarget};
use rbx_net::{
    ClientConfig, ClientEvent, LoopbackTransport, NetError, NetValue, ProtocolVersion,
    ReceiveOrder, ReplicationClient, ReplicationServer, ServerConfig, ServerEvent,
    StreamOutBehavior, StreamingConfig,
};
use rbx_variant::{CustomPhysicalProperties, Ref, Variant};

struct TestClient {
    client: ReplicationClient,
    id: rbx_net::ClientId,
}

struct World {
    server: ReplicationServer,
    clients: Vec<TestClient>,
}

impl World {
    fn new(count: usize) -> Self {
        Self::with_config(ServerConfig::default(), ClientConfig::default(), count)
    }

    fn with_config(server_config: ServerConfig, client_config: ClientConfig, count: usize) -> Self {
        let mut server = ReplicationServer::with_config(Dom::with_reflection(), server_config)
            .expect("server config");
        let mut clients = Vec::new();
        for _ in 0..count {
            let (server_end, client_end) = LoopbackTransport::pair();
            let id = server.connect(Box::new(server_end), None).expect("connect");
            let client =
                ReplicationClient::with_config(Box::new(client_end), client_config.clone())
                    .expect("client config");
            clients.push(TestClient { client, id });
        }
        let mut world = Self { server, clients };
        world.handshake();
        world
    }

    fn handshake(&mut self) {
        for client in &mut self.clients {
            client.client.send().expect("hello");
        }
        self.server.receive().expect("receive hello");
        self.server.send().expect("send welcome");
        for client in &mut self.clients {
            client.client.receive().expect("receive welcome");
        }
        for client in &mut self.clients {
            client.client.send().expect("client idle");
        }
        self.server.receive().expect("server idle");
    }

    fn service(&self, class: &str) -> Instance {
        self.server
            .dom()
            .root()
            .get_service(class)
            .expect("service")
            .expect("known service")
    }

    fn new_instance(&self, class: &str) -> Instance {
        self.server
            .dom()
            .new_instance(class)
            .unwrap_or_else(|error| panic!("create {class}: {error}"))
    }

    fn server_send(&mut self) {
        self.server.send().expect("server send");
        for client in &mut self.clients {
            client.client.receive().expect("client receive");
        }
    }

    fn client_send(&mut self, index: usize) {
        self.clients[index].client.send().expect("client send");
        self.server.receive().expect("server receive");
    }

    fn net_id(&self, instance: &Instance) -> rbx_net::NetId {
        self.server.net_id(instance).expect("instance has a net id")
    }
}

fn events_for(dom: &Dom, referent: Ref) -> Vec<String> {
    dom.drain_events()
        .into_iter()
        .filter(|event| {
            matches!(
                event.signal().target(),
                SignalTarget::Instance { referent: target, .. } if *target == referent
            )
        })
        .map(|event| format!("{:?}", event.signal().kind()))
        .collect()
}

fn position_of(events: &[String], needle: &str) -> Option<usize> {
    events.iter().position(|event| event.contains(needle))
}

#[test]
fn handshake_accepts_and_snapshot_loads() {
    let mut world = World::new(1);
    let events = world.clients[0].client.take_events();
    assert!(matches!(
        events.first(),
        Some(ClientEvent::Connected { .. })
    ));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, ClientEvent::Loaded))
    );
    assert!(world.clients[0].client.is_loaded());
    assert!(world.clients[0].client.client_id().is_some());
}

#[test]
fn creation_applies_state_before_parenting() {
    let mut world = World::new(1);
    let workspace = world.service("Workspace");
    let crate_part = world.new_instance("Part");
    crate_part.set_name("Crate").expect("name");
    crate_part
        .set_property("Transparency", Variant::Float32(0.25))
        .expect("transparency");
    crate_part
        .set_property("Anchored", Variant::Bool(true))
        .expect("anchored");
    crate_part.set_parent(Some(&workspace)).expect("parent");

    world.server_send();
    let net_id = world.net_id(&crate_part);
    let client = &mut world.clients[0].client;
    let replica = client.replica(net_id).expect("replica exists");
    assert_eq!(replica.name(), "Crate");
    assert_eq!(
        replica.get_property("Transparency"),
        Some(Variant::Float32(0.25))
    );
    assert_eq!(replica.get_property("Anchored"), Some(Variant::Bool(true)));
    assert_eq!(
        replica.parent().map(|parent| parent.name()),
        Some("Workspace".to_owned())
    );
    let events = events_for(client.dom(), replica.referent());
    let changed = position_of(&events, "PropertyChanged");
    let added = position_of(&events, "Parent");
    assert!(
        changed.is_some() && added.is_some() && changed < added,
        "property events precede the parent event: {events:?}"
    );
}

fn custom_physics(acoustic_absorption: f32) -> Variant {
    Variant::PhysicalProperties(Some(CustomPhysicalProperties {
        density: 2.5,
        friction: 0.2,
        elasticity: 0.6,
        friction_weight: 1.25,
        elasticity_weight: 0.75,
        acoustic_absorption,
    }))
}

#[test]
fn physical_properties_acoustic_absorption_round_trips() {
    let mut world = World::new(1);
    let workspace = world.service("Workspace");
    let part = world.new_instance("Part");
    part.set_name("Muffled").expect("name");
    part.set_property("CustomPhysicalProperties", custom_physics(0.25))
        .expect("physical properties");
    part.set_parent(Some(&workspace)).expect("parent");

    world.server_send();
    let net_id = world.net_id(&part);
    let replica = world.clients[0].client.replica(net_id).expect("replica");
    assert_eq!(
        replica.get_property("CustomPhysicalProperties"),
        Some(custom_physics(0.25)),
        "a non-default acoustic absorption survives the round trip"
    );
}

#[test]
fn physical_properties_keep_the_five_field_body_before_minor_two() {
    let config = ClientConfig {
        version: ProtocolVersion::new(1, 1),
        ..ClientConfig::default()
    };
    let mut world = World::with_config(ServerConfig::default(), config, 1);
    let workspace = world.service("Workspace");
    let part = world.new_instance("Part");
    part.set_name("Muffled").expect("name");
    part.set_property("CustomPhysicalProperties", custom_physics(0.25))
        .expect("physical properties");
    part.set_parent(Some(&workspace)).expect("parent");

    world.server_send();
    let net_id = world.net_id(&part);
    let replica = world.clients[0]
        .client
        .replica(net_id)
        .expect("the five-field body decodes");
    assert_eq!(
        replica.get_property("CustomPhysicalProperties"),
        Some(custom_physics(1.0)),
        "a minor-1 session reads the acoustic-absorption default"
    );
}

#[test]
fn ancestors_are_created_before_descendants() {
    let mut world = World::new(1);
    let workspace = world.service("Workspace");
    let folder = world.new_instance("Folder");
    folder.set_name("Outer").expect("name");
    folder.set_parent(Some(&workspace)).expect("parent");
    let part = world.new_instance("Part");
    part.set_name("Inner").expect("name");
    part.set_parent(Some(&folder)).expect("parent");

    world.server_send();
    let folder_net = world.net_id(&folder);
    let part_net = world.net_id(&part);
    let client = &mut world.clients[0].client;
    let folder_replica = client.replica(folder_net).expect("folder");
    let part_replica = client.replica(part_net).expect("part");
    assert_eq!(
        part_replica.parent().map(|parent| parent.referent()),
        Some(folder_replica.referent())
    );
    let events = client.dom().drain_events();
    let folder_create = events.iter().position(|event| {
        matches!(event.signal().kind(), SignalKind::Changed)
            && matches!(event.args(), rbx_dom::EventArgs::Changed(name) if name == "Name")
            && matches!(event.signal().target(), SignalTarget::Instance { referent, .. } if *referent == folder_replica.referent())
    });
    let part_create = events.iter().position(|event| {
        matches!(event.signal().kind(), SignalKind::Changed)
            && matches!(event.args(), rbx_dom::EventArgs::Changed(name) if name == "Name")
            && matches!(event.signal().target(), SignalTarget::Instance { referent, .. } if *referent == part_replica.referent())
    });
    assert!(
        folder_create < part_create,
        "folder state precedes the part"
    );
}

#[test]
fn burst_writes_coalesce_to_the_last_value() {
    let mut world = World::new(1);
    let workspace = world.service("Workspace");
    let part = world.new_instance("Part");
    part.set_name("Spinner").expect("name");
    part.set_parent(Some(&workspace)).expect("parent");
    world.server_send();

    let net_id = world.net_id(&part);
    let replica = world.clients[0].client.replica(net_id).expect("replica");
    world.clients[0].client.dom().drain_events();
    for value in [0.1_f32, 0.2, 0.3, 0.4, 0.5] {
        part.set_property("Transparency", Variant::Float32(value))
            .expect("write");
    }
    world.server_send();
    let events = events_for(world.clients[0].client.dom(), replica.referent());
    let changes = events
        .iter()
        .filter(|event| event.contains("PropertyChanged"))
        .count();
    assert_eq!(changes, 1, "one coalesced delta: {events:?}");
    assert_eq!(
        replica.get_property("Transparency"),
        Some(Variant::Float32(0.5))
    );

    // A same-value write sends nothing and does not repair a local change.
    replica
        .set_property("Transparency", Variant::Float32(0.9))
        .expect("local");
    part.set_property("Transparency", Variant::Float32(0.5))
        .expect("same value");
    world.server_send();
    assert_eq!(
        replica.get_property("Transparency"),
        Some(Variant::Float32(0.9))
    );
}

#[test]
fn detach_and_reentry_reuse_the_replica() {
    let mut world = World::new(1);
    let workspace = world.service("Workspace");
    let server_storage = world.service("ServerStorage");
    let part = world.new_instance("Part");
    part.set_name("Mover").expect("name");
    part.set_parent(Some(&workspace)).expect("parent");
    world.server_send();

    let net_id = world.net_id(&part);
    let replica = world.clients[0].client.replica(net_id).expect("replica");
    world.clients[0].client.dom().drain_events();

    part.set_parent(Some(&server_storage)).expect("detach");
    world.server_send();
    assert!(replica.parent().is_none());
    assert_eq!(
        world.clients[0].client.replica(net_id),
        Some(replica.clone())
    );

    part.set_property("Transparency", Variant::Float32(0.75))
        .expect("change");
    part.set_parent(Some(&workspace)).expect("reenter");
    world.clients[0].client.dom().drain_events();
    world.server_send();
    assert_eq!(
        world.clients[0]
            .client
            .replica(net_id)
            .map(|r| r.referent()),
        Some(replica.referent())
    );
    assert_eq!(
        replica.get_property("Transparency"),
        Some(Variant::Float32(0.75))
    );
    assert!(replica.parent().is_some());
    let events = events_for(world.clients[0].client.dom(), replica.referent());
    let resync = position_of(&events, "Transparency");
    let attach = position_of(&events, "Parent");
    assert!(
        resync.is_some() && attach.is_some() && resync < attach,
        "state is resynchronised before re-attachment: {events:?}"
    );
}

#[test]
fn destroy_set_keeps_client_local_children() {
    let mut world = World::new(1);
    let workspace = world.service("Workspace");
    let x = world.new_instance("Folder");
    x.set_name("X").expect("name");
    x.set_parent(Some(&workspace)).expect("parent");
    let y = world.new_instance("Folder");
    y.set_name("Y").expect("name");
    y.set_parent(Some(&x)).expect("parent");
    let z = world.new_instance("Part");
    z.set_name("Z").expect("name");
    z.set_parent(Some(&y)).expect("parent");
    world.server_send();

    let x_net = world.net_id(&x);
    let y_net = world.net_id(&y);
    let z_net = world.net_id(&z);
    let client = &mut world.clients[0].client;
    let x_replica = client.replica(x_net).expect("x");
    let y_replica = client.replica(y_net).expect("y");
    let z_replica = client.replica(z_net).expect("z");
    let local = client.dom().new_instance("Part").expect("local");
    local.set_name("Local").expect("local name");
    local.set_parent(Some(&y_replica)).expect("local parent");
    client.dom().drain_events();

    x.destroy().expect("destroy");
    world.server_send();
    assert!(x_replica.parent().is_none());
    assert!(y_replica.parent().is_none());
    assert!(
        local.parent().is_none(),
        "client-local child survives detached"
    );
    let events: Vec<_> = world.clients[0]
        .client
        .dom()
        .drain_events()
        .into_iter()
        .filter(|event| matches!(event.signal().kind(), SignalKind::Destroying))
        .collect();
    let order: Vec<Ref> = events
        .iter()
        .filter_map(|event| match event.signal().target() {
            SignalTarget::Instance { referent, .. } => Some(*referent),
            _ => None,
        })
        .collect();
    assert_eq!(
        order,
        vec![
            x_replica.referent(),
            y_replica.referent(),
            z_replica.referent()
        ],
        "preorder destroy"
    );
}

#[test]
fn reliable_events_are_ordered_across_instances() {
    let mut world = World::new(1);
    let storage = world.service("ReplicatedStorage");
    let a = world.new_instance("RemoteEvent");
    a.set_name("A").expect("name");
    a.set_parent(Some(&storage)).expect("parent");
    let b = world.new_instance("RemoteEvent");
    b.set_name("B").expect("name");
    b.set_parent(Some(&storage)).expect("parent");
    world.server_send();

    let a_net = world.net_id(&a);
    let b_net = world.net_id(&b);
    let client = &mut world.clients[0].client;
    let a_replica = client.replica(a_net).expect("a");
    let b_replica = client.replica(b_net).expect("b");
    client.connect_remote_event(&a_replica).expect("handler a");
    client.connect_remote_event(&b_replica).expect("handler b");
    client.take_events();

    world
        .server
        .fire_client(
            world.clients[0].id,
            &a,
            rbx_net::RemoteArgs::plain(vec![NetValue::String(b"A1".to_vec())]),
        )
        .expect("fire");
    world
        .server
        .fire_client(
            world.clients[0].id,
            &b,
            rbx_net::RemoteArgs::plain(vec![NetValue::String(b"B1".to_vec())]),
        )
        .expect("fire");
    world
        .server
        .fire_client(
            world.clients[0].id,
            &a,
            rbx_net::RemoteArgs::plain(vec![NetValue::String(b"A2".to_vec())]),
        )
        .expect("fire");
    world.server_send();
    let events = world.clients[0].client.take_events();
    let values: Vec<Vec<u8>> = events
        .into_iter()
        .filter_map(|event| match event {
            ClientEvent::RemoteEvent { args, .. } => match args.values.first() {
                Some(NetValue::String(bytes)) => Some(bytes.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(values, vec![b"A1".to_vec(), b"B1".to_vec(), b"A2".to_vec()]);
}

#[test]
fn payload_limits_raise_or_drop() {
    let mut world = World::new(1);
    let storage = world.service("ReplicatedStorage");
    let remote = world.new_instance("RemoteEvent");
    remote.set_parent(Some(&storage)).expect("parent");
    let unreliable = world.new_instance("UnreliableRemoteEvent");
    unreliable.set_parent(Some(&storage)).expect("parent");
    world.server_send();

    let too_big = NetValue::String(vec![b'x'; 65_536]);
    let error = world
        .server
        .fire_client(
            world.clients[0].id,
            &remote,
            rbx_net::RemoteArgs::plain(vec![too_big]),
        )
        .expect_err("reliable over the limit");
    assert!(matches!(error, NetError::MessageTooLarge { .. }));
    assert!(
        world
            .server
            .fire_client_unreliable(
                world.clients[0].id,
                &unreliable,
                rbx_net::RemoteArgs::plain(vec![NetValue::String(vec![b'x'; 2_000])]),
            )
            .is_ok()
    );
    world.server_send();
    let events = world.clients[0].client.take_events();
    assert!(
        events
            .iter()
            .all(|event| !matches!(event, ClientEvent::RemoteEvent { .. })),
        "neither over-limit message is delivered"
    );
}

#[test]
fn reload_order_is_configurable() {
    let config = ClientConfig {
        receive_order: ReceiveOrder::RemotesFirst,
        ..ClientConfig::default()
    };
    let mut world = World::with_config(ServerConfig::default(), config, 1);
    let storage = world.service("ReplicatedStorage");
    let remote = world.new_instance("RemoteEvent");
    remote.set_parent(Some(&storage)).expect("parent");
    world.server_send();
    let remote_net = world.net_id(&remote);
    let client = &mut world.clients[0].client;
    let remote_replica = client.replica(remote_net).expect("remote");
    client
        .connect_remote_event(&remote_replica)
        .expect("handler");
    client.take_events();

    let workspace = world.service("Workspace");
    let part = world.new_instance("Part");
    part.set_name("Before").expect("name");
    part.set_parent(Some(&workspace)).expect("parent");
    world.server_send();
    let part_net = world.net_id(&part);
    let part_replica = world.clients[0].client.replica(part_net).expect("part");

    part.set_name("After").expect("rename");
    world
        .server
        .fire_client(
            world.clients[0].id,
            &remote,
            rbx_net::RemoteArgs::plain(vec![]),
        )
        .expect("fire");
    // The server queues the event after the replication frames.
    world.server_send();
    let events = world.clients[0].client.take_events();
    let at_remote = events
        .iter()
        .position(|event| matches!(event, ClientEvent::RemoteEvent { .. }));
    assert!(at_remote.is_some());
    assert_eq!(part_replica.name(), "After");
}

#[test]
fn ownership_and_disconnect_release() {
    let mut world = World::new(2);
    let workspace = world.service("Workspace");
    let part = world.new_instance("Part");
    part.set_name("Ball").expect("name");
    part.set_parent(Some(&workspace)).expect("parent");
    world.server_send();
    let owner = world.clients[0].id;
    world
        .server
        .set_network_owner(&part, Some(owner))
        .expect("owner");
    world.server_send();
    let second = world.clients[1].client.take_events();
    assert!(second.iter().any(|event| matches!(
        event,
        ClientEvent::OwnershipChanged { owner: Some(id), automatic: false, .. } if *id == owner
    )));
    world.server.disconnect(owner).expect("disconnect");
    world.server_send();
    let second = world.clients[1].client.take_events();
    assert!(second.iter().any(|event| matches!(
        event,
        ClientEvent::OwnershipChanged {
            owner: None,
            automatic: true,
            ..
        }
    )));
}

#[test]
fn streaming_streams_out_and_back_with_the_same_replica() {
    let mut world = World::with_config(
        ServerConfig {
            streaming: StreamingConfig {
                enabled: true,
                min_radius: 64.0,
                target_radius: 256.0,
                stream_out: StreamOutBehavior::Opportunistic,
                model_behavior: rbx_net::ModelStreamingBehavior::Legacy,
            },
            ..ServerConfig::default()
        },
        ClientConfig::default(),
        1,
    );
    let workspace = world.service("Workspace");
    let focus = world.new_instance("Part");
    focus.set_name("FocusA").expect("name");
    focus.set_parent(Some(&workspace)).expect("parent");
    let near = world.new_instance("Part");
    near.set_name("Near").expect("name");
    near.set_property(
        "CFrame",
        Variant::CFrame(rbx_math::CFrame::new(0.0, 0.0, 0.0)),
    )
    .expect("cframe");
    near.set_parent(Some(&workspace)).expect("parent");
    let far = world.new_instance("Part");
    far.set_name("Far").expect("name");
    far.set_property(
        "CFrame",
        Variant::CFrame(rbx_math::CFrame::new(5000.0, 0.0, 0.0)),
    )
    .expect("cframe");
    far.set_parent(Some(&workspace)).expect("parent");
    world
        .server
        .set_replication_focus(world.clients[0].id, rbx_math::Vector3::ZERO)
        .expect("focus");
    world.server_send();
    let near_net = world.net_id(&near);
    let near_replica = world.clients[0].client.replica(near_net).expect("near");
    assert!(world.server.net_id(&far).is_none(), "far is out of scope");
    world.clients[0].client.dom().drain_events();

    world
        .server
        .set_replication_focus(
            world.clients[0].id,
            rbx_math::Vector3::new(5000.0, 0.0, 0.0),
        )
        .expect("focus");
    world.server_send();
    assert!(near_replica.parent().is_none(), "near streams out");
    let far_replica = world.clients[0]
        .client
        .replica(world.net_id(&far))
        .expect("far streams in");
    assert!(far_replica.parent().is_some());

    world
        .server
        .set_replication_focus(world.clients[0].id, rbx_math::Vector3::ZERO)
        .expect("focus");
    world.server_send();
    assert_eq!(
        world.clients[0]
            .client
            .replica(near_net)
            .map(|r| r.referent()),
        Some(near_replica.referent())
    );
    assert!(near_replica.parent().is_some());
}

#[test]
fn unreliable_events_follow_the_transport() {
    let mut server = ReplicationServer::new();
    let (mut server_end, client_end) = LoopbackTransport::pair();
    server_end.set_unreliable_policy([
        rbx_net::UnreliableAction::Defer,
        rbx_net::UnreliableAction::Drop,
        rbx_net::UnreliableAction::Deliver,
    ]);
    let client_id = server.connect(Box::new(server_end), None).expect("connect");
    let mut client = ReplicationClient::new(Box::new(client_end));
    client.send().expect("hello");
    server.receive().expect("hello");
    server.send().expect("welcome");
    client.receive().expect("welcome");

    let storage = server
        .dom()
        .root()
        .get_service("ReplicatedStorage")
        .expect("service")
        .expect("known");
    let remote = server
        .dom()
        .new_instance("UnreliableRemoteEvent")
        .expect("remote");
    remote.set_parent(Some(&storage)).expect("parent");
    server.send().expect("snapshot");
    client.receive().expect("snapshot");
    let net_id = server.net_id(&remote).expect("net id");
    let replica = client.replica(net_id).expect("replica");
    client.connect_remote_event(&replica).expect("handler");
    client.take_events();

    server
        .fire_client_unreliable(
            client_id,
            &remote,
            rbx_net::RemoteArgs::plain(vec![NetValue::String(vec![b'x'; 2_000])]),
        )
        .expect("oversized is dropped silently");
    for value in ["U1", "U2", "U3"] {
        server
            .fire_client_unreliable(
                client_id,
                &remote,
                rbx_net::RemoteArgs::plain(vec![NetValue::String(value.as_bytes().to_vec())]),
            )
            .expect("fire");
    }
    server.send().expect("send");
    client.receive().expect("receive");
    let values: Vec<Vec<u8>> = client
        .take_events()
        .into_iter()
        .filter_map(|event| match event {
            ClientEvent::RemoteEvent {
                reliable: false,
                args,
                ..
            } => match args.values.first() {
                Some(NetValue::String(bytes)) => Some(bytes.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(values, vec![b"U3".to_vec(), b"U1".to_vec()]);
}

#[test]
fn missing_handler_queue_drops_the_newest() {
    let mut world = World::new(1);
    let storage = world.service("ReplicatedStorage");
    let remote = world.new_instance("RemoteEvent");
    remote.set_parent(Some(&storage)).expect("parent");
    world.server_send();
    let net_id = world.net_id(&remote);

    for value in 0..300_u32 {
        world
            .server
            .fire_client(
                world.clients[0].id,
                &remote,
                rbx_net::RemoteArgs::plain(vec![NetValue::Number(f64::from(value))]),
            )
            .expect("fire");
    }
    world.server_send();
    let diagnostics = world.clients[0].client.take_diagnostics();
    assert_eq!(
        diagnostics
            .iter()
            .filter(|line| line.contains("discarded"))
            .count(),
        44,
        "300 messages, 256 queued: {diagnostics:?}"
    );

    let replica = world.clients[0].client.replica(net_id).expect("remote");
    world.clients[0]
        .client
        .connect_remote_event(&replica)
        .expect("handler");
    let values: Vec<f64> = world.clients[0]
        .client
        .take_events()
        .into_iter()
        .filter_map(|event| match event {
            ClientEvent::RemoteEvent { args, .. } => match args.values.first() {
                Some(NetValue::Number(value)) => Some(*value),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(values.len(), 256);
    assert_eq!(values.first(), Some(&0.0));
    assert_eq!(values.last(), Some(&255.0));
}

#[test]
fn client_message_rate_limits_delay_reliable_and_drop_unreliable() {
    let mut world = World::new(1);
    let storage = world.service("ReplicatedStorage");
    let reliable = world.new_instance("RemoteEvent");
    reliable.set_parent(Some(&storage)).expect("parent");
    let unreliable = world.new_instance("UnreliableRemoteEvent");
    unreliable.set_parent(Some(&storage)).expect("parent");
    world.server_send();
    world
        .server
        .connect_remote_event(&reliable)
        .expect("handler");
    world
        .server
        .connect_remote_event(&unreliable)
        .expect("handler");
    world.server.take_events();

    let reliable_net = world.net_id(&reliable);
    let unreliable_net = world.net_id(&unreliable);
    let client = &mut world.clients[0].client;
    let reliable_replica = client.replica(reliable_net).expect("reliable");
    let unreliable_replica = client.replica(unreliable_net).expect("unreliable");
    for value in 0..501_u32 {
        client
            .fire_server(
                &reliable_replica,
                rbx_net::RemoteArgs::plain(vec![NetValue::Number(f64::from(value))]),
            )
            .expect("fire");
    }
    world.client_send(0);
    let events = world.server.take_events();
    assert_eq!(events.len(), 500);
    let values: Vec<u32> = events
        .into_iter()
        .filter_map(|event| match event {
            ServerEvent::RemoteEvent {
                args,
                reliable: true,
                ..
            } => match args.values.first().cloned() {
                Some(NetValue::Number(value)) => Some(value as u32),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(values, (0..500).collect::<Vec<_>>());
    world.client_send(0);
    let events = world.server.take_events();
    assert_eq!(events.len(), 1, "the delayed message is sent after refill");

    let client = &mut world.clients[0].client;
    for value in 0..501_u32 {
        client
            .fire_server_unreliable(
                &unreliable_replica,
                rbx_net::RemoteArgs::plain(vec![NetValue::Number(f64::from(value))]),
            )
            .expect("fire");
    }
    client.send().expect("send unreliable");
    world.server.receive().expect("receive unreliable");
    let events = world.server.take_events();
    assert_eq!(events.len(), 500);
    let diagnostics = world.clients[0].client.take_diagnostics();
    assert!(
        diagnostics.iter().any(|line| line.contains("rate limit")),
        "the over-rate unreliable message is dropped: {diagnostics:?}"
    );
}

#[test]
fn remote_functions_round_trip_and_queue_without_callbacks() {
    let mut world = World::new(1);
    let storage = world.service("ReplicatedStorage");
    let function = world.new_instance("RemoteFunction");
    function.set_parent(Some(&storage)).expect("parent");
    world.server_send();
    let net_id = world.net_id(&function);
    let replica = world.clients[0].client.replica(net_id).expect("replica");

    // Server -> client invocation queues while OnClientInvoke is missing.
    let call = world
        .server
        .invoke_client(
            world.clients[0].id,
            &function,
            rbx_net::RemoteArgs::plain(vec![NetValue::String(b"ping".to_vec())]),
        )
        .expect("invoke");
    world.server_send();
    let events = world.clients[0].client.take_events();
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ClientEvent::RemoteFunctionInvocation { .. })),
        "no callback: the invocation is queued"
    );
    world.clients[0]
        .client
        .set_function_ready(&replica, true)
        .expect("callback");
    let events = world.clients[0].client.take_events();
    let invocation = events
        .into_iter()
        .find_map(|event| match event {
            ClientEvent::RemoteFunctionInvocation { call, args, .. } => Some((call, args)),
            _ => None,
        })
        .expect("drained invocation");
    assert_eq!(invocation.0, call);
    assert_eq!(
        invocation.1.values,
        vec![NetValue::String(b"ping".to_vec())]
    );
    world.clients[0]
        .client
        .respond_to_invocation(
            call,
            Ok(rbx_net::RemoteArgs::plain(vec![NetValue::Number(9.0)])),
        )
        .expect("respond");
    world.client_send(0);
    let events = world.server.take_events();
    assert!(events.iter().any(|event| matches!(
        event,
        ServerEvent::RemoteFunctionResult { result: Ok(args), .. }
            if args.values == vec![NetValue::Number(9.0)]
    )));

    // Client -> server invocation and error propagation.
    world
        .server
        .set_function_ready(&function, true)
        .expect("server callback");
    let call = world.clients[0]
        .client
        .invoke_server(&replica, rbx_net::RemoteArgs::plain(vec![]))
        .expect("invoke");
    world.client_send(0);
    let events = world.server.take_events();
    let (server_call, args) = events
        .into_iter()
        .find_map(|event| match event {
            ServerEvent::RemoteFunctionInvocation { call, args, .. } => Some((call, args)),
            _ => None,
        })
        .expect("server invocation");
    assert_eq!(server_call, call);
    assert!(args.values.is_empty());
    world
        .server
        .respond_to_invocation(world.clients[0].id, server_call, Err("boom".to_owned()))
        .expect("respond");
    world.server_send();
    let events = world.clients[0].client.take_events();
    assert!(events.iter().any(|event| matches!(
        event,
        ClientEvent::RemoteFunctionResult { result: Err(detail), .. } if detail == "boom"
    )));

    // Empty return tuple is a completed call, not a hang.
    let call = world.clients[0]
        .client
        .invoke_server(&replica, rbx_net::RemoteArgs::plain(vec![]))
        .expect("invoke");
    world.client_send(0);
    let events = world.server.take_events();
    let server_call = events
        .into_iter()
        .find_map(|event| match event {
            ServerEvent::RemoteFunctionInvocation { call, .. } => Some(call),
            _ => None,
        })
        .expect("server invocation");
    world
        .server
        .respond_to_invocation(
            world.clients[0].id,
            server_call,
            Ok(rbx_net::RemoteArgs::plain(vec![])),
        )
        .expect("respond");
    world.server_send();
    let events = world.clients[0].client.take_events();
    assert!(events.iter().any(|event| matches!(
        event,
        ClientEvent::RemoteFunctionResult { call: result_call, result: Ok(args), .. }
            if *result_call == call && args.values.is_empty()
    )));
}

#[test]
fn two_clients_share_state_and_receive_targeted_messages() {
    let mut world = World::new(2);
    let workspace = world.service("Workspace");
    let storage = world.service("ReplicatedStorage");
    let part = world.new_instance("Part");
    part.set_name("Shared").expect("name");
    part.set_parent(Some(&workspace)).expect("parent");
    let remote = world.new_instance("RemoteEvent");
    remote.set_parent(Some(&storage)).expect("parent");
    world.server_send();

    let part_net = world.net_id(&part);
    let a_replica = world.clients[0].client.replica(part_net).expect("a");
    let b_replica = world.clients[1].client.replica(part_net).expect("b");
    assert_eq!(a_replica.name(), "Shared");
    assert_eq!(b_replica.name(), "Shared");

    part.set_property("Transparency", Variant::Float32(0.5))
        .expect("change");
    world.server_send();
    assert_eq!(
        a_replica.get_property("Transparency"),
        Some(Variant::Float32(0.5))
    );
    assert_eq!(
        b_replica.get_property("Transparency"),
        Some(Variant::Float32(0.5))
    );

    let remote_net = world.net_id(&remote);
    let a_remote = world.clients[0]
        .client
        .replica(remote_net)
        .expect("a remote");
    let b_remote = world.clients[1]
        .client
        .replica(remote_net)
        .expect("b remote");
    world.clients[0]
        .client
        .connect_remote_event(&a_remote)
        .expect("a handler");
    world.clients[1]
        .client
        .connect_remote_event(&b_remote)
        .expect("b handler");
    world.clients[0].client.take_events();
    world.clients[1].client.take_events();

    world
        .server
        .fire_all_clients(
            &remote,
            rbx_net::RemoteArgs::plain(vec![NetValue::String(b"all".to_vec())]),
        )
        .expect("fire all");
    world
        .server
        .fire_client(
            world.clients[0].id,
            &remote,
            rbx_net::RemoteArgs::plain(vec![NetValue::String(b"one".to_vec())]),
        )
        .expect("fire one");
    world.server_send();
    let a_values: Vec<Vec<u8>> = world.clients[0]
        .client
        .take_events()
        .into_iter()
        .filter_map(|event| match event {
            ClientEvent::RemoteEvent { args, .. } => match args.values.first() {
                Some(NetValue::String(bytes)) => Some(bytes.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect();
    let b_values: Vec<Vec<u8>> = world.clients[1]
        .client
        .take_events()
        .into_iter()
        .filter_map(|event| match event {
            ClientEvent::RemoteEvent { args, .. } => match args.values.first() {
                Some(NetValue::String(bytes)) => Some(bytes.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(a_values, vec![b"all".to_vec(), b"one".to_vec()]);
    assert_eq!(b_values, vec![b"all".to_vec()]);
}

#[test]
fn player_containers_are_scoped_to_their_player() {
    let mut server = ReplicationServer::new();
    let players = server
        .dom()
        .root()
        .get_service("Players")
        .expect("players")
        .expect("service");
    let alice = server.dom().new_instance("Player").expect("alice");
    alice.set_name("Alice").expect("name");
    alice.set_parent(Some(&players)).expect("parent");
    let bob = server.dom().new_instance("Player").expect("bob");
    bob.set_name("Bob").expect("name");
    bob.set_parent(Some(&players)).expect("parent");
    let alice_backpack = server.dom().new_instance("Backpack").expect("backpack");
    alice_backpack.set_parent(Some(&alice)).expect("parent");
    let bob_backpack = server.dom().new_instance("Backpack").expect("backpack");
    bob_backpack.set_parent(Some(&bob)).expect("parent");
    let gift = server.dom().new_instance("Part").expect("gift");
    gift.set_name("AliceOnly").expect("name");
    gift.set_parent(Some(&alice_backpack)).expect("parent");

    let (alice_server, alice_client) = LoopbackTransport::pair();
    let (bob_server, bob_client) = LoopbackTransport::pair();
    let alice_id = server
        .connect(Box::new(alice_server), Some(&alice))
        .expect("connect alice");
    let bob_id = server
        .connect(Box::new(bob_server), Some(&bob))
        .expect("connect bob");
    let _ = (alice_id, bob_id);
    let mut alice_client = ReplicationClient::new(Box::new(alice_client));
    let mut bob_client = ReplicationClient::new(Box::new(bob_client));
    for client in [&mut alice_client, &mut bob_client] {
        client.send().expect("hello");
    }
    server.receive().expect("hello");
    server.send().expect("welcome");
    alice_client.receive().expect("welcome");
    bob_client.receive().expect("welcome");

    let alice_net = server.net_id(&alice).expect("alice net");
    let backpack_net = server.net_id(&alice_backpack).expect("backpack net");
    let gift_net = server.net_id(&gift).expect("gift net");
    assert!(alice_client.replica(backpack_net).is_some());
    assert!(alice_client.replica(gift_net).is_some());
    assert!(bob_client.replica(backpack_net).is_none());
    assert!(bob_client.replica(gift_net).is_none());
    assert_eq!(alice_client.local_player(), Some(alice_net));
    assert_eq!(
        alice_client.replica(alice_net).map(|player| player.name()),
        Some("Alice".to_owned())
    );
}

#[test]
fn player_gui_is_created_and_replicates_to_its_player() {
    let mut server = ReplicationServer::new();
    let players = server
        .dom()
        .root()
        .get_service("Players")
        .expect("players")
        .expect("service");
    let alice = server.dom().new_instance("Player").expect("alice");
    alice.set_name("Alice").expect("name");
    alice.set_parent(Some(&players)).expect("parent");
    let bob = server.dom().new_instance("Player").expect("bob");
    bob.set_name("Bob").expect("name");
    bob.set_parent(Some(&players)).expect("parent");

    let (alice_server, alice_client) = LoopbackTransport::pair();
    let (bob_server, bob_client) = LoopbackTransport::pair();
    server
        .connect(Box::new(alice_server), Some(&alice))
        .expect("connect alice");
    server
        .connect(Box::new(bob_server), Some(&bob))
        .expect("connect bob");

    let alice_gui = alice
        .find_first_child_of_class("PlayerGui")
        .expect("the server creates PlayerGui for a joining player");
    assert_eq!(alice_gui.class_name(), "PlayerGui");
    assert_eq!(alice_gui.name(), "PlayerGui");
    assert_eq!(alice_gui.parent(), Some(alice.clone()));
    let bob_gui = bob
        .find_first_child_of_class("PlayerGui")
        .expect("each player gets its own PlayerGui");
    assert_ne!(alice_gui, bob_gui);

    let hud = server.dom().new_instance("Folder").expect("hud");
    hud.set_name("Hud").expect("name");
    hud.set_parent(Some(&alice_gui)).expect("parent");

    let mut alice_client = ReplicationClient::new(Box::new(alice_client));
    let mut bob_client = ReplicationClient::new(Box::new(bob_client));
    for client in [&mut alice_client, &mut bob_client] {
        client.send().expect("hello");
    }
    server.receive().expect("hello");
    server.send().expect("welcome");
    alice_client.receive().expect("welcome");
    bob_client.receive().expect("welcome");

    let alice_net = server.net_id(&alice).expect("alice net");
    let alice_gui_net = server.net_id(&alice_gui).expect("alice PlayerGui net");
    let bob_gui_net = server.net_id(&bob_gui).expect("bob PlayerGui net");
    let hud_net = server.net_id(&hud).expect("hud net");
    let alice_replica = alice_client.replica(alice_net).expect("alice player");
    let alice_gui_replica = alice_client
        .replica(alice_gui_net)
        .expect("the owner receives PlayerGui");
    assert_eq!(alice_gui_replica.class_name(), "PlayerGui");
    assert_eq!(
        alice_gui_replica.parent().map(|parent| parent.referent()),
        Some(alice_replica.referent())
    );
    assert!(
        alice_client.replica(hud_net).is_some(),
        "PlayerGui contents follow their owner"
    );
    assert!(
        alice_client.replica(bob_gui_net).is_none(),
        "another player's PlayerGui is out of scope"
    );
    assert!(bob_client.replica(alice_gui_net).is_none());
    assert!(bob_client.replica(bob_gui_net).is_some());
}

#[test]
fn detached_remotes_still_deliver() {
    let mut world = World::new(1);
    let storage = world.service("ReplicatedStorage");
    let server_storage = world.service("ServerStorage");
    let remote = world.new_instance("RemoteEvent");
    remote.set_parent(Some(&storage)).expect("parent");
    world.server_send();
    let remote_net = world.net_id(&remote);
    let replica = world.clients[0].client.replica(remote_net).expect("remote");
    world.clients[0]
        .client
        .connect_remote_event(&replica)
        .expect("handler");
    world.clients[0].client.take_events();

    remote.set_parent(Some(&server_storage)).expect("detach");
    world.server_send();
    assert!(replica.parent().is_none());
    assert_eq!(
        world.clients[0]
            .client
            .replica(remote_net)
            .map(|r| r.referent()),
        Some(replica.referent())
    );
    world
        .server
        .fire_client(
            world.clients[0].id,
            &remote,
            rbx_net::RemoteArgs::plain(vec![NetValue::Bool(true)]),
        )
        .expect("fire");
    world.server_send();
    assert!(
        world.clients[0]
            .client
            .take_events()
            .iter()
            .any(|event| matches!(event, ClientEvent::RemoteEvent { reliable: true, .. }))
    );
}

#[test]
fn local_destroy_ignores_later_records() {
    let mut world = World::new(1);
    let workspace = world.service("Workspace");
    let part = world.new_instance("Part");
    part.set_name("Gone").expect("name");
    part.set_parent(Some(&workspace)).expect("parent");
    world.server_send();
    let net_id = world.net_id(&part);
    let replica = world.clients[0].client.replica(net_id).expect("replica");
    world.clients[0]
        .client
        .destroy_local(&replica)
        .expect("local destroy");
    assert!(world.clients[0].client.replica(net_id).is_none());

    part.set_property("Transparency", Variant::Float32(0.5))
        .expect("change");
    world.server_send();
    assert!(
        world.clients[0].client.replica(net_id).is_none(),
        "later records for a locally destroyed identity are ignored"
    );
}

#[test]
fn streaming_persistent_and_atomic_models() {
    let mut world = World::with_config(
        ServerConfig {
            streaming: StreamingConfig {
                enabled: true,
                min_radius: 64.0,
                target_radius: 256.0,
                stream_out: StreamOutBehavior::Opportunistic,
                model_behavior: rbx_net::ModelStreamingBehavior::Legacy,
            },
            ..ServerConfig::default()
        },
        ClientConfig::default(),
        1,
    );
    let workspace = world.service("Workspace");
    let persistent = world.new_instance("Model");
    persistent.set_name("PersistentModel").expect("name");
    persistent
        .set_property(
            "ModelStreamingMode",
            Variant::Enum(rbx_variant::EnumValue(2)),
        )
        .expect("persistent mode");
    persistent.set_parent(Some(&workspace)).expect("parent");
    let persistent_part = world.new_instance("Part");
    persistent_part.set_name("PersistentPart").expect("name");
    persistent_part
        .set_property(
            "CFrame",
            Variant::CFrame(rbx_math::CFrame::new(5000.0, 0.0, 0.0)),
        )
        .expect("cframe");
    persistent_part
        .set_parent(Some(&persistent))
        .expect("parent");

    let atomic = world.new_instance("Model");
    atomic.set_name("AtomicFar").expect("name");
    atomic
        .set_property(
            "ModelStreamingMode",
            Variant::Enum(rbx_variant::EnumValue(1)),
        )
        .expect("atomic mode");
    atomic.set_parent(Some(&workspace)).expect("parent");
    let atomic_part = world.new_instance("Part");
    atomic_part
        .set_property(
            "CFrame",
            Variant::CFrame(rbx_math::CFrame::new(5000.0, 0.0, 0.0)),
        )
        .expect("cframe");
    atomic_part.set_parent(Some(&atomic)).expect("parent");

    let nonatomic = world.new_instance("Model");
    nonatomic.set_name("NonatomicFar").expect("name");
    nonatomic
        .set_property(
            "ModelStreamingMode",
            Variant::Enum(rbx_variant::EnumValue(4)),
        )
        .expect("nonatomic mode");
    nonatomic.set_parent(Some(&workspace)).expect("parent");
    let nonatomic_part = world.new_instance("Part");
    nonatomic_part
        .set_property(
            "CFrame",
            Variant::CFrame(rbx_math::CFrame::new(5000.0, 0.0, 0.0)),
        )
        .expect("cframe");
    nonatomic_part.set_parent(Some(&nonatomic)).expect("parent");

    let container = world.new_instance("Folder");
    container.set_name("ContainerModel").expect("name");
    container.set_parent(Some(&workspace)).expect("parent");

    world
        .server
        .set_replication_focus(world.clients[0].id, rbx_math::Vector3::ZERO)
        .expect("focus");
    world.server_send();
    let persistent_net = world.net_id(&persistent);
    let persistent_part_net = world.net_id(&persistent_part);
    let atomic_net = world.server.net_id(&atomic);
    let nonatomic_net = world.net_id(&nonatomic);
    let nonatomic_part_net = world.server.net_id(&nonatomic_part);
    let container_net = world.net_id(&container);
    let client = &mut world.clients[0].client;
    assert!(client.replica(persistent_net).is_some(), "persistent model");
    assert!(
        client.replica(persistent_part_net).is_some(),
        "persistent part"
    );
    assert!(
        atomic_net.is_none() || client.replica(atomic_net.expect("id")).is_none(),
        "atomic far"
    );
    assert!(
        client.replica(nonatomic_net).is_some(),
        "nonatomic container"
    );
    assert!(
        nonatomic_part_net.is_none() || client.replica(nonatomic_part_net.expect("id")).is_none(),
        "nonatomic far part"
    );
    assert!(client.replica(container_net).is_some(), "part-less folder");
}

#[test]
fn attribute_and_tag_deltas_replace_sets() {
    let mut world = World::new(1);
    let workspace = world.service("Workspace");
    let part = world.new_instance("Part");
    part.set_name("PoweredPart").expect("name");
    part.set_parent(Some(&workspace)).expect("parent");
    part.set_attribute("Power", Variant::Float64(42.0))
        .expect("attribute");
    part.add_tag("Powered").expect("tag");
    world.server_send();
    let net_id = world.net_id(&part);
    let replica = world.clients[0].client.replica(net_id).expect("replica");
    assert_eq!(replica.get_attribute("Power"), Some(Variant::Float64(42.0)));
    assert!(replica.has_tag("Powered"));

    world.clients[0].client.dom().drain_events();
    part.set_attribute("Power", Variant::Float64(7.0))
        .expect("attribute");
    part.add_tag("Charged").expect("tag");
    world.server_send();
    assert_eq!(replica.get_attribute("Power"), Some(Variant::Float64(7.0)));
    let mut tags = replica.tags();
    tags.sort();
    assert_eq!(tags, vec!["Charged".to_owned(), "Powered".to_owned()]);

    replica.add_tag("LocalOnly").expect("local tag");
    part.remove_tag("Charged").expect("tag");
    world.server_send();
    assert_eq!(
        replica.tags(),
        vec!["Powered".to_owned()],
        "the server set replaces local tags"
    );

    part.remove_attribute("Power").expect("attribute");
    world.server_send();
    assert_eq!(replica.get_attribute("Power"), None);
}

#[test]
fn in_scope_reparent_preserves_identity() {
    let mut world = World::new(1);
    let workspace = world.service("Workspace");
    let a = world.new_instance("Folder");
    a.set_name("A").expect("name");
    a.set_parent(Some(&workspace)).expect("parent");
    let b = world.new_instance("Folder");
    b.set_name("B").expect("name");
    b.set_parent(Some(&workspace)).expect("parent");
    let part = world.new_instance("Part");
    part.set_name("Moved").expect("name");
    part.set_parent(Some(&a)).expect("parent");
    world.server_send();
    let net_id = world.net_id(&part);
    let replica = world.clients[0].client.replica(net_id).expect("replica");
    assert_eq!(
        replica.parent().map(|parent| parent.name()),
        Some("A".to_owned())
    );

    part.set_parent(Some(&b)).expect("reparent");
    world.server_send();
    assert_eq!(
        world.clients[0]
            .client
            .replica(net_id)
            .map(|r| r.referent()),
        Some(replica.referent()),
        "reparenting does not recreate the replica"
    );
    assert_eq!(
        replica.parent().map(|parent| parent.name()),
        Some("B".to_owned())
    );
}

#[test]
fn protocol_version_mismatch_is_rejected() {
    let mut server = ReplicationServer::new();
    let (server_end, client_end) = LoopbackTransport::pair();
    server.connect(Box::new(server_end), None).expect("connect");
    let config = ClientConfig {
        version: rbx_net::ProtocolVersion::new(2, 0),
        ..ClientConfig::default()
    };
    let mut client = ReplicationClient::with_config(Box::new(client_end), config).expect("client");
    client.send().expect("hello");
    server.receive().expect("server receives");
    client.receive().expect("reject arrives");
    let events = client.take_events();
    assert!(events.iter().any(|event| matches!(
        event,
        ClientEvent::Rejected {
            code: rbx_net::RejectCode::IncompatibleVersion,
            ..
        }
    )));
    assert!(
        server
            .take_events()
            .iter()
            .any(|event| matches!(event, ServerEvent::ClientDisconnected { .. }))
    );
}

#[test]
fn ownership_rejects_anchored_and_detached_parts() {
    let mut world = World::new(1);
    let workspace = world.service("Workspace");
    let anchored = world.new_instance("Part");
    anchored
        .set_property("Anchored", Variant::Bool(true))
        .expect("anchored");
    anchored.set_parent(Some(&workspace)).expect("parent");
    let detached = world.new_instance("Part");
    let error = world
        .server
        .set_network_owner(&anchored, None)
        .expect_err("anchored parts reject ownership");
    assert!(matches!(error, NetError::NotOwnable(_)));
    let error = world
        .server
        .set_network_ownership_auto(&anchored)
        .expect_err("anchored parts reject ownership");
    assert!(matches!(error, NetError::NotOwnable(_)));
    let error = world
        .server
        .set_network_owner(&detached, None)
        .expect_err("detached parts reject ownership");
    assert!(matches!(error, NetError::NotOwnable(_)));
}

#[test]
fn server_missing_handler_queue_bounds_and_drains() {
    let mut world = World::new(1);
    let storage = world.service("ReplicatedStorage");
    let remote = world.new_instance("RemoteEvent");
    remote.set_parent(Some(&storage)).expect("parent");
    world.server_send();
    let net_id = world.net_id(&remote);
    let replica = world.clients[0].client.replica(net_id).expect("replica");
    for value in 0..300_u32 {
        world.clients[0]
            .client
            .fire_server(
                &replica,
                rbx_net::RemoteArgs::plain(vec![NetValue::Number(f64::from(value))]),
            )
            .expect("fire");
    }
    world.client_send(0);
    let diagnostics = world.server.take_diagnostics();
    assert_eq!(
        diagnostics
            .iter()
            .filter(|line| line.contains("discarded"))
            .count(),
        44,
        "300 messages, 256 queued: {diagnostics:?}"
    );
    world.server.connect_remote_event(&remote).expect("handler");
    let events = world.server.take_events();
    let values: Vec<u32> = events
        .into_iter()
        .filter_map(|event| match event {
            ServerEvent::RemoteEvent {
                args,
                reliable: true,
                ..
            } => match args.values.first().cloned() {
                Some(NetValue::Number(value)) => Some(value as u32),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(values, (0..256).collect::<Vec<_>>());
}

#[test]
fn destroy_sets_reach_every_client() {
    let mut world = World::new(2);
    let workspace = world.service("Workspace");
    let x = world.new_instance("Folder");
    x.set_name("X").expect("name");
    x.set_parent(Some(&workspace)).expect("parent");
    let y = world.new_instance("Folder");
    y.set_name("Y").expect("name");
    y.set_parent(Some(&x)).expect("parent");
    world.server_send();
    let x_net = world.net_id(&x);
    let a = world.clients[0].client.replica(x_net).expect("a");
    let b = world.clients[1].client.replica(x_net).expect("b");
    x.destroy().expect("destroy");
    world.server_send();
    assert!(a.parent().is_none());
    assert!(b.parent().is_none());
    assert!(world.clients[0].client.replica(x_net).is_none());
    assert!(world.clients[1].client.replica(x_net).is_none());
}

#[test]
fn remote_instance_arguments_resolve_against_the_receive_order() {
    let config = ClientConfig {
        receive_order: ReceiveOrder::RemotesFirst,
        ..ClientConfig::default()
    };
    let mut world = World::with_config(ServerConfig::default(), config, 1);
    let workspace = world.service("Workspace");
    let storage = world.service("ReplicatedStorage");
    let remote = world.new_instance("RemoteEvent");
    remote.set_parent(Some(&storage)).expect("parent");
    world.server_send();
    let remote_net = world.net_id(&remote);
    let remote_replica = world.clients[0].client.replica(remote_net).expect("remote");
    world.clients[0]
        .client
        .connect_remote_event(&remote_replica)
        .expect("handler");
    world.clients[0].client.take_events();

    let late = world.new_instance("Part");
    late.set_name("Late").expect("name");
    late.set_parent(Some(&workspace)).expect("parent");
    let value = world.server.instance_value(&late).expect("reference");
    let late_net = match value {
        NetValue::Instance(Some(id)) => id,
        other => panic!("expected an instance value, got {other:?}"),
    };
    world
        .server
        .fire_client(
            world.clients[0].id,
            &remote,
            rbx_net::RemoteArgs::plain(vec![value.clone()]),
        )
        .expect("fire");
    world.server_send();
    let events = world.clients[0].client.take_events();
    let first_args = events
        .into_iter()
        .find_map(|event| match event {
            ClientEvent::RemoteEvent { args, .. } => Some(args),
            _ => None,
        })
        .expect("first message");
    assert_eq!(
        first_args.values,
        vec![NetValue::Nil],
        "creation arrives after the remote"
    );
    assert!(world.clients[0].client.replica(late_net).is_some());

    world
        .server
        .fire_client(
            world.clients[0].id,
            &remote,
            rbx_net::RemoteArgs::plain(vec![value]),
        )
        .expect("fire");
    world.server_send();
    let events = world.clients[0].client.take_events();
    let second_args = events
        .into_iter()
        .find_map(|event| match event {
            ClientEvent::RemoteEvent { args, .. } => Some(args),
            _ => None,
        })
        .expect("second message");
    assert_eq!(
        second_args.values,
        vec![NetValue::Instance(Some(late_net))],
        "the retained replica resolves"
    );
}

#[test]
fn low_memory_stream_out_waits_for_pressure() {
    let mut world = World::with_config(
        ServerConfig {
            streaming: StreamingConfig {
                enabled: true,
                min_radius: 64.0,
                target_radius: 256.0,
                stream_out: StreamOutBehavior::LowMemory,
                model_behavior: rbx_net::ModelStreamingBehavior::Legacy,
            },
            ..ServerConfig::default()
        },
        ClientConfig::default(),
        1,
    );
    let workspace = world.service("Workspace");
    let part = world.new_instance("Part");
    part.set_name("Roamer").expect("name");
    part.set_parent(Some(&workspace)).expect("parent");
    world
        .server
        .set_replication_focus(world.clients[0].id, rbx_math::Vector3::ZERO)
        .expect("focus");
    world.server_send();
    let net_id = world.net_id(&part);
    let replica = world.clients[0].client.replica(net_id).expect("replica");

    part.set_property(
        "CFrame",
        Variant::CFrame(rbx_math::CFrame::new(5000.0, 0.0, 0.0)),
    )
    .expect("move");
    world.server_send();
    assert!(
        replica.parent().is_some(),
        "no pressure: retained beyond the target"
    );

    world.server.set_memory_pressure(true);
    world.server_send();
    assert!(replica.parent().is_none(), "pressure streams it out");
    assert_eq!(
        world.clients[0]
            .client
            .replica(net_id)
            .map(|r| r.referent()),
        Some(replica.referent())
    );

    world
        .server
        .set_replication_focus(
            world.clients[0].id,
            rbx_math::Vector3::new(5000.0, 0.0, 0.0),
        )
        .expect("focus");
    world.server_send();
    assert!(
        replica.parent().is_some(),
        "re-streaming reuses the replica"
    );
}

#[test]
fn persistent_models_follow_the_initial_snapshot() {
    let mut server = ReplicationServer::with_config(
        Dom::with_reflection(),
        ServerConfig {
            streaming: StreamingConfig {
                enabled: true,
                min_radius: 64.0,
                target_radius: 256.0,
                stream_out: StreamOutBehavior::Opportunistic,
                model_behavior: rbx_net::ModelStreamingBehavior::Legacy,
            },
            ..ServerConfig::default()
        },
    )
    .expect("server");
    let workspace = server
        .dom()
        .root()
        .get_service("Workspace")
        .expect("workspace")
        .expect("service");
    let model = server.dom().new_instance("Model").expect("model");
    model.set_name("PersistentModel").expect("name");
    model
        .set_property(
            "ModelStreamingMode",
            Variant::Enum(rbx_variant::EnumValue(2)),
        )
        .expect("mode");
    model.set_parent(Some(&workspace)).expect("parent");
    let part = server.dom().new_instance("Part").expect("part");
    part.set_property(
        "CFrame",
        Variant::CFrame(rbx_math::CFrame::new(5000.0, 0.0, 0.0)),
    )
    .expect("cframe");
    part.set_parent(Some(&model)).expect("parent");

    let (server_end, client_end) = LoopbackTransport::pair();
    server.connect(Box::new(server_end), None).expect("connect");
    let mut client = ReplicationClient::new(Box::new(client_end));
    client.send().expect("hello");
    server.receive().expect("hello");
    server.send().expect("snapshot");
    client.receive().expect("snapshot");
    assert!(client.is_loaded());
    assert!(
        server.net_id(&model).is_none(),
        "persistent models are not part of the initial snapshot"
    );

    server.send().expect("persistent pass");
    client.receive().expect("persistent pass");
    assert!(
        client
            .replica(server.net_id(&model).expect("model id"))
            .is_some()
    );
    assert!(
        client
            .replica(server.net_id(&part).expect("part id"))
            .is_some()
    );
}

#[test]
fn part_less_atomic_models_replicate() {
    let mut world = World::with_config(
        ServerConfig {
            streaming: StreamingConfig {
                enabled: true,
                min_radius: 64.0,
                target_radius: 256.0,
                stream_out: StreamOutBehavior::Opportunistic,
                model_behavior: rbx_net::ModelStreamingBehavior::Legacy,
            },
            ..ServerConfig::default()
        },
        ClientConfig::default(),
        1,
    );
    let workspace = world.service("Workspace");
    let model = world.new_instance("Model");
    model.set_name("AtomicEmpty").expect("name");
    model
        .set_property(
            "ModelStreamingMode",
            Variant::Enum(rbx_variant::EnumValue(1)),
        )
        .expect("mode");
    model.set_parent(Some(&workspace)).expect("parent");
    world.server_send();
    assert!(
        world.clients[0]
            .client
            .replica(world.net_id(&model))
            .is_some(),
        "a part-less atomic model is not streamed out"
    );
}

#[test]
fn unreliable_events_are_not_queued_without_a_handler() {
    let mut world = World::new(1);
    let storage = world.service("ReplicatedStorage");
    let remote = world.new_instance("UnreliableRemoteEvent");
    remote.set_parent(Some(&storage)).expect("parent");
    world.server_send();
    let net_id = world.net_id(&remote);
    let replica = world.clients[0].client.replica(net_id).expect("replica");
    world.clients[0]
        .client
        .fire_server_unreliable(
            &replica,
            rbx_net::RemoteArgs::plain(vec![NetValue::Bool(true)]),
        )
        .expect("fire");
    world.client_send(0);
    assert!(
        !world
            .server
            .take_events()
            .iter()
            .any(|event| matches!(event, ServerEvent::RemoteEvent { .. })),
        "no handler: the unreliable message is discarded"
    );
    world.server.connect_remote_event(&remote).expect("handler");
    assert!(
        !world
            .server
            .take_events()
            .iter()
            .any(|event| matches!(event, ServerEvent::RemoteEvent { .. })),
        "connecting later does not resurrect a dropped unreliable message"
    );
}

#[test]
fn replicated_first_leads_the_snapshot_and_templates_do_not_cross() {
    let mut world = World::new(1);
    let workspace = world.service("Workspace");
    let _storage = world.service("ReplicatedStorage");
    let _first = world.service("ReplicatedFirst");
    let starter_gui = world.service("StarterGui");
    let template = world.new_instance("Part");
    template.set_parent(Some(&starter_gui)).expect("parent");
    let _ = workspace;
    world.server_send();
    let client = &mut world.clients[0].client;
    let root = client.dom().root();
    let names: Vec<String> = root
        .children()
        .into_iter()
        .map(|child| child.name())
        .collect();
    assert_eq!(
        names.first().map(String::as_str),
        Some("ReplicatedFirst"),
        "ReplicatedFirst is the first data-model root: {names:?}"
    );
    assert!(
        root.find_service("StarterGui")
            .expect("known class")
            .is_none(),
        "starter templates are copied per player, not replicated as trees"
    );
}

#[test]
fn property_references_resolve_within_one_snapshot() {
    let mut world = World::new(1);
    let workspace = world.service("Workspace");
    let first = world.new_instance("ObjectValue");
    first.set_name("First").expect("name");
    first.set_parent(Some(&workspace)).expect("parent");
    let second = world.new_instance("ObjectValue");
    second.set_name("Second").expect("name");
    second.set_parent(Some(&workspace)).expect("parent");
    first
        .set_property("Value", Variant::Ref(Some(second.referent())))
        .expect("reference");
    world.server_send();
    let first_net = world.net_id(&first);
    let second_net = world.net_id(&second);
    let client = &mut world.clients[0].client;
    let first_replica = client.replica(first_net).expect("first");
    let second_replica = client.replica(second_net).expect("second");
    assert_eq!(
        first_replica.get_property("Value"),
        Some(Variant::Ref(Some(second_replica.referent()))),
        "a forward reference inside one snapshot resolves"
    );
}

#[test]
fn client_instance_arguments_resolve_on_the_server() {
    let mut world = World::new(1);
    let workspace = world.service("Workspace");
    let storage = world.service("ReplicatedStorage");
    let part = world.new_instance("Part");
    part.set_name("Shared").expect("name");
    part.set_parent(Some(&workspace)).expect("parent");
    let remote = world.new_instance("RemoteEvent");
    remote.set_parent(Some(&storage)).expect("parent");
    world.server_send();
    world.server.connect_remote_event(&remote).expect("handler");
    let part_net = world.net_id(&part);
    let remote_net = world.net_id(&remote);
    let client = &mut world.clients[0].client;
    let remote_replica = client.replica(remote_net).expect("remote");
    client
        .fire_server(
            &remote_replica,
            rbx_net::RemoteArgs::plain(vec![
                NetValue::Instance(Some(part_net)),
                NetValue::Instance(Some(rbx_net::NetId::new(9_999).expect("nonzero"))),
            ]),
        )
        .expect("fire");
    world.client_send(0);
    let events = world.server.take_events();
    let args = events
        .into_iter()
        .find_map(|event| match event {
            ServerEvent::RemoteEvent { args, .. } => Some(args),
            _ => None,
        })
        .expect("event");
    assert_eq!(
        args.values,
        vec![NetValue::Instance(Some(part_net)), NetValue::Nil,],
        "a known replica resolves; an unknown identity becomes nil"
    );
    assert_eq!(
        world
            .server
            .instance(part_net)
            .map(|instance| instance.referent()),
        Some(part.referent())
    );
}

#[test]
fn queued_remote_arguments_resolve_when_the_handler_connects() {
    let mut world = World::new(1);
    let workspace = world.service("Workspace");
    let storage = world.service("ReplicatedStorage");
    let remote = world.new_instance("RemoteEvent");
    remote.set_parent(Some(&storage)).expect("parent");
    world.server_send();
    let remote_net = world.net_id(&remote);

    let late = world.new_instance("Part");
    late.set_name("Late").expect("name");
    let value = world.server.instance_value(&late).expect("reference");
    let late_net = match value {
        NetValue::Instance(Some(id)) => id,
        other => panic!("expected an instance value, got {other:?}"),
    };
    world
        .server
        .fire_client(
            world.clients[0].id,
            &remote,
            rbx_net::RemoteArgs::plain(vec![value]),
        )
        .expect("fire");
    world.server_send();
    let events = world.clients[0].client.take_events();
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ClientEvent::RemoteEvent { .. })),
        "no handler: the message is queued"
    );

    late.set_parent(Some(&workspace)).expect("parent");
    world.server_send();
    assert!(world.clients[0].client.replica(late_net).is_some());

    let remote_replica = world.clients[0].client.replica(remote_net).expect("remote");
    world.clients[0]
        .client
        .connect_remote_event(&remote_replica)
        .expect("handler");
    let args = world.clients[0]
        .client
        .take_events()
        .into_iter()
        .find_map(|event| match event {
            ClientEvent::RemoteEvent { args, .. } => Some(args),
            _ => None,
        })
        .expect("queued message delivered");
    assert_eq!(
        args.values,
        vec![NetValue::Instance(Some(late_net))],
        "resolution happens when the handler receives the queued message"
    );
}

#[test]
fn server_only_services_are_absent_on_the_client() {
    let mut world = World::new(1);
    let client = &mut world.clients[0].client;
    let root = client.dom().root();
    assert!(
        root.find_service("ServerStorage")
            .expect("known class")
            .is_none(),
        "ServerStorage is not in a client data model"
    );
    assert!(
        root.find_service("ServerScriptService")
            .expect("known class")
            .is_none(),
        "ServerScriptService is not in a client data model"
    );
    assert!(
        root.find_service("Players").expect("known class").is_none(),
        "a service the server never created is absent"
    );
}

// -- Character intent ------------------------------------------------------

/// Builds a server tree with one `Player` and character per name.
fn movement_place(names: &[&str]) -> (Dom, Vec<(Instance, Instance)>) {
    let dom = Dom::with_reflection();
    let players = dom
        .root()
        .get_service("Players")
        .expect("service")
        .expect("Players");
    let workspace = dom
        .root()
        .get_service("Workspace")
        .expect("service")
        .expect("Workspace");
    let mut people = Vec::new();
    for name in names {
        let player = dom.new_instance("Player").expect("player");
        player
            .set_property("Name", Variant::String((*name).to_owned()))
            .expect("name");
        player.set_parent(Some(&players)).expect("parent");
        let model = dom.new_instance("Model").expect("model");
        model
            .set_property("Name", Variant::String((*name).to_owned()))
            .expect("model name");
        model.set_parent(Some(&workspace)).expect("model parent");
        let humanoid = dom.new_instance("Humanoid").expect("humanoid");
        humanoid.set_parent(Some(&model)).expect("humanoid parent");
        player
            .set_property("Character", Variant::Ref(Some(model.referent())))
            .expect("character link");
        people.push((player, humanoid));
    }
    (dom, people)
}

/// One server and one client per player, handshaken and idle.
fn movement_world(
    names: &[&str],
    client_config: ClientConfig,
) -> (
    ReplicationServer,
    Vec<ReplicationClient>,
    Vec<(Instance, Instance)>,
) {
    let (dom, people) = movement_place(names);
    let mut server = ReplicationServer::from_dom(dom);
    let mut clients = Vec::new();
    for (player, _) in &people {
        let (server_end, client_end) = LoopbackTransport::pair();
        server
            .connect(Box::new(server_end), Some(player))
            .expect("connect");
        clients.push(
            ReplicationClient::with_config(Box::new(client_end), client_config.clone())
                .expect("client config"),
        );
    }
    for client in &mut clients {
        client.send().expect("hello");
    }
    server.receive().expect("hello");
    server.send().expect("welcome and snapshot");
    for client in &mut clients {
        client.receive().expect("welcome");
    }
    server.take_events();
    server.take_diagnostics();
    (server, clients, people)
}

fn intent(sequence: u32, movement: [f32; 3]) -> rbx_net::CharacterIntent {
    rbx_net::CharacterIntent {
        sequence,
        movement,
        jump: false,
        rotation: rbx_net::CharacterRotation::MovementRelative,
        root_yaw: None,
    }
}

#[test]
fn character_intent_resolves_only_the_senders_character() {
    let (mut server, mut clients, people) =
        movement_world(&["Player1", "Player2"], ClientConfig::default());

    clients[0].queue_character_intent(intent(1, [0.0, 0.0, -1.0]));
    clients[0].send().expect("send");
    server.receive().expect("receive");
    let first = server
        .take_events()
        .into_iter()
        .find_map(|event| match event {
            ServerEvent::CharacterIntent {
                client, humanoid, ..
            } => Some((client, humanoid)),
            _ => None,
        })
        .expect("intent from client one");
    assert_eq!(first.1, people[0].1.referent());
    assert_eq!(first.0, clients[0].client_id().expect("handshaken"));

    clients[1].queue_character_intent(intent(1, [1.0, 0.0, 0.0]));
    clients[1].send().expect("send");
    server.receive().expect("receive");
    let second = server
        .take_events()
        .into_iter()
        .find_map(|event| match event {
            ServerEvent::CharacterIntent { humanoid, .. } => Some(humanoid),
            _ => None,
        })
        .expect("intent from client two");
    assert_eq!(
        second,
        people[1].1.referent(),
        "the target is the sender's own Humanoid, never another player's"
    );
    assert_ne!(first.1, second);
}

#[test]
fn character_intent_is_clamped_and_sequenced() {
    let (mut server, mut clients, _) = movement_world(&["Player1"], ClientConfig::default());
    let client = &mut clients[0];

    client.queue_character_intent(intent(2, [1000.0, 0.0, 0.0]));
    client.send().expect("send");
    server.receive().expect("receive");
    let accepted = server
        .take_events()
        .into_iter()
        .find_map(|event| match event {
            ServerEvent::CharacterIntent { intent, .. } => Some(intent),
            _ => None,
        })
        .expect("intent");
    assert_eq!(accepted.sequence, 2);
    assert!((accepted.movement[0] - 1.0).abs() < 1.0e-6);

    // An older sequence is stale and never reaches the host.
    client.queue_character_intent(intent(1, [0.0, 0.0, 1.0]));
    client.send().expect("send");
    server.receive().expect("receive");
    assert!(
        !server
            .take_events()
            .iter()
            .any(|event| matches!(event, ServerEvent::CharacterIntent { .. }))
    );

    // Non-finite movement becomes zero; a camera-relative yaw is normalized.
    let mut nan = intent(3, [f32::NAN, 0.0, 0.0]);
    nan.rotation = rbx_net::CharacterRotation::CameraRelative;
    nan.root_yaw = Some(100.0);
    client.queue_character_intent(nan);
    client.send().expect("send");
    server.receive().expect("receive");
    let sanitized = server
        .take_events()
        .into_iter()
        .find_map(|event| match event {
            ServerEvent::CharacterIntent { intent, .. } => Some(intent),
            _ => None,
        })
        .expect("intent");
    assert_eq!(sanitized.movement, [0.0, 0.0, 0.0]);
    let yaw = sanitized.root_yaw.expect("camera-relative yaw");
    assert!((-std::f32::consts::PI..=std::f32::consts::PI).contains(&yaw));

    // A movement-relative intent drops a stray yaw.
    let mut stray = intent(4, [0.0, 0.0, -1.0]);
    stray.root_yaw = Some(1.0);
    client.queue_character_intent(stray);
    client.send().expect("send");
    server.receive().expect("receive");
    let sanitized = server
        .take_events()
        .into_iter()
        .find_map(|event| match event {
            ServerEvent::CharacterIntent { intent, .. } => Some(intent),
            _ => None,
        })
        .expect("intent");
    assert_eq!(sanitized.root_yaw, None);
}

#[test]
fn character_intent_burst_is_rate_limited() {
    let (mut server, mut clients, _) = movement_world(&["Player1"], ClientConfig::default());
    for sequence in 1..=30 {
        clients[0].queue_character_intent(intent(sequence, [0.0, 0.0, -1.0]));
        clients[0].send().expect("send");
    }
    server.receive().expect("receive");
    let accepted = server
        .take_events()
        .iter()
        .filter(|event| matches!(event, ServerEvent::CharacterIntent { .. }))
        .count();
    assert_eq!(accepted, rbx_net::CHARACTER_INTENT_BURST as usize);
    assert!(
        server
            .take_diagnostics()
            .iter()
            .any(|line| line.contains("rate limit"))
    );
}

#[test]
fn character_intent_waits_for_the_negotiated_minor() {
    let older = ClientConfig {
        version: rbx_net::ProtocolVersion::new(1, 0),
        ..ClientConfig::default()
    };
    let (mut server, mut clients, _) = movement_world(&["Player1"], older);
    clients[0].queue_character_intent(intent(1, [0.0, 0.0, -1.0]));
    clients[0].send().expect("send");
    server.receive().expect("receive");
    assert!(
        !server
            .take_events()
            .iter()
            .any(|event| matches!(event, ServerEvent::CharacterIntent { .. })),
        "a minor-0 session never sends the intent message"
    );
}
