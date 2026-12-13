//! End-to-end tests for the Roblox session layer over the in-memory link.

use std::cell::RefCell;
use std::rc::Rc;

use rbx_net::roblox::{
    ApplicationHandler, ApplicationMessage, BatchCompression, Challenge, ChallengeSolver,
    ClientConfig, ClientEvent, ClientInfo, ClientSession, EarlyData, Error, Globals, Impairment,
    JoinRejection, MemoryTransport, PlaceNonce, Referent, SecurityError, ServerConfig, ServerEvent,
    ServerSession, ServiceEntry, TicketRequest, TicketSealer, TicketVerdict, TicketVerifier,
    Transport, VerifiedIdentity,
};
use rbx_raknet::Rejection;

type Log = Rc<RefCell<Vec<(u8, Vec<u8>)>>>;

fn recorder() -> (Log, Box<dyn ApplicationHandler>) {
    let log: Log = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&log);
    let handler: Box<dyn ApplicationHandler> = Box::new(move |message: ApplicationMessage<'_>| {
        let tag = match message {
            ApplicationMessage::ChainItem { id, .. }
            | ApplicationMessage::ChainRemainder { id, .. }
            | ApplicationMessage::Message { id, .. } => id,
            ApplicationMessage::CompressedBatch { .. } => 0x16,
            ApplicationMessage::Schema { .. } => 0x97,
        };
        sink.borrow_mut().push((tag, message.payload().to_vec()));
    });
    (log, handler)
}

fn app_messages(log: &Log) -> Vec<(u8, Vec<u8>)> {
    log.borrow()
        .iter()
        .filter(|(tag, _)| *tag != 0x97)
        .cloned()
        .collect()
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

fn rejecting_verifier(rejection: JoinRejection) -> Box<dyn TicketVerifier> {
    Box::new(move |_request: &TicketRequest<'_>| TicketVerdict::Rejected(rejection))
}

fn client_config() -> ClientConfig {
    ClientConfig {
        ticket: b"TICKET".to_vec(),
        player_id: 12_345,
        place_nonce: Some(PlaceNonce { value: 42 }),
        spawn_name: Some(b"Spawn".to_vec()),
        early_data: Some(EarlyData {
            hashes: vec![[7; 16]],
        }),
        ..ClientConfig::default()
    }
}

fn server_config() -> ServerConfig {
    ServerConfig {
        schema: b"rustblox test schema and snapshot".to_vec(),
        globals: Globals {
            peer_id: 1,
            services: vec![ServiceEntry {
                referent: Referent {
                    peer: 1,
                    instance: 7,
                },
                class_id: 0x21,
                watch_changes: true,
                watch_children: true,
            }],
            ..Globals::default()
        },
        ..ServerConfig::default()
    }
}

struct Harness {
    client: ClientSession,
    server: ServerSession,
    now: u64,
    client_events: Vec<ClientEvent>,
    server_events: Vec<ServerEvent>,
}

impl Harness {
    fn new(
        seed: u64,
        impairment: Impairment,
        client_config: ClientConfig,
        server_config: ServerConfig,
        verifier: Box<dyn TicketVerifier>,
    ) -> Self {
        let (client_transport, server_transport) = MemoryTransport::pair_with(seed, impairment);
        let client = ClientSession::new(
            Box::new(client_transport),
            MemoryTransport::SERVER,
            0x0123_4567_89AB_CDEF,
            client_config,
        );
        let server = ServerSession::new(
            Box::new(server_transport),
            0x0FED_CBA9_8765_4321,
            server_config,
            verifier,
        );
        Self {
            client,
            server,
            now: 0,
            client_events: Vec::new(),
            server_events: Vec::new(),
        }
    }

    fn perfect() -> Self {
        Self::new(
            7,
            Impairment::perfect(),
            client_config(),
            server_config(),
            accepting_verifier(),
        )
    }

    fn poll_once(&mut self) -> Result<(), Error> {
        self.now += 1;
        let now = self.now;
        let events = self.client.poll(now)?;
        self.client_events.extend(events);
        let events = self.server.poll(now)?;
        self.server_events.extend(events);
        Ok(())
    }

    fn advance(&mut self, milliseconds: u64) -> Result<(), Error> {
        for _ in 0..milliseconds {
            self.poll_once()?;
        }
        Ok(())
    }

    fn advance_until(
        &mut self,
        milliseconds: u64,
        mut done: impl FnMut(&Self) -> bool,
    ) -> Result<bool, Error> {
        for _ in 0..milliseconds {
            if done(self) {
                return Ok(true);
            }
            self.poll_once()?;
        }
        Ok(done(self))
    }

    fn both_joined(&self) -> bool {
        self.client.is_joined() && self.server.is_joined()
    }

    fn join(&mut self) -> Result<(), Error> {
        assert!(
            self.advance_until(60_000, Self::both_joined)?,
            "join did not complete: client={:?} server={:?} events={:?}",
            self.client.state(),
            self.server.state(),
            self.client_events
        );
        Ok(())
    }
}

#[test]
fn memory_pair_joins_in_the_required_order() {
    let mut harness = Harness::perfect();
    let (client_log, client_handler) = recorder();
    let (server_log, server_handler) = recorder();
    harness.client.set_application_handler(client_handler);
    harness.server.set_application_handler(server_handler);
    harness.join().expect("join");

    let client_tags: Vec<&str> = harness
        .client_events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::Connected => Some("connected"),
            ClientEvent::FeatureReply(_) => Some("0x93"),
            ClientEvent::Challenge(_) => Some("0x9B"),
            ClientEvent::Globals(_) => Some("0x81"),
            ClientEvent::Schema(_) => Some("0x97"),
            ClientEvent::Joined(_) => Some("joined"),
            _ => None,
        })
        .collect();
    assert_eq!(
        client_tags,
        vec!["connected", "0x93", "0x81", "0x97", "joined"]
    );

    let server_tags: Vec<&str> = harness
        .server_events
        .iter()
        .filter_map(|event| match event {
            ServerEvent::Connected => Some("connected"),
            ServerEvent::EarlyData(_) => Some("0xA7"),
            ServerEvent::ClientInfo(_) => Some("0x90"),
            ServerEvent::PlaceNonce(_) => Some("0x92"),
            ServerEvent::TicketAccepted(_) => Some("0x8A"),
            ServerEvent::SpawnName(_) => Some("0x8F"),
            ServerEvent::Joined(_) => Some("joined"),
            _ => None,
        })
        .collect();
    assert_eq!(
        server_tags,
        vec![
            "connected",
            "0xA7",
            "0x90",
            "0x92",
            "0x8A",
            "0x8F",
            "joined"
        ]
    );

    assert_eq!(harness.client.peer_id(), Some(1));
    assert_eq!(harness.client.marker(), Some(1));
    assert_eq!(
        harness
            .client
            .schema()
            .map(|schema| schema.bytes.as_slice()),
        Some(b"rustblox test schema and snapshot".as_slice())
    );
    assert_eq!(
        harness.server.identity().map(|id| id.player_id),
        Some(12_345)
    );
    assert!(app_messages(&client_log).is_empty());
    assert!(app_messages(&server_log).is_empty());
}

#[test]
fn memory_pair_exchanges_payloads_over_a_lossy_reordering_link() {
    let mut harness = Harness::new(
        0xBADC_0FFE,
        Impairment {
            latency_ms: 10,
            jitter_ms: 40,
            drop_percent: 10,
            duplicate_percent: 2,
        },
        client_config(),
        server_config(),
        accepting_verifier(),
    );
    let (client_log, client_handler) = recorder();
    let (server_log, server_handler) = recorder();
    harness.client.set_application_handler(client_handler);
    harness.server.set_application_handler(server_handler);
    harness.join().expect("join over lossy link");

    harness
        .client
        .send_chain(harness.now, &[(0x1C, b"client to server")])
        .expect("client sends");
    harness
        .server
        .send_batch(
            harness.now,
            BatchCompression::Zstd,
            b"server to client in a compressed batch",
        )
        .expect("server sends a batch");
    harness
        .server
        .send_chain(harness.now, &[(0x10, &0x0000_000Du32.to_be_bytes())])
        .expect("server sends a tag");

    assert!(
        harness
            .advance_until(30_000, |_harness| {
                app_messages(&client_log).len() == 2 && app_messages(&server_log).len() == 1
            })
            .expect("drive"),
        "payloads did not cross: client={:?} server={:?}",
        app_messages(&client_log),
        app_messages(&server_log)
    );

    assert_eq!(
        app_messages(&server_log),
        vec![(0x1C, b"client to server\0".to_vec())]
    );
    let client_messages = app_messages(&client_log);
    assert!(client_messages.contains(&(0x16, b"server to client in a compressed batch".to_vec())));
    assert!(client_messages.contains(&(0x10, 13u32.to_be_bytes().to_vec())));

    let events = harness
        .client
        .disconnect(harness.now, Some(0))
        .expect("disconnect");
    assert!(events.iter().any(|event| matches!(
        event,
        ClientEvent::Disconnected(rbx_raknet::DisconnectReason::Local { reason: Some(0) })
    )));
    let closed = harness
        .advance_until(5_000, |harness| harness.server.state().is_closed())
        .expect("drive close");
    assert!(closed, "server did not observe the disconnect");
    assert!(harness.server_events.iter().any(|event| matches!(
        event,
        ServerEvent::Disconnected(rbx_raknet::DisconnectReason::Remote { reason: Some(0) })
    )));
}

#[test]
fn keepalive_keeps_an_idle_joined_session_open() {
    let mut harness = Harness::perfect();
    let (client_log, client_handler) = recorder();
    let (server_log, server_handler) = recorder();
    harness.client.set_application_handler(client_handler);
    harness.server.set_application_handler(server_handler);
    harness.join().expect("join");
    harness.advance(45_000).expect("idle");
    assert!(harness.client.is_joined());
    assert!(harness.server.is_joined());
    assert!(app_messages(&client_log).is_empty());
    assert!(app_messages(&server_log).is_empty());
    assert!(!harness.client_events.iter().any(|event| matches!(
        event,
        ClientEvent::Disconnected(_) | ClientEvent::Rejected { .. }
    )));
}

#[test]
fn application_sends_require_a_joined_session() {
    let mut harness = Harness::new(
        11,
        Impairment::perfect(),
        client_config(),
        server_config(),
        accepting_verifier(),
    );
    let error = harness
        .server
        .send_chain(harness.now, &[(0x10, &[0, 0, 0, 1])])
        .unwrap_err();
    assert!(matches!(error, Error::State(_)));
    let error = harness
        .client
        .send_raw(harness.now, &[0x83, 0x00])
        .unwrap_err();
    assert!(matches!(error, Error::State(_)));
}

#[test]
fn ticket_rejections_are_typed() {
    for (rejection, verifier) in [
        (
            JoinRejection::ExpiredTicket,
            rejecting_verifier(JoinRejection::ExpiredTicket),
        ),
        (
            JoinRejection::InvalidTicket,
            rejecting_verifier(JoinRejection::InvalidTicket),
        ),
    ] {
        let mut harness = Harness::new(
            21,
            Impairment::perfect(),
            client_config(),
            server_config(),
            verifier,
        );
        harness
            .advance_until(10_000, |harness| harness.client.state().is_closed())
            .expect("drive");
        assert!(
            harness.client_events.iter().any(|event| matches!(
                event,
                ClientEvent::Rejected { rejection: found, kick_message: Some(_) } if *found == rejection
            )),
            "expected {rejection:?}, got {:?}",
            harness.client_events
        );
        assert!(harness.server_events.iter().any(|event| matches!(
            event,
            ServerEvent::Rejected { rejection: found, .. } if *found == rejection
        )));
    }
}

#[test]
fn version_mismatch_is_a_typed_rejection() {
    let config = ClientConfig {
        protocol_version: 99,
        ..client_config()
    };
    let mut harness = Harness::new(
        31,
        Impairment::perfect(),
        config,
        server_config(),
        accepting_verifier(),
    );
    harness
        .advance_until(10_000, |harness| harness.client.state().is_closed())
        .expect("drive");
    assert!(harness.client_events.iter().any(|event| matches!(
        event,
        ClientEvent::Rejected {
            rejection: JoinRejection::VersionMismatch,
            ..
        }
    )));
}

#[test]
fn raknet_rejections_map_to_typed_outcomes() {
    // Server full.
    let mut server = server_config();
    server.raknet.server.reject = Some(Rejection::NoFreeIncomingConnections);
    let mut harness = Harness::new(
        41,
        Impairment::perfect(),
        client_config(),
        server,
        accepting_verifier(),
    );
    harness
        .advance_until(10_000, |harness| harness.client.state().is_closed())
        .expect("drive");
    assert!(harness.client_events.iter().any(|event| matches!(
        event,
        ClientEvent::Rejected {
            rejection: JoinRejection::ServerFull,
            ..
        }
    )));

    // Banned.
    let mut server = server_config();
    server.raknet.server.reject = Some(Rejection::Banned);
    let mut harness = Harness::new(
        43,
        Impairment::perfect(),
        client_config(),
        server,
        accepting_verifier(),
    );
    harness
        .advance_until(10_000, |harness| harness.client.state().is_closed())
        .expect("drive");
    assert!(harness.client_events.iter().any(|event| matches!(
        event,
        ClientEvent::Rejected {
            rejection: JoinRejection::Banned,
            ..
        }
    )));

    // Invalid product password.
    let mut client = client_config();
    client.raknet.password = b"wrong".to_vec();
    let mut server = server_config();
    server.raknet.server.required_password = Some(b"right".to_vec());
    let mut harness = Harness::new(
        47,
        Impairment::perfect(),
        client,
        server,
        accepting_verifier(),
    );
    harness
        .advance_until(10_000, |harness| harness.client.state().is_closed())
        .expect("drive");
    assert!(harness.client_events.iter().any(|event| matches!(
        event,
        ClientEvent::Rejected {
            rejection: JoinRejection::InvalidPassword,
            ..
        }
    )));
}

#[test]
fn challenge_is_optional_and_answers_are_checked() {
    use rbx_net::roblox::Challenge;

    let challenge = Challenge {
        int1: 1,
        challenge: 0x1122_3344,
        script: b"challenge script".to_vec(),
        signature: None,
    };
    let mut server = server_config();
    server.challenge = Some(rbx_net::roblox::ChallengePolicy {
        challenge: challenge.clone(),
        expected_answer: 7,
    });

    let mut harness = Harness::new(
        51,
        Impairment::perfect(),
        ClientConfig {
            challenge_answer: Some(7),
            ..client_config()
        },
        server.clone(),
        accepting_verifier(),
    );
    harness.join().expect("join with the right answer");
    assert!(
        harness
            .client_events
            .iter()
            .any(|event| matches!(event, ClientEvent::Challenge(found) if *found == challenge))
    );

    let mut harness = Harness::new(
        53,
        Impairment::perfect(),
        ClientConfig {
            challenge_answer: Some(8),
            ..client_config()
        },
        server,
        accepting_verifier(),
    );
    harness
        .advance_until(10_000, |harness| harness.client.state().is_closed())
        .expect("drive");
    assert!(harness.client_events.iter().any(|event| matches!(
        event,
        ClientEvent::Rejected {
            rejection: JoinRejection::ChallengeFailed,
            ..
        }
    )));
}

struct RecordingSealer {
    seen: Rc<RefCell<Vec<Vec<u8>>>>,
}

impl TicketSealer for RecordingSealer {
    fn seal(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, SecurityError> {
        self.seen.borrow_mut().push(plaintext.to_vec());
        Ok(plaintext.to_vec())
    }
}

struct FailingSealer;

impl TicketSealer for FailingSealer {
    fn seal(&mut self, _plaintext: &[u8]) -> Result<Vec<u8>, SecurityError> {
        Err(SecurityError::MissingField("ClientTicket"))
    }
}

#[test]
fn the_ticket_sealer_sees_the_plaintext_and_can_rewrite_it() {
    let seen: Rc<RefCell<Vec<Vec<u8>>>> = Rc::new(RefCell::new(Vec::new()));
    let mut harness = Harness::perfect();
    harness.client.set_ticket_sealer(Box::new(RecordingSealer {
        seen: Rc::clone(&seen),
    }));
    harness.join().expect("join with a passthrough sealer");
    let seen = seen.borrow();
    assert_eq!(seen.len(), 1, "the 0x8A message is sealed once");
    assert_eq!(seen[0].first(), Some(&0x8A));

    // A sealer that cannot protect the message fails the join with a typed
    // security error instead of sending the plaintext.
    let mut harness = Harness::perfect();
    harness.client.set_ticket_sealer(Box::new(FailingSealer));
    let error = harness.join().expect_err("a failing sealer fails the join");
    assert!(
        matches!(
            error,
            Error::Security(SecurityError::MissingField("ClientTicket"))
        ),
        "{error:?}"
    );
}

struct FixedSolver {
    answer: u32,
    seen: Rc<RefCell<Option<u32>>>,
}

impl ChallengeSolver for FixedSolver {
    fn solve(&mut self, challenge: &Challenge) -> Result<Vec<u8>, SecurityError> {
        *self.seen.borrow_mut() = Some(challenge.challenge);
        Ok(rbx_net::roblox::ChallengeAnswer {
            challenge: challenge.challenge,
            answer: self.answer,
        }
        .encode())
    }
}

#[test]
fn a_challenge_solver_replaces_the_fixed_answer() {
    let challenge = Challenge {
        int1: 1,
        challenge: 0x1122_3344,
        script: b"challenge script".to_vec(),
        signature: None,
    };
    let mut server = server_config();
    server.challenge = Some(rbx_net::roblox::ChallengePolicy {
        challenge: challenge.clone(),
        expected_answer: 7,
    });
    let seen: Rc<RefCell<Option<u32>>> = Rc::new(RefCell::new(None));
    let mut harness = Harness::new(
        57,
        Impairment::perfect(),
        client_config(),
        server.clone(),
        accepting_verifier(),
    );
    harness.client.set_challenge_solver(Box::new(FixedSolver {
        answer: 7,
        seen: Rc::clone(&seen),
    }));
    harness.join().expect("join with a solver-provided answer");
    assert_eq!(*seen.borrow(), Some(0x1122_3344));

    let mut harness = Harness::new(
        59,
        Impairment::perfect(),
        client_config(),
        server,
        accepting_verifier(),
    );
    harness.client.set_challenge_solver(Box::new(FixedSolver {
        answer: 8,
        seen: Rc::new(RefCell::new(None)),
    }));
    harness
        .advance_until(10_000, |harness| harness.client.state().is_closed())
        .expect("drive");
    assert!(harness.client_events.iter().any(|event| matches!(
        event,
        ClientEvent::Rejected {
            rejection: JoinRejection::ChallengeFailed,
            ..
        }
    )));
}

#[test]
fn malformed_post_join_messages_are_typed_errors() {
    let malformed: &[&[u8]] = &[
        &[0x81, 0x00],
        &[0x93, 0x00, 0x00, 0x7F],
        &[0x83, 0x16, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0x01],
        &[0x97, 0xA3, 0xCF, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF],
        &[0x98, 0xFF, 0xFF, 0xFF, 0xFF],
    ];
    for message in malformed {
        let mut harness = Harness::perfect();
        harness.join().expect("join");
        harness
            .server
            .send_raw(harness.now, message)
            .expect("server sends malformed bytes");
        let mut error = None;
        for _ in 0..200 {
            harness.now += 1;
            match harness.client.poll(harness.now) {
                Ok(events) => harness.client_events.extend(events),
                Err(found) => {
                    error = Some(found);
                    break;
                }
            }
            harness.server.poll(harness.now).expect("server poll");
        }
        assert!(
            matches!(error, Some(Error::Decode(_))),
            "message {message:02X?} produced {error:?}"
        );
        // The session stays usable; the typed error did not poison it.
        assert!(!harness.client.state().is_closed());
    }
}

#[test]
fn client_info_and_globals_round_trip() {
    let info = ClientInfo::new(b"{\"RandomSeed1\":1}");
    let client = ClientConfig {
        client_info: info.clone(),
        ..client_config()
    };
    let mut harness = Harness::new(
        61,
        Impairment::perfect(),
        client,
        server_config(),
        accepting_verifier(),
    );
    harness.join().expect("join");
    assert_eq!(harness.server.client_info(), Some(&info));
}

struct NowClock(u64);

impl rbx_raknet::Clock for NowClock {
    fn now_millis(&self) -> u64 {
        self.0
    }
}

/// A raw RakNet server that completes the transport handshake but never speaks
/// the application join, used to exercise the client's validation timeout.
struct RawPeer {
    session: rbx_raknet::Session,
    transport: MemoryTransport,
}

impl RawPeer {
    fn new(transport: MemoryTransport) -> Self {
        Self {
            session: rbx_raknet::Session::new_server(rbx_raknet::Config::default(), 0xAABB_CCDD),
            transport,
        }
    }

    fn pump(&mut self, now: u64) {
        let clock = NowClock(now);
        while let Some(incoming) = self.transport.receive(now).expect("raw receive") {
            let output = self
                .session
                .receive(&clock, &incoming.bytes, incoming.from)
                .expect("raw session receive");
            for datagram in output.datagrams {
                self.transport
                    .send(now, MemoryTransport::CLIENT, &datagram)
                    .expect("raw send");
            }
        }
        let output = self.session.poll(&clock).expect("raw poll");
        for datagram in output.datagrams {
            self.transport
                .send(now, MemoryTransport::CLIENT, &datagram)
                .expect("raw send");
        }
    }
}

#[test]
fn join_timeout_is_a_typed_rejection() {
    let (client_transport, server_transport) = MemoryTransport::pair(71);
    let config = ClientConfig {
        join_timeout_ms: 500,
        ..client_config()
    };
    let mut client = ClientSession::new(
        Box::new(client_transport),
        MemoryTransport::SERVER,
        1,
        config,
    );
    let mut peer = RawPeer::new(server_transport);
    let mut events = Vec::new();
    for now in 1..30_000u64 {
        events.extend(client.poll(now).expect("client poll"));
        peer.pump(now);
        if client.state().is_closed() {
            break;
        }
    }
    assert!(
        events.iter().any(|event| matches!(
            event,
            ClientEvent::Rejected {
                rejection: JoinRejection::Timeout,
                ..
            }
        )),
        "events: {events:?}"
    );
    assert!(client.state().is_closed());
}

#[test]
#[ignore = "binds real UDP sockets on 127.0.0.1"]
fn udp_loopback_joins() {
    use std::time::{Duration, Instant};

    use rbx_net::roblox::UdpTransport;

    let server_transport = UdpTransport::bind("127.0.0.1:0").expect("bind server");
    let server_address = server_transport.local_address().expect("server address");
    let client_transport = UdpTransport::bind("127.0.0.1:0").expect("bind client");
    let mut client = ClientSession::new(
        Box::new(client_transport),
        server_address,
        1,
        client_config(),
    );
    let mut server = ServerSession::new(
        Box::new(server_transport),
        2,
        server_config(),
        accepting_verifier(),
    );
    let start = Instant::now();
    let mut joined = false;
    while start.elapsed() < Duration::from_secs(5) {
        let now = start.elapsed().as_millis() as u64;
        client.poll(now).expect("client poll");
        server.poll(now).expect("server poll");
        if client.is_joined() && server.is_joined() {
            joined = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(joined, "UDP loopback join did not complete");
}
