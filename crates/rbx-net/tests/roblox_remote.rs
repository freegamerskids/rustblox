//! End-to-end coverage for remote events and remote functions over the
//! in-memory Roblox session.
//!
//! The tests drive the two session state machines exactly as a frame loop
//! would: `poll` for receive, `send_remotes` at the send point, and the typed
//! `RemoteService` boundary for script calls and deliveries.

use rbx_math::Vector3;
use rbx_net::roblox::join::{
    JoinSchema, NetValueLimits, SchemaClass, SchemaEnum, SchemaEvent, SchemaEventArg, WireType,
};
use rbx_net::roblox::{
    ClientConfig, ClientSession, DefaultInstanceMap, Globals, Impairment, JoinRejection,
    MemoryTransport, Referent, RemoteArgs, RemoteCodec, RemoteDelivery, RemoteError, RemoteGraph,
    RemoteInstance, RemoteKind, RemoteLane, RemoteLimits, RemotePayload, RemoteRole, RemoteValue,
    ServerConfig, ServerSession, TicketRequest, TicketVerdict, TicketVerifier, VerifiedIdentity,
};
use rbx_variant::{Ref, Variant};

fn tuple_arg() -> SchemaEventArg {
    SchemaEventArg::new(WireType::TUPLE, 0)
}

fn int_arg() -> SchemaEventArg {
    SchemaEventArg::new(WireType::INT, 0)
}

fn instance_arg() -> SchemaEventArg {
    SchemaEventArg::new(WireType::INSTANCE, 0)
}

fn string_arg() -> SchemaEventArg {
    SchemaEventArg::new(WireType::STRING, 0)
}

fn test_schema() -> JoinSchema {
    let event_events = vec![
        SchemaEvent::new("OnRemoteServerEvent", vec![tuple_arg()]),
        SchemaEvent::new("OnClientEvent", vec![tuple_arg()]),
    ];
    let function_events = vec![
        SchemaEvent::new(
            "RemoteOnInvokeServer",
            vec![int_arg(), instance_arg(), tuple_arg()],
        ),
        SchemaEvent::new("RemoteOnInvokeClient", vec![int_arg(), tuple_arg()]),
        SchemaEvent::new("RemoteOnInvokeSuccess", vec![int_arg(), tuple_arg()]),
        SchemaEvent::new("RemoteOnInvokeError", vec![int_arg(), string_arg()]),
    ];
    JoinSchema::new(vec![
        SchemaClass::new("RemoteEvent").with_events(event_events.clone()),
        SchemaClass::new("UnreliableRemoteEvent").with_events(event_events),
        SchemaClass::new("RemoteFunction").with_events(function_events),
    ])
    .unwrap()
    .with_enums(vec![SchemaEnum::new("Material", 8)])
    .unwrap()
}

fn accepting_verifier() -> Box<dyn TicketVerifier> {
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

fn reference(raw: u64) -> Ref {
    Ref::new(raw).unwrap()
}

struct Harness {
    client: ClientSession,
    server: ServerSession,
    now: u64,
    remote: Ref,
    unreliable: Ref,
    function: Ref,
}

impl Harness {
    fn new() -> Self {
        let schema = test_schema();
        let bytes = schema.encode(&NetValueLimits::DEFAULT).unwrap();
        let decoded = JoinSchema::decode(&bytes, &NetValueLimits::DEFAULT).unwrap();
        let (client_transport, server_transport) =
            MemoryTransport::pair_with(11, Impairment::perfect());
        let client = ClientSession::new(
            Box::new(client_transport),
            MemoryTransport::SERVER,
            0x0123_4567_89AB_CDEF,
            ClientConfig {
                ticket: b"TICKET".to_vec(),
                player_id: 9,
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
        let mut harness = Self {
            client,
            server,
            now: 0,
            remote: reference(42),
            unreliable: reference(43),
            function: reference(44),
        };
        harness.join();
        let instances: Box<dyn rbx_net::roblox::RemoteInstances> =
            Box::new(DefaultInstanceMap::new(1));
        harness
            .client
            .enable_remotes(decoded.clone(), instances, Some(reference(9)))
            .unwrap();
        harness
            .server
            .enable_remotes(decoded, Box::new(DefaultInstanceMap::new(1)))
            .unwrap();
        harness
    }

    fn step(&mut self) {
        self.now += 1;
        let now = self.now;
        self.client.poll(now).expect("client poll");
        self.server.poll(now).expect("server poll");
    }

    fn join(&mut self) {
        for _ in 0..60_000 {
            if self.client.is_joined() && self.server.is_joined() {
                return;
            }
            self.step();
        }
        panic!(
            "join did not complete: client={:?} server={:?}",
            self.client.state(),
            self.server.state()
        );
    }

    fn tick(&mut self) {
        self.step();
        let now = self.now;
        self.client.send_remotes(now).expect("client send");
        self.server.send_remotes(now).expect("server send");
        self.client.poll(now).expect("client poll");
        self.server.poll(now).expect("server poll");
    }

    fn wait_server(&mut self, count: usize) -> Vec<RemoteDelivery> {
        let mut out = Vec::new();
        for _ in 0..128 {
            self.tick();
            out.extend(self.server.remote_mut().take_events());
            if out.len() >= count {
                break;
            }
        }
        out
    }

    fn wait_client(&mut self, count: usize) -> Vec<RemoteDelivery> {
        let mut out = Vec::new();
        for _ in 0..128 {
            self.tick();
            out.extend(self.client.remote_mut().take_events());
            if out.len() >= count {
                break;
            }
        }
        out
    }

    fn event_remote(&self) -> RemoteInstance {
        RemoteInstance::new(self.remote, RemoteKind::Event)
    }

    fn unreliable_remote(&self) -> RemoteInstance {
        RemoteInstance::new(self.unreliable, RemoteKind::UnreliableEvent)
    }

    fn function_remote(&self) -> RemoteInstance {
        RemoteInstance::new(self.function, RemoteKind::Function)
    }

    fn connect_handlers(&mut self) {
        let remote = self.event_remote();
        self.client
            .remote_mut()
            .set_event_handler(remote, true)
            .unwrap();
        self.server
            .remote_mut()
            .set_event_handler(remote, true)
            .unwrap();
    }

    fn connect_unreliable_handlers(&mut self) {
        let remote = self.unreliable_remote();
        self.client
            .remote_mut()
            .set_event_handler(remote, true)
            .unwrap();
        self.server
            .remote_mut()
            .set_event_handler(remote, true)
            .unwrap();
    }
}

fn mixed_args() -> RemoteArgs {
    let mut graph = RemoteGraph::new();
    let array = graph.new_table();
    graph
        .insert(array, RemoteValue::Number(1.0), RemoteValue::Bool(false))
        .unwrap();
    graph
        .insert(
            array,
            RemoteValue::Number(2.0),
            RemoteValue::String(b"nested\xFF".to_vec()),
        )
        .unwrap();
    let map = graph.new_table();
    graph
        .insert(
            map,
            RemoteValue::String(b"key".to_vec()),
            RemoteValue::Buffer(vec![0, 1, 2, 255]),
        )
        .unwrap();
    RemoteArgs {
        graph,
        values: vec![
            RemoteValue::Nil,
            RemoteValue::Bool(true),
            RemoteValue::Number(1.5),
            RemoteValue::String(b"hello\xFF".to_vec()),
            RemoteValue::Buffer(vec![0xDE, 0xAD, 0xBE, 0xEF]),
            RemoteValue::Instance(reference(77)),
            RemoteValue::Enum {
                enumeration: "Material".to_owned(),
                value: 3,
            },
            RemoteValue::Datatype(Variant::Vector3(Vector3::new(1.0, 2.0, 3.0))),
            RemoteValue::Table(array),
            RemoteValue::Table(map),
            RemoteValue::Nil,
        ],
    }
}

#[test]
fn remote_event_crosses_both_directions_with_mixed_arguments() {
    let mut harness = Harness::new();
    harness.connect_handlers();
    let args = mixed_args();

    let remote = harness.event_remote();
    harness
        .client
        .remote_mut()
        .fire_server(remote, args.clone())
        .unwrap();
    let deliveries = harness.wait_server(1);
    assert_eq!(deliveries.len(), 1, "{deliveries:?}");
    match &deliveries[0] {
        RemoteDelivery::Event {
            remote,
            sender,
            reliable,
            args: received,
        } => {
            assert_eq!(*remote, harness.remote);
            assert_eq!(*sender, Some(9));
            assert!(*reliable);
            assert_eq!(received, &args);
        }
        other => panic!("expected a server event, got {other:?}"),
    }

    let remote = harness.event_remote();
    harness
        .server
        .remote_mut()
        .fire_client(reference(9), remote, args.clone())
        .unwrap();
    let deliveries = harness.wait_client(1);
    assert_eq!(deliveries.len(), 1, "{deliveries:?}");
    match &deliveries[0] {
        RemoteDelivery::Event {
            remote,
            sender,
            reliable,
            args: received,
        } => {
            assert_eq!(*remote, harness.remote);
            assert_eq!(*sender, None);
            assert!(*reliable);
            assert_eq!(received, &args);
        }
        other => panic!("expected a client event, got {other:?}"),
    }
}

#[test]
fn unreliable_remote_uses_the_unreliable_lane() {
    let mut harness = Harness::new();
    harness.connect_unreliable_handlers();
    let args = RemoteArgs::plain(vec![RemoteValue::Number(2.0)]);
    let remote = harness.unreliable_remote();
    harness
        .client
        .remote_mut()
        .fire_server(remote, args.clone())
        .unwrap();
    let deliveries = harness.wait_server(1);
    match &deliveries[0] {
        RemoteDelivery::Event {
            remote,
            reliable,
            args: received,
            ..
        } => {
            assert_eq!(*remote, harness.unreliable);
            assert!(!reliable);
            assert_eq!(received, &args);
        }
        other => panic!("expected an unreliable event, got {other:?}"),
    }
}

#[test]
fn remote_function_synchronous_handler_round_trip() {
    let mut harness = Harness::new();
    let function = harness.function_remote();
    harness
        .server
        .remote_mut()
        .set_function_ready(function, true)
        .unwrap();
    let call = harness
        .client
        .remote_mut()
        .invoke_server(function, RemoteArgs::plain(vec![RemoteValue::Number(1.0)]))
        .unwrap();
    let deliveries = harness.wait_server(1);
    let server_call = match &deliveries[0] {
        RemoteDelivery::Invocation {
            call, remote, args, ..
        } => {
            assert_eq!(*remote, harness.function);
            assert_eq!(args.values, vec![RemoteValue::Number(1.0)]);
            *call
        }
        other => panic!("expected an invocation, got {other:?}"),
    };
    harness
        .server
        .remote_mut()
        .respond(
            server_call,
            Ok(RemoteArgs::plain(vec![
                RemoteValue::Number(2.5),
                RemoteValue::String(b"ok".to_vec()),
            ])),
        )
        .unwrap();
    let deliveries = harness.wait_client(1);
    match &deliveries[0] {
        RemoteDelivery::Result {
            call: returned,
            result,
        } => {
            assert_eq!(*returned, call);
            assert_eq!(
                result,
                &Ok(RemoteArgs::plain(vec![
                    RemoteValue::Number(2.5),
                    RemoteValue::String(b"ok".to_vec()),
                ]))
            );
        }
        other => panic!("expected a result, got {other:?}"),
    }
}

#[test]
fn remote_function_invoke_client_round_trip() {
    let mut harness = Harness::new();
    let function = harness.function_remote();
    harness
        .client
        .remote_mut()
        .set_function_ready(function, true)
        .unwrap();
    let call = harness
        .server
        .remote_mut()
        .invoke_client(
            reference(9),
            function,
            RemoteArgs::plain(vec![RemoteValue::Bool(false)]),
        )
        .unwrap();
    let deliveries = harness.wait_client(1);
    let client_call = match &deliveries[0] {
        RemoteDelivery::Invocation {
            call, remote, args, ..
        } => {
            assert_eq!(*remote, harness.function);
            assert_eq!(args.values, vec![RemoteValue::Bool(false)]);
            *call
        }
        other => panic!("expected a client invocation, got {other:?}"),
    };
    harness
        .client
        .remote_mut()
        .respond(
            client_call,
            Ok(RemoteArgs::plain(vec![RemoteValue::String(
                b"client ok".to_vec(),
            )])),
        )
        .unwrap();
    let deliveries = harness.wait_server(1);
    match &deliveries[0] {
        RemoteDelivery::Result {
            call: returned,
            result: Ok(values),
        } => {
            assert_eq!(*returned, call);
            assert_eq!(
                values.values,
                vec![RemoteValue::String(b"client ok".to_vec())]
            );
        }
        other => panic!("expected a server result, got {other:?}"),
    }
}

#[test]
fn yielding_handler_does_not_block_later_messages() {
    let mut harness = Harness::new();
    harness.connect_handlers();
    let function = harness.function_remote();
    harness
        .server
        .remote_mut()
        .set_function_ready(function, true)
        .unwrap();
    let call = harness
        .client
        .remote_mut()
        .invoke_server(function, RemoteArgs::plain(vec![RemoteValue::Bool(true)]))
        .unwrap();
    let deliveries = harness.wait_server(1);
    let server_call = match &deliveries[0] {
        RemoteDelivery::Invocation { call, .. } => *call,
        other => panic!("expected an invocation, got {other:?}"),
    };

    // While the callback is pending, an unrelated event still arrives.
    let remote = harness.event_remote();
    harness
        .client
        .remote_mut()
        .fire_server(remote, RemoteArgs::plain(vec![]))
        .unwrap();
    let deliveries = harness.wait_server(1);
    assert!(
        matches!(
            deliveries.as_slice(),
            [RemoteDelivery::Event { remote, .. }] if *remote == harness.remote
        ),
        "{deliveries:?}"
    );

    harness
        .server
        .remote_mut()
        .respond(
            server_call,
            Ok(RemoteArgs::plain(vec![RemoteValue::Number(9.0)])),
        )
        .unwrap();
    let deliveries = harness.wait_client(1);
    match &deliveries[0] {
        RemoteDelivery::Result {
            call: returned,
            result: Ok(values),
        } => {
            assert_eq!(*returned, call);
            assert_eq!(values.values, vec![RemoteValue::Number(9.0)]);
        }
        other => panic!("expected the delayed result, got {other:?}"),
    }
}

#[test]
fn missing_event_handler_queues_then_delivers_on_connect() {
    let mut harness = Harness::new();
    let remote = harness.event_remote();
    harness
        .server
        .remote_mut()
        .fire_client(
            reference(9),
            remote,
            RemoteArgs::plain(vec![RemoteValue::String(b"queued".to_vec())]),
        )
        .unwrap();
    for _ in 0..32 {
        harness.tick();
    }
    assert!(harness.client.remote_mut().take_events().is_empty());

    let remote = harness.event_remote();
    harness
        .client
        .remote_mut()
        .set_event_handler(remote, true)
        .unwrap();
    let deliveries = harness.client.remote_mut().take_events();
    assert_eq!(deliveries.len(), 1, "{deliveries:?}");
    assert!(matches!(
        &deliveries[0],
        RemoteDelivery::Event { args, .. }
            if args.values == vec![RemoteValue::String(b"queued".to_vec())]
    ));
}

#[test]
fn missing_function_callback_queues_then_delivers_on_ready() {
    let mut harness = Harness::new();
    let function = harness.function_remote();
    harness
        .client
        .remote_mut()
        .invoke_server(function, RemoteArgs::plain(vec![RemoteValue::Number(3.0)]))
        .unwrap();
    for _ in 0..32 {
        harness.tick();
    }
    assert!(harness.server.remote_mut().take_events().is_empty());

    let function = harness.function_remote();
    harness
        .server
        .remote_mut()
        .set_function_ready(function, true)
        .unwrap();
    let deliveries = harness.server.remote_mut().take_events();
    assert_eq!(deliveries.len(), 1, "{deliveries:?}");
    assert!(matches!(
        &deliveries[0],
        RemoteDelivery::Invocation { args, .. }
            if args.values == vec![RemoteValue::Number(3.0)]
    ));
}

#[test]
fn unreliable_payload_over_limit_is_a_typed_error() {
    let mut harness = Harness::new();
    let args = RemoteArgs::plain(vec![RemoteValue::String(vec![b'x'; 1_001])]);
    let remote = harness.unreliable_remote();
    let error = harness
        .client
        .remote_mut()
        .fire_server(remote, args)
        .unwrap_err();
    match error {
        RemoteError::PayloadTooLarge {
            reliable,
            size,
            limit,
        } => {
            assert!(!reliable);
            assert!(size > 1_000);
            assert_eq!(limit, 1_000);
        }
        other => panic!("expected an unreliable size error, got {other:?}"),
    }
    assert!(harness.client.remote_mut().take_outgoing(1).is_empty());
}

#[test]
fn reliable_payload_over_limit_is_a_typed_error() {
    let mut harness = Harness::new();
    let args = RemoteArgs::plain(vec![RemoteValue::String(vec![b'x'; 65_537])]);
    let remote = harness.event_remote();
    let error = harness
        .client
        .remote_mut()
        .fire_server(remote, args)
        .unwrap_err();
    match error {
        RemoteError::PayloadTooLarge {
            reliable,
            size,
            limit,
        } => {
            assert!(reliable);
            assert!(size > 65_536);
            assert_eq!(limit, 65_536);
        }
        other => panic!("expected a reliable size error, got {other:?}"),
    }
}

#[test]
fn cyclic_table_is_rejected_on_the_sender() {
    let mut harness = Harness::new();
    let mut graph = RemoteGraph::new();
    let table = graph.new_table();
    graph
        .insert(
            table,
            RemoteValue::String(b"self".to_vec()),
            RemoteValue::Table(table),
        )
        .unwrap();
    let args = RemoteArgs {
        graph,
        values: vec![RemoteValue::Table(table)],
    };
    let remote = harness.event_remote();
    assert_eq!(
        harness
            .client
            .remote_mut()
            .fire_server(remote, args)
            .unwrap_err(),
        RemoteError::CyclicTable
    );
}

#[test]
fn reliable_events_are_ordered_across_instances() {
    let mut harness = Harness::new();
    let first = reference(100);
    let second = reference(101);
    for remote in [first, second] {
        harness
            .server
            .remote_mut()
            .set_event_handler(RemoteInstance::new(remote, RemoteKind::Event), true)
            .unwrap();
    }
    harness
        .client
        .remote_mut()
        .fire_server(
            RemoteInstance::new(first, RemoteKind::Event),
            RemoteArgs::plain(vec![RemoteValue::Number(1.0)]),
        )
        .unwrap();
    harness
        .client
        .remote_mut()
        .fire_server(
            RemoteInstance::new(second, RemoteKind::Event),
            RemoteArgs::plain(vec![RemoteValue::Number(2.0)]),
        )
        .unwrap();
    let deliveries = harness.wait_server(2);
    assert_eq!(deliveries.len(), 2, "{deliveries:?}");
    assert!(matches!(
        &deliveries[0],
        RemoteDelivery::Event { remote, .. } if *remote == first
    ));
    assert!(matches!(
        &deliveries[1],
        RemoteDelivery::Event { remote, .. } if *remote == second
    ));
}

#[test]
fn handler_error_reaches_the_caller() {
    let mut harness = Harness::new();
    let function = harness.function_remote();
    harness
        .server
        .remote_mut()
        .set_function_ready(function, true)
        .unwrap();
    let call = harness
        .client
        .remote_mut()
        .invoke_server(function, RemoteArgs::plain(vec![]))
        .unwrap();
    let deliveries = harness.wait_server(1);
    let server_call = match &deliveries[0] {
        RemoteDelivery::Invocation { call, .. } => *call,
        other => panic!("expected an invocation, got {other:?}"),
    };
    harness
        .server
        .remote_mut()
        .respond(server_call, Err("callback exploded".to_owned()))
        .unwrap();
    let deliveries = harness.wait_client(1);
    match &deliveries[0] {
        RemoteDelivery::Result {
            call: returned,
            result: Err(message),
        } => {
            assert_eq!(*returned, call);
            assert!(message.contains("callback exploded"), "{message}");
        }
        other => panic!("expected an error result, got {other:?}"),
    }
}

#[test]
fn unreliable_without_handler_is_dropped_with_a_warning() {
    let mut harness = Harness::new();
    let remote = harness.unreliable_remote();
    harness
        .client
        .remote_mut()
        .fire_server(remote, RemoteArgs::plain(vec![RemoteValue::Number(1.0)]))
        .unwrap();
    for _ in 0..32 {
        harness.tick();
    }
    assert!(harness.server.remote_mut().take_events().is_empty());
    let warnings = harness.server.remote_mut().take_warnings();
    assert!(
        warnings.iter().any(|warning| matches!(
            warning,
            rbx_net::roblox::RemoteWarning::EventDiscarded {
                reason: rbx_net::roblox::DiscardReason::NoHandler,
                ..
            }
        )),
        "{warnings:?}"
    );
}

#[test]
fn wrong_context_calls_are_typed_errors() {
    let mut harness = Harness::new();
    let remote = harness.event_remote();
    assert_eq!(
        harness
            .server
            .remote_mut()
            .fire_server(remote, RemoteArgs::plain(vec![]))
            .unwrap_err(),
        RemoteError::WrongContext("FireServer")
    );
    let remote = harness.event_remote();
    assert_eq!(
        harness
            .client
            .remote_mut()
            .fire_client(reference(9), remote, RemoteArgs::plain(vec![]))
            .unwrap_err(),
        RemoteError::WrongContext("FireClient")
    );
    let function = harness.function_remote();
    assert_eq!(
        harness
            .server
            .remote_mut()
            .invoke_server(function, RemoteArgs::plain(vec![]))
            .unwrap_err(),
        RemoteError::WrongContext("InvokeServer")
    );
}

fn hex(text: &str) -> Vec<u8> {
    text.split_whitespace()
        .map(|byte| u8::from_str_radix(byte, 16).unwrap())
        .collect()
}

fn vector_schema() -> JoinSchema {
    let mut events = Vec::new();
    for index in 0..300 {
        events.push(SchemaEvent::new(format!("Filler{index}"), Vec::new()));
    }
    events.push(SchemaEvent::new("OnRemoteServerEvent", vec![tuple_arg()]));
    JoinSchema::new(vec![
        SchemaClass::new("RemoteEvent").with_events(events),
        SchemaClass::new("RemoteFunction").with_events(vec![SchemaEvent::new(
            "RemoteOnInvokeServer",
            vec![int_arg(), instance_arg(), tuple_arg()],
        )]),
    ])
    .unwrap()
}

#[test]
fn spec_vector_t6_remote_event_round_trip() {
    let schema = vector_schema();
    let instances = DefaultInstanceMap::new(1);
    let limits = RemoteLimits::default();
    let mut codec = RemoteCodec::new();
    let remote = Referent {
        peer: 1,
        instance: 0x0102_0304,
    };
    let args = RemoteArgs::plain(vec![
        RemoteValue::Number(1.5),
        RemoteValue::String(b"hello".to_vec()),
    ]);
    let body = codec
        .encode(
            &schema,
            RemoteRole::Client,
            RemoteLane::Reliable,
            remote,
            &RemotePayload::Event(args.clone()),
            &instances,
            &limits,
        )
        .unwrap();
    let expected = hex("01 04 03 02 01 2C 01 02 0C 3F F8 00 00 00 00 00 00 02 05 68 65 6C 6C 6F");
    assert_eq!(body, expected);

    let decoded = codec
        .decode(&schema, RemoteRole::Server, &body, &instances, &limits)
        .unwrap();
    assert_eq!(decoded.remote, remote);
    assert_eq!(decoded.payload, RemotePayload::Event(args));

    // The full section 14 vector adds the subpacket id and the chain end.
    let mut message = vec![rbx_net::roblox::ID_REPLIC_EVENT];
    message.extend_from_slice(&body);
    message.push(0);
    assert_eq!(
        message,
        hex("07 01 04 03 02 01 2C 01 02 0C 3F F8 00 00 00 00 00 00 02 05 68 65 6C 6C 6F 00")
    );
}

#[test]
fn spec_vector_t7_remote_function_call_round_trip() {
    let schema = vector_schema();
    let instances = DefaultInstanceMap::new(1);
    let limits = RemoteLimits::default();
    let mut codec = RemoteCodec::new();
    let remote = Referent {
        peer: 1,
        instance: 0x0A0B_0C0D,
    };
    let payload = RemotePayload::InvokeServer {
        call_id: 7,
        player: Some(reference(9)),
        args: RemoteArgs::plain(vec![RemoteValue::String(b"hi".to_vec())]),
    };
    let body = codec
        .encode(
            &schema,
            RemoteRole::Client,
            RemoteLane::Reliable,
            remote,
            &payload,
            &instances,
            &limits,
        )
        .unwrap();
    let expected = hex("01 0D 0C 0B 0A 2D 01 0E 01 09 00 00 00 01 02 02 68 69");
    assert_eq!(body, expected);

    let decoded = codec
        .decode(&schema, RemoteRole::Server, &body, &instances, &limits)
        .unwrap();
    assert_eq!(decoded.remote, remote);
    assert_eq!(decoded.payload, payload);

    let mut message = vec![rbx_net::roblox::ID_REPLIC_EVENT];
    message.extend_from_slice(&body);
    message.push(0);
    assert_eq!(
        message,
        hex("07 01 0D 0C 0B 0A 2D 01 0E 01 09 00 00 00 01 02 02 68 69 00")
    );
}

#[test]
fn remote_error_body_round_trips_through_the_string_cache() {
    let schema = test_schema();
    let instances = DefaultInstanceMap::new(1);
    let limits = RemoteLimits::default();
    let mut codec = RemoteCodec::new();
    let remote = Referent {
        peer: 1,
        instance: 44,
    };
    let payload = RemotePayload::InvokeError {
        call_id: 12,
        message: "callback exploded".to_owned(),
    };
    let body = codec
        .encode(
            &schema,
            RemoteRole::Server,
            RemoteLane::Reliable,
            remote,
            &payload,
            &instances,
            &limits,
        )
        .unwrap();
    let decoded = codec
        .decode(&schema, RemoteRole::Client, &body, &instances, &limits)
        .unwrap();
    assert_eq!(decoded.payload, payload);
}
