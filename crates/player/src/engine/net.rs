//! One in-process server and its client contexts over the Roblox protocol.
//!
//! A [`Session`] owns one server [`Engine`] and one client [`Engine`] per
//! connected player. The server runs one `rbx-net` Roblox `ServerSession` per
//! client on its own loopback UDP socket; each client runs a `ClientSession`
//! whose socket talks to that server address. Joining is driven synchronously
//! during construction with a simulated millisecond clock, so no wall clock or
//! scheduler is involved.
//!
//! The server's tree is exported through the protocol's join-data schema and
//! creation records. After the join, the server services keep the replica in
//! step:
//!
//! - new instances and ordinary replicated property changes travel as
//!   `0x0B` creation-record batches on the reliable-ordered chain;
//! - destroys travel as `0x01` delete records;
//! - `BasePart.Size` travels on the specialised `0x03` property channel;
//!   `BasePart.Color` and `Part.Shape` travel in the class-relative create and
//!   state records, because the global `0x03` property index is keyed by name
//!   and other classes declare those names with different wire types;
//! - remote events and functions travel through `rbx-net`'s remote service;
//! - a client's character intent travels as a host-private unreliable remote
//!   event. The protocol has no character-intent message, and routing the
//!   intent through the documented remote carrier avoids inventing a wire id;
//!   the instance is not present in either tree, so scripts cannot see it.
//!
//! `BasePart.CFrame` is an ordinary replicated property, so authoritative
//! character poses cross exactly rather than through the quantised `0x85`
//! physics channel. Client `0x85` uploads are accepted for assemblies inside
//! the sender's own character and applied to the server tree.
//!
//! The script host drives the frame phases and calls the network service's
//! receive and send points inside [`Engine::advance`], following
//! `docs/spec/frame-pipeline.md`.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::net::Ipv4Addr;
use std::rc::Rc;

use rbx_dom::{Dom, EventArgs, Instance, SignalKind, SignalTarget};
use rbx_math::{BrickColor, Vector3};
use rbx_net::roblox::join::{
    DeferredStrings, ID_REPLIC_JOIN_DATA, JoinData, JoinInstance, JoinSchema, NetValueLimits,
    StringCache, wire_type_for_variant,
};
use rbx_net::roblox::{
    ApplicationMessage, ClientConfig, ClientEvent, ClientInfo, ClientSession, Globals, JoinError,
    PhysicsDirection, PhysicsLimits, PhysicsMessage, PhysicsPacket, PlaceNonce, Referent,
    RemoteArgs as WireArgs, RemoteCall as WireCall, RemoteDelivery, RemoteError,
    RemoteGraph as WireGraph, RemoteInstance, RemoteInstances, RemoteKind,
    RemoteTableId as WireTableId, RemoteValue as WireValue, SPECIALIZED_PROPERTY_NAMES,
    ServerConfig, ServerEvent, ServerSession, ServiceEntry, TicketRequest, TicketVerdict,
    TicketVerifier, UdpTransport, VerifiedIdentity, VisualProperty, VisualQueue, VisualReplica,
    VisualUpdate, with_remote_events,
};
use rbx_raknet::roblox::{ChainTrailer, decode_chain_body};
use rbx_raknet::wire::{Reader, Writer};
use rbx_script::{
    ChatMessageData, ErrorRecord, NetworkError, NetworkEvent, NetworkService, OutputKind,
    RemoteArgs, RemoteCall, RemoteGraph, RemoteTableId, RemoteValue, ScriptContextKind,
    ScriptError, ScriptMetadata,
};
use rbx_variant::{Ref, Variant};

use super::humanoid::MovementIntent;
use super::{CharacterSystem, Engine, EngineError, PlaceClasses, ReflectionMetadata};

/// The join pump budget in simulated milliseconds.
const JOIN_POLL_LIMIT: u64 = 240_000;

/// The largest join-data batch the session sends in one chain item.
///
/// Terrain blobs live in one creation record, which the join encoder cannot
/// split, so the batch must comfortably exceed a realistic `SmoothGrid`; the
/// RakNet chain cap is 8 MiB.
const JOIN_BATCH_BYTES: usize = 1024 * 1024;

/// The server's referent namespace, also sent in `0x81`.
const SERVER_PEER: u32 = 1;

/// The peer namespace a client writes for instances it created itself.
const SELF_PEER: u32 = u32::MAX;

/// The wire referent of the host-private character-intent remote.
///
/// The instance id is the reserved maximum; the server allocates instance ids
/// from live references, which are far below it.
const INTENT_REFERENT: Referent = Referent {
    peer: SERVER_PEER,
    instance: u32::MAX,
};

/// The synthetic handle of the character-intent remote.
fn intent_reference() -> Ref {
    Ref::new(u64::from(u32::MAX)).expect("the intent reference is non-zero")
}

/// The wire referent of the host-private text-chat remote.
const CHAT_REFERENT: Referent = Referent {
    peer: SERVER_PEER,
    instance: u32::MAX - 1,
};

/// The synthetic handle of the text-chat remote.
fn chat_reference() -> Ref {
    Ref::new(u64::from(u32::MAX - 1)).expect("the chat reference is non-zero")
}

/// The application protocol version both peers claim.
const PROTOCOL_VERSION: u32 = 36;

/// The join timeout used while the session drives its own clock.
const JOIN_TIMEOUT_MS: u64 = 120_000;

/// One captured output line tagged with the context that produced it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionOutput {
    /// `"server"` or `"clientN"`, one-based.
    pub context: String,
    /// Whether the line came from `print` or `warn`.
    pub kind: OutputKind,
    /// The joined text, without a trailing newline.
    pub text: String,
}

/// One uncaught error tagged with the context that produced it.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionErrorRecord {
    /// `"server"` or `"clientN"`, one-based.
    pub context: String,
    /// The captured error.
    pub record: ErrorRecord,
}

/// A failure to build or drive an in-process session.
#[derive(Debug)]
pub enum SessionError {
    /// A script host could not be created.
    Engine(EngineError),
    /// The script host rejected a tree or host operation.
    Script(ScriptError),
    /// The instance tree rejected an operation.
    Dom(rbx_dom::DomError),
    /// A starter container could not be exported for copying.
    Export(rbx_formats::dom::ExportError),
    /// The arguments do not describe a valid session.
    InvalidConfig(&'static str),
    /// A client did not finish its join within the bounded join pumps.
    ClientNotLoaded,
    /// The protocol layer rejected a join, a message or an operation.
    Protocol(String),
    /// A replica could not be materialised from the server's snapshot.
    Replica(String),
}

impl fmt::Display for SessionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Engine(error) => write!(formatter, "script host error: {error}"),
            Self::Script(error) => write!(formatter, "script host error: {error}"),
            Self::Dom(error) => write!(formatter, "instance tree error: {error}"),
            Self::Export(error) => write!(formatter, "starter container error: {error}"),
            Self::InvalidConfig(message) => formatter.write_str(message),
            Self::ClientNotLoaded => formatter.write_str("the client did not finish joining"),
            Self::Protocol(error) => write!(formatter, "network protocol error: {error}"),
            Self::Replica(error) => write!(formatter, "replica error: {error}"),
        }
    }
}

impl std::error::Error for SessionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Engine(error) => Some(error),
            Self::Script(error) => Some(error),
            Self::Dom(error) => Some(error),
            Self::Export(error) => Some(error),
            Self::InvalidConfig(_)
            | Self::ClientNotLoaded
            | Self::Protocol(_)
            | Self::Replica(_) => None,
        }
    }
}

impl From<EngineError> for SessionError {
    fn from(error: EngineError) -> Self {
        Self::Engine(error)
    }
}

impl From<ScriptError> for SessionError {
    fn from(error: ScriptError) -> Self {
        Self::Script(error)
    }
}

impl From<rbx_dom::DomError> for SessionError {
    fn from(error: rbx_dom::DomError) -> Self {
        Self::Dom(error)
    }
}

impl From<rbx_formats::dom::ExportError> for SessionError {
    fn from(error: rbx_formats::dom::ExportError) -> Self {
        Self::Export(error)
    }
}

impl From<rbx_net::roblox::Error> for SessionError {
    fn from(error: rbx_net::roblox::Error) -> Self {
        Self::Protocol(error.to_string())
    }
}

impl From<JoinError> for SessionError {
    fn from(error: JoinError) -> Self {
        Self::Protocol(error.to_string())
    }
}

impl From<rbx_net::roblox::TransportError> for SessionError {
    fn from(error: rbx_net::roblox::TransportError) -> Self {
        Self::Protocol(error.to_string())
    }
}

impl From<rbx_script::NetworkError> for SessionError {
    fn from(error: rbx_script::NetworkError) -> Self {
        Self::Script(ScriptError::Network(error))
    }
}

impl From<SessionError> for NetworkError {
    fn from(error: SessionError) -> Self {
        NetworkError::Rejected(error.to_string())
    }
}

/// One server plus its connected client script hosts.
pub struct Session {
    server: Engine,
    server_network: Rc<RefCell<ServerNetwork>>,
    clients: Vec<ClientHandle>,
    dt: f64,
}

struct ClientHandle {
    engine: Engine,
}

impl fmt::Debug for Session {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Session")
            .field("clients", &self.clients.len())
            .field("dt", &self.dt)
            .field("time", &self.server.time())
            .finish_non_exhaustive()
    }
}

impl Session {
    /// Builds a server and `clients` client contexts over `dom`.
    ///
    /// Every player is created and its client completes the join handshake
    /// and initial snapshot first, then the server scripts boot. That order
    /// lets the server register remote handlers and callbacks for every
    /// connected client; `Players.PlayerAdded` is queued during the handshake
    /// and fires at the first `Session::advance`. Each client boot copies
    /// `StarterPlayerScripts` into its `PlayerScripts` first. The caller then
    /// advances frames with [`Session::advance`].
    pub fn new(dom: Dom, clients: usize, dt: f64) -> Result<Self, SessionError> {
        let content = Rc::new(RefCell::new(super::ContentHost::empty(".")));
        Self::with_content(dom, clients, dt, Some(content))
    }

    /// Builds a session whose engines share one content backend.
    pub fn with_content(
        dom: Dom,
        clients: usize,
        dt: f64,
        content: Option<super::SharedContentHost>,
    ) -> Result<Self, SessionError> {
        Self::with_content_and_setup(dom, clients, dt, content, |_| {})
    }

    /// Builds a session and configures the server engine before it boots.
    ///
    /// `setup` runs after the server [`Engine`] exists but before any server
    /// script starts, so integration hosts can install providers whose
    /// services must be reachable from a script's first resumption point.
    pub fn with_content_and_setup(
        dom: Dom,
        clients: usize,
        dt: f64,
        content: Option<super::SharedContentHost>,
        setup: impl FnOnce(&mut Engine),
    ) -> Result<Self, SessionError> {
        Self::with_content_and_setups(dom, clients, dt, content, setup, |_| {})
    }

    /// Builds a session and configures both sides before they boot.
    ///
    /// `setup_server` runs before server scripts start and `setup_client` runs
    /// before each client script starts. An embedding host uses the client
    /// hook to select a core script directory or install a provider.
    pub fn with_content_and_setups(
        dom: Dom,
        clients: usize,
        dt: f64,
        content: Option<super::SharedContentHost>,
        setup_server: impl FnOnce(&mut Engine),
        setup_client: impl Fn(&mut Engine),
    ) -> Result<Self, SessionError> {
        Self::with_content_and_setups_profiled(
            dom,
            clients,
            dt,
            content,
            setup_server,
            setup_client,
            None,
        )
    }

    /// [`Self::with_content_and_setups`] with optional boot phase timings.
    pub fn with_content_and_setups_profiled(
        dom: Dom,
        clients: usize,
        dt: f64,
        content: Option<super::SharedContentHost>,
        setup_server: impl FnOnce(&mut Engine),
        setup_client: impl Fn(&mut Engine),
        mut phases: Option<&mut super::SessionBootPhases>,
    ) -> Result<Self, SessionError> {
        if !dt.is_finite() || dt < 0.0 {
            return Err(SessionError::InvalidConfig(
                "the frame delta must be finite and non-negative",
            ));
        }
        let metadata: Rc<dyn ScriptMetadata> = Rc::new(ReflectionMetadata::default());
        let badge_store = Rc::new(RefCell::new(rbx_script::BadgeStore::new()));
        let mut server = Engine::with_metadata_and_content(
            dom,
            ScriptContextKind::Server,
            Rc::clone(&metadata),
            content.clone(),
        )
        .map_err(SessionError::Engine)?;
        server.set_badge_store(Some(Rc::clone(&badge_store)));
        setup_server(&mut server);
        let server_dom = server.context().dom();
        let players =
            server
                .context_mut()
                .get_service("Players")?
                .ok_or(SessionError::InvalidConfig(
                    "the Players service is unavailable",
                ))?;

        let schema = Rc::new(build_schema()?);
        let schema_bytes = schema.encode(&NetValueLimits::DEFAULT)?;
        let identity = Rc::new(RefCell::new(ServerIdentity::new()));

        // Phase one: create every player and connect every client's
        // transport. The initial snapshot waits until the server has booted
        // and run its first frame, matching the official join sequence: by
        // then server scripts have created `leaderstats`, the player's
        // `Backpack` and the default text channels, so the client boots over
        // the same tree it would see from a live server.
        let mut now_ms = 0u64;
        let globals = build_globals(&server_dom, &schema, &identity)?;
        let mut joins = Vec::with_capacity(clients);
        let claimed_user_id = server.context().local_user_id();
        for index in 0..clients {
            let player = create_player(&server_dom, &players, index, claimed_user_id)?;
            let player_id = player_id_of(index);
            let (mut server_session, mut client_session) =
                connect_peer(&schema_bytes, &globals, player_id, index, &mut now_ms)?;
            let server_payloads = Rc::new(RefCell::new(Vec::new()));
            install_application_handler(
                &mut server_session,
                &server_payloads,
                &Rc::new(Cell::new(0)),
            );
            let identity_for_server = ServerInstances::new(Rc::clone(&identity));
            server_session
                .enable_remotes((*schema).clone(), Box::new(identity_for_server))
                .map_err(SessionError::from)?;
            server_session
                .remote_mut()
                .set_event_handler(
                    RemoteInstance::new(intent_reference(), RemoteKind::UnreliableEvent),
                    true,
                )
                .map_err(|error| SessionError::Protocol(error.to_string()))?;
            server_session
                .remote_mut()
                .set_event_handler(
                    RemoteInstance::new(chat_reference(), RemoteKind::Event),
                    true,
                )
                .map_err(|error| SessionError::Protocol(error.to_string()))?;

            let join_count = Rc::new(Cell::new(0usize));
            let payloads = Rc::new(RefCell::new(Vec::new()));
            install_application_handler(&mut client_session, &payloads, &join_count);
            joins.push(JoinedPeer {
                server: Some(server_session),
                client: client_session,
                player: player.referent(),
                player_id,
                payloads,
                server_payloads,
                join_count,
            });
        }

        // Phase two: install the server replication service, boot the server
        // scripts and run their first frame. Player creation and setup writes
        // are discarded: the join snapshot carries the resulting tree.
        let server_characters = server.characters();
        let peers = joins
            .iter()
            .map(|peer| PeerReplication {
                session: None,
                player: peer.player,
                payloads: Rc::clone(&peer.server_payloads),
                known: HashSet::new(),
                ready: false,
                visual: VisualQueue::new(),
                reported: false,
                removing: false,
                last_intent: 0,
            })
            .collect::<Vec<_>>();
        let server_network = Rc::new(RefCell::new(ServerNetwork {
            schema: Rc::clone(&schema),
            dom: Rc::clone(&server_dom),
            characters: server_characters,
            identity: Rc::clone(&identity),
            peers,
            events: Vec::new(),
            changed: BTreeMap::new(),
            moved: HashSet::new(),
            destroyed: Vec::new(),
            scope_dirty: false,
            pending_removals: Vec::new(),
            queued_removals: HashSet::new(),
            outbound_wire: HashMap::new(),
            inbound: HashMap::new(),
            next_token: 1,
            now_ms,
        }));
        for (index, peer) in joins.iter_mut().enumerate() {
            let session = peer
                .server
                .take()
                .ok_or(SessionError::InvalidConfig("a server session is missing"))?;
            server_network.borrow_mut().peers[index].session = Some(session);
        }
        server_dom.drain_events();
        let service: Rc<RefCell<dyn NetworkService>> = server_network.clone();
        server.context_mut().set_network_service(service);
        server.boot_profiled(phases.as_deref_mut().map(|phases| &mut phases.server_boot));
        // Let the server's `PlayerAdded` handlers create per-player state the
        // way the live join sequence does, without running a simulation or
        // content frame. The snapshot then carries that state.
        server
            .context_mut()
            .receive_network()
            .map_err(|error| SessionError::Engine(error.into()))?;

        // Phase three: deliver each client's snapshot from the booted server.
        for index in 0..joins.len() {
            let scope = scope_for(&server_dom, joins[index].player);
            let data = build_join_data(&server_dom, &scope, &identity)?;
            let batches =
                data.encode_batches(&schema, &NetValueLimits::DEFAULT, JOIN_BATCH_BYTES)?;
            let expected = batches.len();
            let join_count = Rc::clone(&joins[index].join_count);
            {
                let mut network = server_network.borrow_mut();
                let session = network.peers[index]
                    .session
                    .as_mut()
                    .ok_or(SessionError::InvalidConfig("a server session is missing"))?;
                for batch in &batches {
                    session.send_chain(now_ms, &[(ID_REPLIC_JOIN_DATA, batch.as_slice())])?;
                }
                // Tag 13 marks the initial join data complete for a compatible
                // client; this host also tracks the batch count itself.
                session.send_chain(now_ms, &[(0x10, &13u32.to_be_bytes())])?;
                drive_until(session, &mut joins[index].client, &mut now_ms, |_, _| {
                    join_count.get() >= expected
                })?;
                network.peers[index].known = scope.iter().copied().collect();
                network.peers[index].ready = true;
            }
        }

        let mut client_joins = Vec::with_capacity(joins.len());
        for join in joins.into_iter() {
            client_joins.push(ClientJoin {
                client: join.client,
                player_id: join.player_id,
                payloads: join.payloads,
            });
        }

        // Phase four: build each client replica and script host over the
        // snapshot, apply the initial specialised visuals, then boot.
        let mut handles = Vec::with_capacity(client_joins.len());
        for (index, join) in client_joins.into_iter().enumerate() {
            let snapshot_start = phases.as_ref().map(|_| std::time::Instant::now());
            let snapshot = decode_snapshot(&join.payloads, &schema)?;
            if let (Some(phases), Some(start)) = (phases.as_deref_mut(), snapshot_start) {
                phases.snapshots += start.elapsed();
            }
            let replica_start = phases.as_ref().map(|_| std::time::Instant::now());
            let replica = build_replica(&snapshot)?;
            if let (Some(phases), Some(start)) = (phases.as_deref_mut(), replica_start) {
                phases.replicas += start.elapsed();
            }
            let client_start = phases.as_ref().map(|_| std::time::Instant::now());
            let bindings = snapshot_bindings(&replica.tree, &replica.imported)?;
            apply_join_assigned_properties(&replica.tree, &bindings, &replica.dom);
            let identity = Rc::new(RefCell::new(ClientIdentity::new(bindings)));
            let local_player = find_local_player(&replica.dom, join.player_id);
            // `DisplayName` is client-only and not part of the replicated
            // schema; the local replica takes it from the server's account
            // data. The offline session has no account layer, so a synthetic
            // player's display name equals its username.
            if let Some(player) = &local_player
                && player
                    .get_property("DisplayName")
                    .is_none_or(|value| matches!(&value, Variant::String(text) if text.is_empty()))
            {
                let _ = player.load_property("DisplayName", Variant::String(player.name()));
            }
            copy_starter_player_scripts(&server_dom, &replica.dom, local_player.as_ref())?;
            let mut engine = Engine::with_metadata_and_content(
                replica.dom,
                ScriptContextKind::Client,
                Rc::clone(&metadata),
                content.clone(),
            )
            .map_err(SessionError::Engine)?;
            engine.set_local_player(local_player.as_ref().map(Instance::referent));
            engine.set_badge_store(Some(Rc::clone(&badge_store)));
            let client_network = Rc::new(RefCell::new(ClientNetwork::new(
                join.client,
                engine.context().dom(),
                (*schema).clone(),
                identity,
                local_player.as_ref().map(Instance::referent),
                join.payloads,
                now_ms,
            )?));
            let service: Rc<RefCell<dyn NetworkService>> = client_network.clone();
            engine.context_mut().set_network_service(service);
            let sink = Rc::clone(&client_network);
            engine
                .characters()
                .borrow_mut()
                .set_intent_sink(Box::new(move |intent| {
                    sink.borrow_mut().queue_intent(intent);
                }));
            server_network.borrow_mut().send_initial_visuals(index)?;
            for _ in 0..4 {
                client_network.borrow_mut().receive()?;
            }
            setup_client(&mut engine);
            if let (Some(phases), Some(start)) = (phases.as_deref_mut(), client_start) {
                phases.clients += start.elapsed();
            }
            engine.boot_profiled(phases.as_deref_mut().map(|phases| &mut phases.client_boot));
            handles.push(ClientHandle { engine });
        }
        Ok(Self {
            server,
            server_network,
            clients: handles,
            dt,
        })
    }

    /// The configured simulated seconds per frame.
    pub fn frame_delta(&self) -> f64 {
        self.dt
    }

    /// The number of connected client contexts.
    pub fn client_count(&self) -> usize {
        self.clients.len()
    }

    /// The server script host.
    pub fn server(&self) -> &Engine {
        &self.server
    }

    /// Mutable access to the server script host.
    pub fn server_mut(&mut self) -> &mut Engine {
        &mut self.server
    }

    /// One client script host, by zero-based index.
    pub fn client(&self, index: usize) -> Option<&Engine> {
        self.clients.get(index).map(|client| &client.engine)
    }

    /// Mutable access to one client script host, by zero-based index.
    pub fn client_mut(&mut self, index: usize) -> Option<&mut Engine> {
        self.clients.get_mut(index).map(|client| &mut client.engine)
    }

    /// Advances every context by one frame.
    ///
    /// The server frame runs first, then each client frame in connection
    /// order. Replication receive and send happen inside each context's
    /// [`Engine::advance`] at the spec's frame-pipeline points. Only the
    /// server's engine runs the physics step; a client engine is constructed
    /// without the step hook and observes the server's poses as replicated
    /// `CFrame` changes.
    pub fn advance(&mut self) {
        self.server.advance(self.dt);
        for client in &mut self.clients {
            client.engine.advance(self.dt);
        }
    }

    /// Advances `frames` frames.
    pub fn run(&mut self, frames: u64) {
        for _ in 0..frames {
            self.advance();
        }
    }

    /// Takes every output record captured since the previous call.
    ///
    /// Records are grouped in execution order: the server's first, then each
    /// client's in connection order.
    pub fn take_outputs(&mut self) -> Vec<SessionOutput> {
        let mut records = Vec::new();
        for record in self.server.take_output() {
            records.push(SessionOutput {
                context: "server".to_owned(),
                kind: record.kind,
                text: record.text,
            });
        }
        for (index, client) in self.clients.iter_mut().enumerate() {
            let context = format!("client{}", index + 1);
            for record in client.engine.take_output() {
                records.push(SessionOutput {
                    context: context.clone(),
                    kind: record.kind,
                    text: record.text,
                });
            }
        }
        records
    }

    /// Takes every uncaught-error record captured since the previous call.
    pub fn take_errors(&mut self) -> Vec<SessionErrorRecord> {
        let mut records = Vec::new();
        for record in self.server.take_errors() {
            records.push(SessionErrorRecord {
                context: "server".to_owned(),
                record,
            });
        }
        for (index, client) in self.clients.iter_mut().enumerate() {
            let context = format!("client{}", index + 1);
            for record in client.engine.take_errors() {
                records.push(SessionErrorRecord {
                    context: context.clone(),
                    record,
                });
            }
        }
        records
    }

    /// Every network receive or send failure recorded so far, tagged with its
    /// context.
    pub fn take_network_errors(&mut self) -> Vec<(String, NetworkError)> {
        let mut records = Vec::new();
        for error in self.server.context().network_errors() {
            records.push(("server".to_owned(), error));
        }
        for (index, client) in self.clients.iter_mut().enumerate() {
            let context = format!("client{}", index + 1);
            for error in client.engine.context().network_errors() {
                records.push((context.clone(), error));
            }
        }
        records
    }

    /// Disconnects every client at the server.
    ///
    /// The disconnect events are queued; the next [`Session::advance`] fires
    /// `Players.PlayerRemoving` for each player before the replica is removed.
    pub fn disconnect_clients(&mut self) -> Result<(), SessionError> {
        self.server_network.borrow_mut().disconnect_all();
        Ok(())
    }
}

/// A peer whose join completed but whose client context is not built yet.
struct JoinedPeer {
    server: Option<ServerSession>,
    client: ClientSession,
    player: Ref,
    player_id: i64,
    payloads: Rc<RefCell<Vec<Incoming>>>,
    server_payloads: Rc<RefCell<Vec<Incoming>>>,
    join_count: Rc<Cell<usize>>,
}

struct ClientJoin {
    client: ClientSession,
    player_id: i64,
    payloads: Rc<RefCell<Vec<Incoming>>>,
}

/// The materialised client replica of a join snapshot.
struct Replica {
    dom: Dom,
    tree: rbx_formats::Tree,
    imported: Vec<Instance>,
}

/// Builds the schema both peers use: every reflection class, the specialised
/// visual properties and the hidden remote-event declarations.
fn build_schema() -> Result<JoinSchema, JoinError> {
    let database = rbx_reflection::database();
    let classes = database
        .classes()
        .iter()
        .map(|class| class.name.as_str())
        .collect::<Vec<_>>();
    // Terrain's voxel blobs are `NotReplicated` and travel on a specialised
    // terrain channel in the live client. The in-process session has no such
    // channel yet, so the join snapshot carries them; including the names in
    // the schema is what lets the creation records encode them.
    let mut specialized = SPECIALIZED_PROPERTY_NAMES.to_vec();
    specialized.extend_from_slice(&["SmoothGrid", "PhysicsGrid", "MaterialColors"]);
    let schema = JoinSchema::from_reflection_with_specialized(database, &classes, &specialized)?;
    with_remote_events(schema)
}

/// The claimed player id for a client index; it is also the replicated
/// `Player.UserId`.
fn player_id_of(index: usize) -> i64 {
    i64::try_from(index).unwrap_or(i64::MAX).saturating_add(1)
}

/// Seeds the documented `Player` defaults the reflection database does not
/// carry.
///
/// The camera zoom bounds, the device mode choices and mouse lock are readable
/// by the default player scripts before any place script runs. The official
/// client reports `0.5`/`400` for the zoom bounds, `UserChoice` for every
/// device mode and mouse lock enabled.
fn seed_player_defaults(player: &Instance) -> Result<(), SessionError> {
    player.load_property("CameraMinZoomDistance", Variant::Float32(0.5))?;
    player.load_property("CameraMaxZoomDistance", Variant::Float32(400.0))?;
    player.load_property("DevEnableMouseLock", Variant::Bool(true))?;
    for property in [
        "DevComputerCameraMode",
        "DevTouchCameraMode",
        "DevComputerMovementMode",
        "DevTouchMovementMode",
    ] {
        player.load_property(property, Variant::Enum(rbx_variant::EnumValue(0)))?;
    }
    Ok(())
}

/// Creates one player on the server and parents it to `Players`.
///
/// `claimed_user_id` names the public Roblox user behind the first player when
/// the host nominated one (`--user-id`); every other in-process player is a
/// local stand-in with a synthetic id.
fn create_player(
    dom: &Dom,
    players: &Instance,
    index: usize,
    claimed_user_id: Option<i64>,
) -> Result<Instance, SessionError> {
    let player = dom.create_for_load("Player")?;
    let name = format!("Player{}", index + 1);
    player.load_property("Name", Variant::String(name.clone()))?;
    player.load_property("DisplayName", Variant::String(name))?;
    let user_id = if index == 0 {
        claimed_user_id
            .filter(|id| *id > 0)
            .unwrap_or(player_id_of(index))
    } else {
        player_id_of(index)
    };
    player.load_property("UserId", Variant::Int64(user_id))?;
    player.load_property("Neutral", Variant::Bool(true))?;
    player.load_property(
        "TeamColor",
        Variant::BrickColor(BrickColor::from_name("White").unwrap_or(BrickColor::DEFAULT)),
    )?;
    seed_player_defaults(&player)?;
    player.set_parent(Some(players))?;
    super::gui::copy_starter_gui(dom, &player)?;
    Ok(player)
}

/// Builds the `0x81` globals: the peer id and every replicated service root.
fn build_globals(
    dom: &Dom,
    schema: &JoinSchema,
    identity: &RefCell<ServerIdentity>,
) -> Result<Globals, SessionError> {
    let mut services = Vec::new();
    for child in dom.root().children() {
        let class = child.class_name();
        if skip_class(class) {
            continue;
        }
        let Some(referent) = identity.borrow_mut().referent_for(child.referent()) else {
            continue;
        };
        let Some(class_id) = schema.class_id(class) else {
            continue;
        };
        services.push(ServiceEntry {
            referent,
            class_id,
            watch_changes: true,
            watch_children: true,
        });
    }
    Ok(Globals {
        peer_id: SERVER_PEER,
        services,
        ..Globals::default()
    })
}

/// Opens one server socket and one client socket and drives the handshake.
fn connect_peer(
    schema: &[u8],
    globals: &Globals,
    player_id: i64,
    index: usize,
    now_ms: &mut u64,
) -> Result<(ServerSession, ClientSession), SessionError> {
    let server_transport = UdpTransport::bind((Ipv4Addr::LOCALHOST, 0))?;
    let server_address = server_transport.local_address()?;
    let verifier: Box<dyn TicketVerifier> = Box::new(|request: &TicketRequest<'_>| {
        TicketVerdict::Accepted(VerifiedIdentity {
            player_id: request.player_id,
        })
    });
    let mut server = ServerSession::new(
        Box::new(server_transport),
        0x0FED_CBA9_8765_4321 ^ index as u64,
        ServerConfig {
            schema: schema.to_vec(),
            globals: globals.clone(),
            marker: 1,
            protocol_version: PROTOCOL_VERSION,
            join_timeout_ms: JOIN_TIMEOUT_MS,
            ..ServerConfig::default()
        },
        verifier,
    );
    let client_transport = UdpTransport::bind((Ipv4Addr::LOCALHOST, 0))?;
    let session_id = format!("rustblox-session-{}", index + 1).into_bytes();
    let mut client = ClientSession::new(
        Box::new(client_transport),
        server_address,
        0x0123_4567_89AB_CDEF ^ (index as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15),
        ClientConfig {
            ticket: format!("rustblox-ticket-{}", index + 1).into_bytes(),
            player_id,
            protocol_version: PROTOCOL_VERSION,
            platform: b"rustblox".to_vec(),
            product_name: b"rustblox".to_vec(),
            session_id,
            client_info: ClientInfo::new(b"{}"),
            place_nonce: Some(PlaceNonce { value: 1 }),
            spawn_name: Some(Vec::new()),
            early_data: None,
            challenge_answer: None,
            join_timeout_ms: JOIN_TIMEOUT_MS,
            ..ClientConfig::default()
        },
    );
    drive_until(&mut server, &mut client, now_ms, |server, client| {
        server.is_joined() && client.is_joined()
    })?;
    if server.identity().map(|identity| identity.player_id) != Some(player_id) {
        return Err(SessionError::Protocol(
            "the server accepted a different player identity".to_owned(),
        ));
    }
    Ok((server, client))
}

/// Drives both sessions until `done` holds or the join budget runs out.
fn drive_until(
    server: &mut ServerSession,
    client: &mut ClientSession,
    now_ms: &mut u64,
    mut done: impl FnMut(&ServerSession, &ClientSession) -> bool,
) -> Result<(), SessionError> {
    for _ in 0..JOIN_POLL_LIMIT {
        *now_ms = now_ms.saturating_add(1);
        let now = *now_ms;
        let client_events = client.poll(now)?;
        for event in client_events {
            if let ClientEvent::Rejected {
                rejection,
                kick_message,
            } = event
            {
                return Err(SessionError::Protocol(format!(
                    "the server rejected the join ({rejection:?}): {}",
                    kick_text(kick_message)
                )));
            }
        }
        let server_events = server.poll(now)?;
        for event in server_events {
            if let ServerEvent::Rejected { rejection, .. } = event {
                return Err(SessionError::Protocol(format!(
                    "the join was rejected ({rejection:?})"
                )));
            }
        }
        if done(server, client) {
            return Ok(());
        }
    }
    Err(SessionError::ClientNotLoaded)
}

/// Renders a kick string without control characters.
fn kick_text(message: Option<String>) -> String {
    let Some(message) = message else {
        return String::new();
    };
    let mut out = String::with_capacity(message.len().min(512));
    for character in message.chars().take(512) {
        out.push(if character.is_control() {
            '?'
        } else {
            character
        });
    }
    out
}

/// Copies every application payload the session does not interpret itself.
#[derive(Debug, Clone)]
enum Incoming {
    /// One `0x0B` join-data body.
    JoinData(Vec<u8>),
    /// A self-delimited chain item.
    Item { id: u8, body: Vec<u8> },
    /// An id whose body length needs the application schema.
    Remainder { id: u8, rest: Vec<u8> },
    /// A decompressed `0x83/0x16` batch.
    Compressed(Vec<u8>),
    /// A top-level application message.
    Message { id: u8, body: Vec<u8> },
}

impl Incoming {
    fn from_application(message: ApplicationMessage<'_>) -> Option<Self> {
        Some(match message {
            ApplicationMessage::ChainItem { id, body } => {
                if id == ID_REPLIC_JOIN_DATA {
                    Self::JoinData(body.to_vec())
                } else {
                    Self::Item {
                        id,
                        body: body.to_vec(),
                    }
                }
            }
            ApplicationMessage::ChainRemainder { id, rest } => Self::Remainder {
                id,
                rest: rest.to_vec(),
            },
            ApplicationMessage::CompressedBatch { bytes } => Self::Compressed(bytes.to_vec()),
            ApplicationMessage::Message { id, body } => Self::Message {
                id,
                body: body.to_vec(),
            },
            ApplicationMessage::Schema { .. } => return None,
        })
    }
}

/// A session that accepts an opaque application handler.
trait HandlerTarget {
    fn install_handler(&mut self, handler: Box<dyn rbx_net::roblox::ApplicationHandler>);
}

impl HandlerTarget for ClientSession {
    fn install_handler(&mut self, handler: Box<dyn rbx_net::roblox::ApplicationHandler>) {
        self.set_application_handler(handler);
    }
}

impl HandlerTarget for ServerSession {
    fn install_handler(&mut self, handler: Box<dyn rbx_net::roblox::ApplicationHandler>) {
        self.set_application_handler(handler);
    }
}

/// Installs the payload-copying application handler on a session.
fn install_application_handler(
    session: &mut impl HandlerTarget,
    payloads: &Rc<RefCell<Vec<Incoming>>>,
    join_count: &Rc<Cell<usize>>,
) {
    let queue = Rc::clone(payloads);
    let joins = Rc::clone(join_count);
    session.install_handler(Box::new(move |message: ApplicationMessage<'_>| {
        let Some(incoming) = Incoming::from_application(message) else {
            return;
        };
        if matches!(incoming, Incoming::JoinData(_)) {
            joins.set(joins.get().saturating_add(1));
        }
        queue.borrow_mut().push(incoming);
    }));
}

/// Removes the initial `0x0B` bodies from a payload queue and decodes them.
fn decode_snapshot(
    queue: &Rc<RefCell<Vec<Incoming>>>,
    schema: &JoinSchema,
) -> Result<JoinData, SessionError> {
    let mut bodies = Vec::new();
    {
        let mut queue = queue.borrow_mut();
        let mut rest = Vec::with_capacity(queue.len());
        for message in queue.drain(..) {
            match message {
                Incoming::JoinData(body) => bodies.push(body),
                other => rest.push(other),
            }
        }
        *queue = rest;
    }
    if bodies.is_empty() {
        return Err(SessionError::ClientNotLoaded);
    }
    JoinData::decode_many(schema, &bodies, &NetValueLimits::DEFAULT).map_err(Into::into)
}

/// Materialises a fresh client tree from the snapshot.
fn build_replica(snapshot: &JoinData) -> Result<Replica, SessionError> {
    let tree = snapshot.to_tree()?;
    let dom = Dom::new(PlaceClasses::default());
    let report = rbx_formats::dom::tree_to_dom(&tree, &dom, Some(&dom.root()));
    if let Some(skip) = report.skipped.first() {
        return Err(SessionError::Replica(format!(
            "the join snapshot could not be imported: {skip:?}"
        )));
    }
    Ok(Replica {
        dom,
        tree,
        imported: report.imported,
    })
}

/// Pairs each snapshot referent with the live reference the import allocated.
///
/// `tree_to_dom` visits the tree breadth-first and records every imported
/// instance in that order, so the two lists line up when nothing was skipped.
fn snapshot_bindings(
    tree: &rbx_formats::Tree,
    imported: &[Instance],
) -> Result<Vec<(Referent, Ref)>, SessionError> {
    let mut order = Vec::with_capacity(tree.items.len());
    let mut queue: std::collections::VecDeque<Ref> = tree.roots.iter().copied().collect();
    let mut seen = HashSet::new();
    while let Some(referent) = queue.pop_front() {
        if !seen.insert(referent) {
            continue;
        }
        let Some(item) = tree.items.get(&referent) else {
            continue;
        };
        order.push(referent);
        for child in &item.children {
            queue.push_back(*child);
        }
    }
    if order.len() != imported.len() {
        return Err(SessionError::Replica(format!(
            "the join snapshot bound {} of {} instances",
            imported.len(),
            order.len()
        )));
    }
    let mut bindings = Vec::with_capacity(order.len());
    for (referent, instance) in order.into_iter().zip(imported) {
        let instance_id = u32::try_from(referent.get())
            .map_err(|_| SessionError::Replica("a snapshot referent overflowed".to_owned()))?;
        bindings.push((
            Referent {
                peer: SERVER_PEER,
                instance: instance_id,
            },
            instance.referent(),
        ));
    }
    Ok(bindings)
}

/// Applies join properties that the file importer refuses because they are
/// engine-assigned rather than serialized.
///
/// `Player.UserId` is the important case: the join record carries it, but its
/// reflection `can_load` flag describes place files and is false, so the
/// generic importer would leave the player at the default `0`. Only scalar
/// values are applied; instance references were already resolved by the
/// importer.
fn apply_join_assigned_properties(
    tree: &rbx_formats::Tree,
    bindings: &[(Referent, Ref)],
    dom: &Dom,
) {
    let database = rbx_reflection::database();
    let by_referent: HashMap<u32, Ref> = bindings
        .iter()
        .map(|(referent, reference)| (referent.instance, *reference))
        .collect();
    for (reference, item) in &tree.items {
        let Some(instance_id) = u32::try_from(reference.get()).ok() else {
            continue;
        };
        let Some(live) = by_referent.get(&instance_id).copied() else {
            continue;
        };
        let Some(instance) = dom.instance(live) else {
            continue;
        };
        for (name, value) in &item.properties {
            let Some(descriptor) = database.property(&item.class, name) else {
                continue;
            };
            if descriptor.can_load || matches!(value, Variant::Ref(_)) {
                continue;
            }
            let result = instance.load_property(name, value.clone());
            if std::env::var_os("RUSTBLOX_DEBUG_JOIN").is_some()
                && matches!(item.class.as_str(), "TextSource" | "Player")
            {
                eprintln!(
                    "[join-apply] {} {name} = {value:?} -> {result:?}",
                    item.class
                );
            }
        }
    }
}

/// Finds the client's own `Player` replica by `UserId`, then by name.
fn find_local_player(dom: &Dom, player_id: i64) -> Option<Instance> {
    let root = dom.root();
    let players = root
        .get_service("Players")
        .ok()
        .flatten()
        .or_else(|| root.find_first_child_of_class("Players"))?;
    let candidates: Vec<Instance> = players
        .children()
        .into_iter()
        .filter(|child| child.is_a("Player"))
        .collect();
    candidates
        .iter()
        .find(|player| user_id(player) == Some(player_id))
        .cloned()
        .or_else(|| {
            let name = format!("Player{}", player_id);
            candidates
                .iter()
                .find(|player| player.name() == name)
                .cloned()
        })
}

fn user_id(player: &Instance) -> Option<i64> {
    match player.get_property("UserId") {
        Some(Variant::Int64(value)) => Some(value),
        Some(Variant::Int32(value)) => Some(i64::from(value)),
        Some(Variant::Float64(value)) if value.is_finite() => Some(value as i64),
        _ => None,
    }
}

/// Copies `StarterPlayer.StarterPlayerScripts` into a client's `PlayerScripts`.
fn copy_starter_player_scripts(
    server_dom: &Dom,
    client_dom: &Dom,
    player: Option<&Instance>,
) -> Result<(), SessionError> {
    let Some(player) = player else {
        return Ok(());
    };
    let Some(starter_player) = server_dom.root().find_service("StarterPlayer")? else {
        return Ok(());
    };
    let Some(container) = starter_player.find_first_child_of_class("StarterPlayerScripts") else {
        return Ok(());
    };
    let player_scripts = match player.find_first_child_of_class("PlayerScripts") {
        Some(existing) => existing,
        None => {
            let created = client_dom.create_for_load("PlayerScripts")?;
            created.set_parent(Some(player))?;
            created
        }
    };
    for child in container.children() {
        let tree = rbx_formats::dom::dom_to_tree(std::iter::once(&child))?;
        rbx_formats::dom::tree_to_dom(&tree, client_dom, Some(&player_scripts));
    }
    Ok(())
}

/// Whether an instance class never crosses the client boundary.
fn skip_class(class: &str) -> bool {
    if matches!(class, "StarterPlayer" | "StarterPack" | "StarterGui") {
        return true;
    }
    rbx_reflection::database()
        .class(class)
        .is_some_and(|descriptor| descriptor.has_tag(rbx_reflection::ClassTag::NotReplicated))
}

/// The parent-first preorder set of instances one client may know.
fn scope_for(dom: &Dom, owner_player: Ref) -> Vec<Ref> {
    let root = dom.root();
    let mut roots = root.children();
    // The initial snapshot places ReplicatedFirst before the rest of the
    // data model. The sort is stable, so other services keep their order.
    roots.sort_by_key(|child| child.class_name() != "ReplicatedFirst");
    let mut stack: Vec<Ref> = roots.iter().rev().map(Instance::referent).collect();
    let mut scope = Vec::new();
    while let Some(referent) = stack.pop() {
        let Some(instance) = dom.instance(referent) else {
            continue;
        };
        let class = instance.class_name();
        if skip_class(class) {
            continue;
        }
        if matches!(class, "PlayerGui" | "Backpack") {
            let Some(parent) = instance.parent() else {
                continue;
            };
            if !parent.is_a("Player") || parent.referent() != owner_player {
                continue;
            }
        }
        scope.push(referent);
        for child in instance.children().into_iter().rev() {
            stack.push(child.referent());
        }
    }
    scope
}

/// Builds the initial snapshot for one client scope.
fn build_join_data(
    dom: &Dom,
    scope: &[Ref],
    identity: &RefCell<ServerIdentity>,
) -> Result<JoinData, SessionError> {
    let scope_set: HashSet<Ref> = scope.iter().copied().collect();
    let mut instances = Vec::with_capacity(scope.len());
    for referent in scope {
        let Some(record) = build_record(dom, identity, *referent, None, &scope_set) else {
            continue;
        };
        instances.push(record);
    }
    Ok(JoinData {
        peer_id: SERVER_PEER,
        instances,
    })
}

/// Builds one creation record, or one partial state record when `names` is
/// given.
fn build_record(
    dom: &Dom,
    identity: &RefCell<ServerIdentity>,
    reference: Ref,
    names: Option<&BTreeSet<String>>,
    scope: &HashSet<Ref>,
) -> Option<JoinInstance> {
    let instance = dom.instance(reference)?;
    let class = instance.class_name();
    let referent = identity.borrow_mut().referent_for(reference)?;
    let parent = instance
        .parent()
        .filter(|parent| parent.referent() != dom.root().referent());
    let parent_referent = match parent {
        Some(parent) => identity.borrow_mut().referent_for(parent.referent())?,
        None => Referent::NULL,
    };
    let source = instance.properties();
    let mut properties = BTreeMap::new();
    match names {
        None => {
            for (name, value) in &source {
                if let Some(value) = sendable_value(class, name, value, scope) {
                    properties.insert(name.clone(), value);
                }
            }
        }
        Some(names) => {
            for name in names {
                let Some(value) = source.get(name) else {
                    continue;
                };
                if let Some(value) = sendable_value(class, name, value, scope) {
                    properties.insert(name.clone(), value);
                }
            }
        }
    }
    // Terrain's serialized voxel channels are `NotReplicated` properties and
    // travel on a specialised terrain channel in the live client. The
    // in-process session has no such channel yet, so the join snapshot carries
    // the blobs directly; the import path then installs the same terrain the
    // server booted with.
    if class == "Terrain" {
        for name in ["SmoothGrid", "PhysicsGrid", "MaterialColors"] {
            let Some(value) = source.get(name) else {
                continue;
            };
            if matches!(value, Variant::BinaryString(_))
                && wire_type_for_variant(value.ty()).is_some()
            {
                properties.insert(name.to_owned(), value.clone());
            }
        }
    }
    Some(JoinInstance {
        referent,
        class: class.to_owned(),
        delete_on_disconnect: false,
        properties,
        parent: parent_referent,
    })
}

/// Filters one live property to the ordinary replicated surface.
fn sendable_value(
    class: &str,
    name: &str,
    value: &Variant,
    scope: &HashSet<Ref>,
) -> Option<Variant> {
    if matches!(
        name,
        "Parent" | "ClassName" | "Tags" | "AttributesSerialize" | "AttributesReplicate"
    ) {
        return None;
    }
    let descriptor = rbx_reflection::database().property(class, name)?;
    // `NotReplicated` properties travel on the specialised channels instead
    // (visual `0x03`, physics `0x85`); a creation or state record must not
    // carry one (application spec section 7.2).
    if descriptor.has_tag(rbx_reflection::PropertyTag::NotReplicated) {
        return None;
    }
    // Internal blob properties (`ModelMeshData`, `SlimHash`, `Materials`)
    // carry a `SharedString` that is not script-visible. The join-data
    // encoder expects one deferred resolution per digest while these defaults
    // are identical empty strings, so the snapshot would resolve the same
    // digest twice. They are not part of the replicated surface.
    if matches!(value, Variant::SharedString(_)) {
        return None;
    }
    let value = match value {
        Variant::Ref(Some(target)) if !scope.contains(target) => Variant::Ref(None),
        other => other.clone(),
    };
    wire_type_for_variant(value.ty())?;
    Some(value)
}

// -- Server side -----------------------------------------------------------

/// The server's bidirectional referent map.
struct ServerIdentity {
    forward: HashMap<Ref, Referent>,
    reverse: HashMap<Referent, Ref>,
}

impl ServerIdentity {
    fn new() -> Self {
        let mut identity = Self {
            forward: HashMap::new(),
            reverse: HashMap::new(),
        };
        identity.forward.insert(intent_reference(), INTENT_REFERENT);
        identity.reverse.insert(INTENT_REFERENT, intent_reference());
        identity.forward.insert(chat_reference(), CHAT_REFERENT);
        identity.reverse.insert(CHAT_REFERENT, chat_reference());
        identity
    }

    /// Assigns or reads the wire referent of one live instance.
    ///
    /// The instance id is the live reference's low word, so `Variant::Ref`
    /// values inside a record name the same referent as that record.
    fn referent_for(&mut self, reference: Ref) -> Option<Referent> {
        if let Some(referent) = self.forward.get(&reference) {
            return Some(*referent);
        }
        let instance = u32::try_from(reference.get()).ok()?;
        if instance == u32::MAX {
            return None;
        }
        let referent = Referent {
            peer: SERVER_PEER,
            instance,
        };
        self.forward.insert(reference, referent);
        self.reverse.insert(referent, reference);
        Some(referent)
    }

    fn retire(&mut self, reference: Ref) {
        if let Some(referent) = self.forward.remove(&reference) {
            self.reverse.remove(&referent);
        }
    }
}

#[derive(Clone)]
struct ServerInstances(Rc<RefCell<ServerIdentity>>);

impl ServerInstances {
    fn new(identity: Rc<RefCell<ServerIdentity>>) -> Self {
        Self(identity)
    }
}

impl RemoteInstances for ServerInstances {
    fn resolve(&self, referent: Referent) -> Option<Ref> {
        self.0.borrow().reverse.get(&referent).copied()
    }

    fn referent_for(&self, reference: Ref) -> Option<Referent> {
        self.0.borrow_mut().referent_for(reference)
    }
}

struct PeerReplication {
    session: Option<ServerSession>,
    player: Ref,
    payloads: Rc<RefCell<Vec<Incoming>>>,
    known: HashSet<Ref>,
    /// Whether the initial join snapshot has been sent. Until then the peer
    /// receives no creation records: the snapshot is authoritative.
    ready: bool,
    visual: VisualQueue,
    reported: bool,
    removing: bool,
    last_intent: u32,
}

struct ServerNetwork {
    schema: Rc<JoinSchema>,
    dom: Rc<Dom>,
    characters: Rc<RefCell<CharacterSystem>>,
    identity: Rc<RefCell<ServerIdentity>>,
    peers: Vec<PeerReplication>,
    events: Vec<NetworkEvent>,
    changed: BTreeMap<Ref, BTreeSet<String>>,
    moved: HashSet<Ref>,
    destroyed: Vec<Ref>,
    scope_dirty: bool,
    pending_removals: Vec<Ref>,
    queued_removals: HashSet<Ref>,
    outbound_wire: HashMap<(usize, WireCall), RemoteCall>,
    inbound: HashMap<RemoteCall, (usize, WireCall)>,
    next_token: u64,
    now_ms: u64,
}

impl fmt::Debug for ServerNetwork {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ServerNetwork")
            .field("peers", &self.peers.len())
            .field("events", &self.events.len())
            .field("changes", &self.changed.len())
            .finish_non_exhaustive()
    }
}

impl ServerNetwork {
    fn tick(&mut self) -> u64 {
        self.now_ms = self.now_ms.saturating_add(1);
        self.now_ms
    }

    fn allocate_token(&mut self) -> RemoteCall {
        let token = RemoteCall::new(self.next_token);
        self.next_token = self.next_token.saturating_add(1);
        token
    }

    /// Queues `Players.PlayerRemoving` and the deferred destroy for one peer.
    fn queue_removal(&mut self, index: usize) {
        // The session reports local closes here.
        self.queue_removal_with_reason(index, 0);
    }

    /// Queues a removal whose `PlayerRemoving` carries `reason`.
    fn queue_removal_with_reason(&mut self, index: usize, reason: u32) {
        if index >= self.peers.len() || self.peers[index].removing {
            return;
        }
        self.peers[index].removing = true;
        let player = self.peers[index].player;
        if self.peers[index].reported {
            self.events
                .push(NetworkEvent::PlayerRemoving { player, reason });
        }
        if self.queued_removals.insert(player) {
            self.pending_removals.push(player);
        }
    }

    /// Sends the initial specialised visual state of every known part.
    fn send_initial_visuals(&mut self, index: usize) -> Result<(), SessionError> {
        let Some(peer) = self.peers.get(index) else {
            return Ok(());
        };
        if peer
            .session
            .as_ref()
            .is_none_or(|session| !session.is_joined())
        {
            return Ok(());
        }
        let known: Vec<Ref> = peer.known.iter().copied().collect();
        let mut updates = Vec::new();
        for reference in known {
            push_initial_visuals(&self.dom, &self.identity, reference, &mut updates);
        }
        if updates.is_empty() {
            return Ok(());
        }
        let now = self.tick();
        let schema = Rc::clone(&self.schema);
        let peer = &mut self.peers[index];
        let Some(session) = peer.session.as_mut() else {
            return Ok(());
        };
        for (class, update) in updates {
            peer.visual.push(class, update);
        }
        session
            .send_visual_queue(now, &schema, &peer.visual, &NetValueLimits::DEFAULT)
            .map_err(|error| SessionError::Protocol(error.to_string()))?;
        peer.visual.clear();
        Ok(())
    }

    /// Drains the server tree's occurrence queue into the change set.
    fn observe_dom(&mut self) {
        let events = self.dom.drain_events();
        let mut scope_dirty = false;
        for event in &events {
            let SignalTarget::Instance { referent, .. } = event.signal().target() else {
                continue;
            };
            let reference = *referent;
            match event.signal().kind() {
                SignalKind::PropertyChanged(name) => {
                    self.note_property(reference, name, &mut scope_dirty);
                }
                SignalKind::Changed => {
                    if let EventArgs::Changed(name) = event.args() {
                        self.note_property(reference, name, &mut scope_dirty);
                    }
                }
                SignalKind::ChildAdded
                | SignalKind::ChildRemoved
                | SignalKind::DescendantAdded
                | SignalKind::DescendantRemoving
                | SignalKind::AncestryChanged
                | SignalKind::ServiceAdded
                | SignalKind::Destroying => {
                    scope_dirty = true;
                    if matches!(event.signal().kind(), SignalKind::Destroying) {
                        self.destroyed.push(reference);
                    }
                }
                _ => {}
            }
        }
        if scope_dirty {
            self.scope_dirty = true;
        }
    }

    fn note_property(&mut self, reference: Ref, name: &str, scope_dirty: &mut bool) {
        if name == "Parent" {
            self.moved.insert(reference);
            *scope_dirty = true;
            return;
        }
        self.changed
            .entry(reference)
            .or_default()
            .insert(name.to_owned());
    }

    /// Sends one peer's deletes, creation/state records and visuals.
    fn send_peer(&mut self, index: usize, now: u64) -> Result<(), NetworkError> {
        if self.peers.get(index).is_none() {
            return Ok(());
        }
        if !self.peers[index].ready {
            return Ok(());
        }
        let joined = self.peers[index]
            .session
            .as_ref()
            .is_some_and(|session| session.is_joined());
        if !joined {
            return Ok(());
        }
        let peer_known: HashSet<Ref> = self.peers[index].known.clone();
        let desired = if self.scope_dirty {
            Some(scope_for(&self.dom, self.peers[index].player))
        } else {
            None
        };
        let created_set: HashSet<Ref> = desired
            .as_ref()
            .map(|desired| {
                desired
                    .iter()
                    .filter(|reference| !peer_known.contains(reference))
                    .copied()
                    .collect()
            })
            .unwrap_or_default();
        let destroyed = self.destroyed.clone();
        let mut scope = peer_known.clone();
        if let Some(desired) = &desired {
            scope.extend(desired.iter().copied());
        }
        for reference in &destroyed {
            scope.remove(reference);
        }

        let mut deletes = Vec::new();
        for reference in &destroyed {
            let referent = self.identity.borrow().forward.get(reference).copied();
            let Some(referent) = referent else {
                continue;
            };
            let mut writer = Writer::new();
            referent.encode(&mut writer);
            deletes.push(writer.into_inner());
        }

        let mut records = Vec::new();
        if let Some(desired) = &desired {
            for reference in desired {
                if peer_known.contains(reference) {
                    continue;
                }
                if let Some(record) =
                    build_record(&self.dom, &self.identity, *reference, None, &scope)
                {
                    records.push(record);
                }
            }
        }
        for (reference, names) in &self.changed {
            if !peer_known.contains(reference) || created_set.contains(reference) {
                continue;
            }
            if let Some(record) =
                build_record(&self.dom, &self.identity, *reference, Some(names), &scope)
            {
                let interesting = !record.properties.is_empty() || self.moved.contains(reference);
                if interesting {
                    records.push(record);
                }
            }
        }
        for reference in &self.moved {
            if !peer_known.contains(reference)
                || created_set.contains(reference)
                || self.changed.contains_key(reference)
            {
                continue;
            }
            let empty = BTreeSet::new();
            if let Some(record) =
                build_record(&self.dom, &self.identity, *reference, Some(&empty), &scope)
            {
                records.push(record);
            }
        }

        let mut visual_updates = Vec::new();
        for reference in &created_set {
            push_initial_visuals(&self.dom, &self.identity, *reference, &mut visual_updates);
        }
        for (reference, names) in &self.changed {
            if !peer_known.contains(reference) || created_set.contains(reference) {
                continue;
            }
            push_changed_visuals(
                &self.dom,
                &self.identity,
                *reference,
                names,
                &mut visual_updates,
            );
        }

        let schema = Rc::clone(&self.schema);
        let peer = &mut self.peers[index];
        let Some(session) = peer.session.as_mut() else {
            return Ok(());
        };
        if !deletes.is_empty() {
            let items: Vec<(u8, &[u8])> =
                deletes.iter().map(|body| (0x01, body.as_slice())).collect();
            session
                .send_chain(now, &items)
                .map_err(|error| NetworkError::Rejected(error.to_string()))?;
        }
        if !records.is_empty() {
            let data = JoinData {
                peer_id: SERVER_PEER,
                instances: records,
            };
            let batches = data
                .encode_batches(&schema, &NetValueLimits::DEFAULT, JOIN_BATCH_BYTES)
                .map_err(|error| NetworkError::Rejected(error.to_string()))?;
            for batch in &batches {
                session
                    .send_chain(now, &[(ID_REPLIC_JOIN_DATA, batch.as_slice())])
                    .map_err(|error| NetworkError::Rejected(error.to_string()))?;
            }
        }
        for (class, update) in visual_updates {
            peer.visual.push(class, update);
        }
        if !peer.visual.is_empty() {
            session
                .send_visual_queue(now, &schema, &peer.visual, &NetValueLimits::DEFAULT)
                .map_err(|error| NetworkError::Rejected(error.to_string()))?;
            peer.visual.clear();
        }
        if let Some(desired) = desired {
            for reference in desired {
                peer.known.insert(reference);
            }
        }
        for reference in &destroyed {
            peer.known.remove(reference);
        }
        Ok(())
    }

    /// Applies one validated character intent from `index`.
    fn apply_intent(&mut self, index: usize, args: &WireArgs) {
        if args.values.len() != 7 {
            return;
        }
        let Some(sequence) = remote_number(&args.values[0]) else {
            return;
        };
        let sequence = sequence as u32;
        if sequence <= self.peers[index].last_intent {
            return;
        }
        let movement = clamp_intent_movement(
            remote_number(&args.values[1]).unwrap_or(0.0),
            remote_number(&args.values[2]).unwrap_or(0.0),
            remote_number(&args.values[3]).unwrap_or(0.0),
        );
        let jump = remote_bool(&args.values[4]).unwrap_or(false);
        let camera_relative = remote_bool(&args.values[5]).unwrap_or(false);
        let yaw = if camera_relative {
            remote_number(&args.values[6]).and_then(|yaw| {
                if yaw.is_finite() {
                    Some(normalize_angle(yaw as f32))
                } else {
                    None
                }
            })
        } else {
            None
        };
        let Some(player) = self.dom.instance(self.peers[index].player) else {
            return;
        };
        let Some(Variant::Ref(Some(character))) = player.get_property("Character") else {
            return;
        };
        let Some(character) = self.dom.instance(character) else {
            return;
        };
        let Some(humanoid) = character.find_first_child_of_class("Humanoid") else {
            return;
        };
        self.peers[index].last_intent = sequence;
        self.characters.borrow_mut().apply_network_intent(
            humanoid.referent(),
            movement,
            jump,
            camera_relative,
            yaw,
        );
    }

    /// Applies one client `0x85` upload to the sender's own character.
    fn apply_physics_upload(&mut self, index: usize, body: &[u8]) {
        let mut message = Vec::with_capacity(1 + body.len());
        message.push(0x85);
        message.extend_from_slice(body);
        let Ok(decoded) = PhysicsMessage::decode(
            &message,
            PhysicsDirection::ClientToServer,
            &PhysicsLimits::default(),
        ) else {
            return;
        };
        let PhysicsPacket::Client(bodies) = decoded.packet else {
            return;
        };
        let Some(player) = self.dom.instance(self.peers[index].player) else {
            return;
        };
        let Some(Variant::Ref(Some(character))) = player.get_property("Character") else {
            return;
        };
        let Some(character) = self.dom.instance(character) else {
            return;
        };
        let identity = self.identity.borrow();
        let allowed: HashSet<Referent> = std::iter::once(character.referent())
            .chain(
                character
                    .descendants()
                    .into_iter()
                    .map(|child| child.referent()),
            )
            .filter_map(|reference| identity.forward.get(&reference).copied())
            .collect();
        drop(identity);
        for body in bodies {
            if !allowed.contains(&body.referent) {
                continue;
            }
            let Some(reference) = self.identity.borrow().reverse.get(&body.referent).copied()
            else {
                continue;
            };
            let Some(instance) = self.dom.instance(reference) else {
                continue;
            };
            let _ = instance.load_property("CFrame", Variant::CFrame(body.frame.cframe));
            let _ = instance.load_property(
                "AssemblyLinearVelocity",
                Variant::Vector3(body.frame.linear_velocity),
            );
            let _ = instance.load_property(
                "AssemblyAngularVelocity",
                Variant::Vector3(body.frame.angular_velocity),
            );
        }
    }

    fn handle_delivery(
        &mut self,
        index: usize,
        delivery: RemoteDelivery,
    ) -> Result<(), NetworkError> {
        match delivery {
            RemoteDelivery::Event { remote, args, .. } => {
                if remote == intent_reference() {
                    self.apply_intent(index, &args);
                    return Ok(());
                }
                if remote == chat_reference() {
                    if let Some(message) = chat_from_args(&args) {
                        let sender = self.peers[index].player;
                        self.events.push(NetworkEvent::ChatSend {
                            channel: message.channel,
                            sender,
                            message,
                        });
                    }
                    return Ok(());
                }
                let player = self.peers[index].player;
                let args = wire_args_to_script(&args)?;
                self.events.push(NetworkEvent::RemoteEvent {
                    remote,
                    sender: Some(player),
                    args,
                });
            }
            RemoteDelivery::Invocation {
                call, remote, args, ..
            } => {
                let player = self.peers[index].player;
                let token = self.allocate_token();
                self.inbound.insert(token, (index, call));
                let args = wire_args_to_script(&args)?;
                self.events.push(NetworkEvent::RemoteInvocation {
                    call: token,
                    remote,
                    sender: Some(player),
                    args,
                });
            }
            RemoteDelivery::Result { call, result } => {
                let Some(token) = self.outbound_wire.remove(&(index, call)) else {
                    return Ok(());
                };
                let result = match result {
                    Ok(args) => wire_args_to_script(&args).map_err(|error| error.to_string()),
                    Err(message) => Err(message),
                };
                self.events.push(NetworkEvent::RemoteResult {
                    call: token,
                    result,
                });
            }
            _ => {}
        }
        Ok(())
    }

    fn peer_for_player(&self, player: Ref) -> Option<usize> {
        self.peers.iter().position(|peer| {
            peer.player == player
                && peer
                    .session
                    .as_ref()
                    .is_some_and(|session| session.is_joined())
        })
    }

    fn remote_instance(&self, remote: Ref) -> Result<RemoteInstance, NetworkError> {
        let instance = self.dom.instance(remote).ok_or_else(|| {
            NetworkError::Rejected("the remote is not in the server tree".to_owned())
        })?;
        Ok(RemoteInstance::new(
            remote,
            remote_kind(instance.class_name())?,
        ))
    }

    fn disconnect_all(&mut self) {
        let now = self.tick();
        for index in 0..self.peers.len() {
            if let Some(session) = self.peers[index].session.as_mut()
                && !session.state().is_closed()
            {
                let _ = session.disconnect(now, Some(0));
            }
            self.queue_removal(index);
        }
    }
}

impl NetworkService for ServerNetwork {
    fn local_player(&self) -> Option<Ref> {
        None
    }

    fn kick_player(&mut self, player: Ref, _message: Option<&str>) -> bool {
        let Some(index) = self.peer_for_player(player) else {
            return false;
        };
        let now = self.tick();
        if let Some(session) = self.peers[index].session.as_mut()
            && !session.state().is_closed()
        {
            let _ = session.disconnect(now, Some(0));
        }
        // `Enum.PlayerExitReason.CreatorKick`.
        self.queue_removal_with_reason(index, 2);
        true
    }

    fn receive(&mut self) -> Result<(), NetworkError> {
        let now = self.tick();
        let mut first_error = None;
        for index in 0..self.peers.len() {
            let polled = {
                let Some(session) = self.peers[index].session.as_mut() else {
                    continue;
                };
                if session.state().is_closed() {
                    None
                } else {
                    Some(session.poll(now))
                }
            };
            if let Some(result) = polled {
                match result {
                    Ok(events) => {
                        for event in events {
                            match event {
                                ServerEvent::Rejected { .. } | ServerEvent::Disconnected(_) => {
                                    self.queue_removal(index);
                                }
                                _ => {}
                            }
                        }
                    }
                    Err(error) => {
                        if first_error.is_none() {
                            first_error =
                                Some(NetworkError::Rejected(format!("server session: {error}")));
                        }
                    }
                }
            }
            let joined = self.peers[index]
                .session
                .as_ref()
                .is_some_and(|session| session.is_joined());
            if joined && !self.peers[index].reported {
                self.peers[index].reported = true;
                self.events
                    .push(NetworkEvent::PlayerAdded(self.peers[index].player));
            }
            let payloads = std::mem::take(&mut *self.peers[index].payloads.borrow_mut());
            for payload in payloads {
                if let Incoming::Item { id: 0x85, body }
                | Incoming::Remainder {
                    id: 0x85,
                    rest: body,
                } = payload
                {
                    self.apply_physics_upload(index, &body);
                }
            }
            let deliveries = self.peers[index]
                .session
                .as_mut()
                .map(|session| session.remote_mut().take_events())
                .unwrap_or_default();
            for delivery in deliveries {
                if let Err(error) = self.handle_delivery(index, delivery)
                    && first_error.is_none()
                {
                    first_error = Some(error);
                }
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    fn take_events(&mut self) -> Vec<NetworkEvent> {
        std::mem::take(&mut self.events)
    }

    fn send(&mut self) -> Result<(), NetworkError> {
        let now = self.tick();
        // Departed players are destroyed after their `PlayerRemoving` handlers
        // have run, so the destroy and its signals happen at the send point.
        for player in std::mem::take(&mut self.pending_removals) {
            self.queued_removals.remove(&player);
            if let Some(instance) = self.dom.instance(player) {
                let _ = instance.destroy();
                self.scope_dirty = true;
            }
        }
        self.observe_dom();
        for index in 0..self.peers.len() {
            if let Some(session) = self.peers[index].session.as_mut()
                && session.is_joined()
            {
                let _ = session.send_remotes(now);
            }
        }
        let mut first_error = None;
        for index in 0..self.peers.len() {
            if let Err(error) = self.send_peer(index, now)
                && first_error.is_none()
            {
                first_error = Some(error);
            }
        }
        self.changed.clear();
        self.moved.clear();
        let destroyed = std::mem::take(&mut self.destroyed);
        {
            let mut identity = self.identity.borrow_mut();
            for reference in &destroyed {
                identity.retire(*reference);
            }
        }
        self.scope_dirty = false;
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    fn fire_server(
        &mut self,
        _remote: Ref,
        _args: RemoteArgs,
        _reliable: bool,
    ) -> Result<(), NetworkError> {
        Err(NetworkError::Rejected(
            "FireServer can only be called from the client".to_owned(),
        ))
    }

    fn fire_client(
        &mut self,
        player: Ref,
        remote: Ref,
        args: RemoteArgs,
        _reliable: bool,
    ) -> Result<(), NetworkError> {
        let Some(index) = self.peer_for_player(player) else {
            // The player has disconnected; the message is discarded.
            return Ok(());
        };
        let remote = self.remote_instance(remote)?;
        let args = script_args_to_wire(&args)?;
        let Some(session) = self.peers[index].session.as_mut() else {
            return Ok(());
        };
        session
            .remote_mut()
            .fire_client(player, remote, args)
            .map_err(remote_error)
    }

    fn fire_all_clients(
        &mut self,
        remote: Ref,
        args: RemoteArgs,
        _reliable: bool,
    ) -> Result<(), NetworkError> {
        let remote = self.remote_instance(remote)?;
        let args = script_args_to_wire(&args)?;
        for peer in &mut self.peers {
            let Some(session) = peer.session.as_mut() else {
                continue;
            };
            if !session.is_joined() {
                continue;
            }
            session
                .remote_mut()
                .fire_all_clients(remote, args.clone())
                .map_err(remote_error)?;
        }
        Ok(())
    }

    fn invoke_server(
        &mut self,
        _remote: Ref,
        _args: RemoteArgs,
    ) -> Result<RemoteCall, NetworkError> {
        Err(NetworkError::Rejected(
            "InvokeServer can only be called from the client".to_owned(),
        ))
    }

    fn invoke_client(
        &mut self,
        player: Ref,
        remote: Ref,
        args: RemoteArgs,
    ) -> Result<RemoteCall, NetworkError> {
        let Some(index) = self.peer_for_player(player) else {
            return Err(NetworkError::Rejected(
                "InvokeClient can only be called on a connected player".to_owned(),
            ));
        };
        let remote = self.remote_instance(remote)?;
        let args = script_args_to_wire(&args)?;
        let Some(session) = self.peers[index].session.as_mut() else {
            return Err(NetworkError::Rejected(
                "InvokeClient can only be called on a connected player".to_owned(),
            ));
        };
        let wire = session
            .remote_mut()
            .invoke_client(player, remote, args)
            .map_err(remote_error)?;
        let token = self.allocate_token();
        self.outbound_wire.insert((index, wire), token);
        Ok(token)
    }

    fn respond(
        &mut self,
        call: RemoteCall,
        result: Result<RemoteArgs, String>,
    ) -> Result<(), NetworkError> {
        let Some((index, wire)) = self.inbound.remove(&call) else {
            return Ok(());
        };
        let result = match result {
            Ok(args) => script_args_to_wire(&args).map_err(|error| error.to_string()),
            Err(message) => Err(message),
        };
        let Some(session) = self.peers[index].session.as_mut() else {
            return Ok(());
        };
        if !session.is_joined() {
            return Ok(());
        }
        session
            .remote_mut()
            .respond(wire, result)
            .map_err(remote_error)
    }

    fn deliver_chat(
        &mut self,
        recipient: Option<Ref>,
        message: ChatMessageData,
    ) -> Result<(), NetworkError> {
        let args = chat_args(&message);
        let indices: Vec<usize> = match recipient {
            Some(player) => self.peer_for_player(player).into_iter().collect(),
            None => (0..self.peers.len()).collect(),
        };
        for index in indices {
            let player = self.peers[index].player;
            let Some(session) = self.peers[index].session.as_mut() else {
                continue;
            };
            if !session.is_joined() {
                continue;
            }
            let _ = session.remote_mut().fire_client(
                player,
                RemoteInstance::new(chat_reference(), RemoteKind::Event),
                args.clone(),
            );
        }
        Ok(())
    }

    fn set_event_handler(&mut self, remote: Ref, connected: bool) -> Result<(), NetworkError> {
        let remote = self.remote_instance(remote)?;
        for peer in &mut self.peers {
            let Some(session) = peer.session.as_mut() else {
                continue;
            };
            if !session.is_joined() {
                continue;
            }
            session
                .remote_mut()
                .set_event_handler(remote, connected)
                .map_err(remote_error)?;
        }
        Ok(())
    }

    fn set_function_ready(&mut self, remote: Ref, ready: bool) -> Result<(), NetworkError> {
        let remote = self.remote_instance(remote)?;
        for peer in &mut self.peers {
            let Some(session) = peer.session.as_mut() else {
                continue;
            };
            if !session.is_joined() {
                continue;
            }
            session
                .remote_mut()
                .set_function_ready(remote, ready)
                .map_err(remote_error)?;
        }
        Ok(())
    }

    fn consumes_dom_events(&self) -> bool {
        true
    }
}

/// Pushes the initial visual state of one instance into `updates`.
fn push_initial_visuals(
    dom: &Dom,
    identity: &RefCell<ServerIdentity>,
    reference: Ref,
    updates: &mut Vec<(String, VisualUpdate)>,
) {
    let Some(instance) = dom.instance(reference) else {
        return;
    };
    let class = instance.class_name();
    let Some(referent) = identity.borrow_mut().referent_for(reference) else {
        return;
    };
    for property in VisualProperty::ALL {
        if !property.applies_to(class) {
            continue;
        }
        let Some(value) = instance.get_property(property.name()) else {
            continue;
        };
        updates.push((
            class.to_owned(),
            VisualUpdate::new(referent, property, value),
        ));
    }
}

/// Pushes the changed visual properties of one instance into `updates`.
fn push_changed_visuals(
    dom: &Dom,
    identity: &RefCell<ServerIdentity>,
    reference: Ref,
    names: &BTreeSet<String>,
    updates: &mut Vec<(String, VisualUpdate)>,
) {
    let Some(instance) = dom.instance(reference) else {
        return;
    };
    let class = instance.class_name();
    let Some(referent) = identity.borrow_mut().referent_for(reference) else {
        return;
    };
    for name in names {
        let Some(property) = VisualProperty::from_name(name) else {
            continue;
        };
        if !property.applies_to(class) {
            continue;
        }
        let Some(value) = instance.get_property(property.name()) else {
            continue;
        };
        updates.push((
            class.to_owned(),
            VisualUpdate::new(referent, property, value),
        ));
    }
}

// -- Client side -----------------------------------------------------------

/// The client's bidirectional referent map.
struct ClientIdentity {
    forward: HashMap<Referent, Ref>,
    reverse: HashMap<Ref, Referent>,
}

impl ClientIdentity {
    fn new(bindings: Vec<(Referent, Ref)>) -> Self {
        let mut identity = Self {
            forward: HashMap::with_capacity(bindings.len() + 1),
            reverse: HashMap::with_capacity(bindings.len() + 1),
        };
        for (referent, reference) in bindings {
            identity.bind(referent, reference);
        }
        identity.forward.insert(INTENT_REFERENT, intent_reference());
        identity.reverse.insert(intent_reference(), INTENT_REFERENT);
        identity.forward.insert(CHAT_REFERENT, chat_reference());
        identity.reverse.insert(chat_reference(), CHAT_REFERENT);
        identity
    }

    fn bind(&mut self, referent: Referent, reference: Ref) {
        self.forward.insert(referent, reference);
        self.reverse.insert(reference, referent);
    }

    fn resolve(&self, referent: Referent) -> Option<Ref> {
        self.forward.get(&referent).copied()
    }

    fn unbind(&mut self, reference: Ref) {
        if let Some(referent) = self.reverse.remove(&reference) {
            self.forward.remove(&referent);
        }
    }
}

#[derive(Clone)]
struct ClientInstances(Rc<RefCell<ClientIdentity>>);

impl ClientInstances {
    fn new(identity: Rc<RefCell<ClientIdentity>>) -> Self {
        Self(identity)
    }
}

impl RemoteInstances for ClientInstances {
    fn resolve(&self, referent: Referent) -> Option<Ref> {
        self.0.borrow().resolve(referent)
    }

    fn referent_for(&self, reference: Ref) -> Option<Referent> {
        let identity = self.0.borrow();
        if let Some(referent) = identity.reverse.get(&reference) {
            return Some(*referent);
        }
        let raw = reference.get();
        Some(if raw >> 32 != 0 {
            Referent {
                peer: (raw >> 32) as u32,
                instance: raw as u32,
            }
        } else {
            Referent {
                peer: SELF_PEER,
                instance: u32::try_from(raw).ok()?,
            }
        })
    }
}

struct ClientNetwork {
    session: ClientSession,
    dom: Rc<Dom>,
    schema: JoinSchema,
    instances: ClientInstances,
    local_player: Option<Ref>,
    events: Vec<NetworkEvent>,
    /// Snapshot players whose client `PlayerAdded` has not fired yet.
    pending_players: Vec<Ref>,
    pending_player_frames: u8,
    visual: VisualReplica,
    intent: Option<MovementIntent>,
    pending_properties: Vec<(Ref, String, Variant)>,
    pending_parents: Vec<(Ref, Referent)>,
    payloads: Rc<RefCell<Vec<Incoming>>>,
    now_ms: u64,
}

impl fmt::Debug for ClientNetwork {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClientNetwork")
            .field("local_player", &self.local_player)
            .field("events", &self.events.len())
            .finish_non_exhaustive()
    }
}

impl ClientNetwork {
    fn new(
        mut session: ClientSession,
        dom: Rc<Dom>,
        schema: JoinSchema,
        identity: Rc<RefCell<ClientIdentity>>,
        local_player: Option<Ref>,
        payloads: Rc<RefCell<Vec<Incoming>>>,
        now_ms: u64,
    ) -> Result<Self, SessionError> {
        let instances = ClientInstances::new(Rc::clone(&identity));
        session.enable_remotes(schema.clone(), Box::new(instances.clone()), local_player)?;
        session
            .remote_mut()
            .set_event_handler(
                RemoteInstance::new(chat_reference(), RemoteKind::Event),
                true,
            )
            .map_err(|error| SessionError::Protocol(error.to_string()))?;
        let mut visual = VisualReplica::new(SERVER_PEER);
        {
            let identity = identity.borrow();
            for (referent, reference) in &identity.forward {
                visual.bind(*referent, *reference);
            }
        }
        // The snapshot materialises every player before client scripts start.
        // Deliver `Players.PlayerAdded` for them at the first receive point,
        // as the live client does while the join snapshot is applied, so core
        // controllers that build per-player state observe each player.
        let pending_players = dom
            .root()
            .find_service("Players")
            .ok()
            .flatten()
            .map(|players| {
                players
                    .children()
                    .into_iter()
                    .filter(|child| child.is_a("Player"))
                    .filter(|child| Some(child.referent()) != local_player)
                    .map(|player| player.referent())
                    .collect()
            })
            .unwrap_or_default();
        Ok(Self {
            session,
            dom,
            schema,
            instances,
            local_player,
            events: Vec::new(),
            pending_players,
            pending_player_frames: 2,
            visual,
            intent: None,
            pending_properties: Vec::new(),
            pending_parents: Vec::new(),
            payloads,
            now_ms,
        })
    }

    fn tick(&mut self) -> u64 {
        self.now_ms = self.now_ms.saturating_add(1);
        self.now_ms
    }

    /// Hands the controller's newest movement snapshot to the wire endpoint.
    fn queue_intent(&mut self, intent: MovementIntent) {
        self.intent = Some(intent);
    }

    fn take_payloads(&mut self) -> Vec<Incoming> {
        std::mem::take(&mut *self.payloads.borrow_mut())
    }

    fn apply_incoming(&mut self, message: Incoming) -> Result<(), NetworkError> {
        match message {
            Incoming::JoinData(body) => {
                let data = JoinData::decode(&self.schema, &body, &NetValueLimits::DEFAULT)
                    .map_err(|error| NetworkError::Rejected(error.to_string()))?;
                self.apply_join_data(data)
            }
            Incoming::Item { id, body } => self.apply_item(id, &body),
            Incoming::Remainder { id, rest } => self.apply_remainder(id, &rest),
            Incoming::Compressed(bytes) => self.apply_compressed(&bytes),
            Incoming::Message { id, body } => self.apply_item(id, &body),
        }
    }

    fn apply_item(&mut self, id: u8, body: &[u8]) -> Result<(), NetworkError> {
        match id {
            0x01 => {
                let mut reader = Reader::new(body);
                let referent = Referent::decode(&mut reader)
                    .map_err(|error| NetworkError::Rejected(error.to_string()))?;
                self.apply_delete(referent);
                Ok(())
            }
            0x03 => {
                self.visual
                    .apply(&self.dom, &self.schema, body, &NetValueLimits::DEFAULT)
                    .map_err(|error| visual_error("visual update", error))?;
                Ok(())
            }
            0x0B => {
                let data = JoinData::decode(&self.schema, body, &NetValueLimits::DEFAULT)
                    .map_err(|error| NetworkError::Rejected(error.to_string()))?;
                self.apply_join_data(data)
            }
            _ => Ok(()),
        }
    }

    fn apply_remainder(&mut self, id: u8, rest: &[u8]) -> Result<(), NetworkError> {
        match id {
            0x01 => {
                let mut reader = Reader::new(rest);
                let referent = Referent::decode(&mut reader)
                    .map_err(|error| NetworkError::Rejected(error.to_string()))?;
                self.apply_delete(referent);
                Ok(())
            }
            0x02 => self.apply_incremental(rest),
            0x03 => {
                self.visual
                    .apply_chain(&self.dom, &self.schema, rest, &NetValueLimits::DEFAULT)
                    .map_err(|error| visual_error("visual update", error))?;
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn apply_compressed(&mut self, bytes: &[u8]) -> Result<(), NetworkError> {
        let limits = rbx_raknet::Limits::default();
        let Ok(chain) = decode_chain_body(bytes, &limits) else {
            return Ok(());
        };
        for item in chain.items {
            self.apply_item(item.id, item.body)?;
        }
        if let ChainTrailer::Unknown { id, rest } = chain.trailer {
            self.apply_remainder(id, rest)?;
        }
        Ok(())
    }

    /// Applies canonical `0x02` incremental creation records.
    fn apply_incremental(&mut self, rest: &[u8]) -> Result<(), NetworkError> {
        let limits = NetValueLimits::DEFAULT;
        let mut reader = Reader::new(rest);
        let mut cache = StringCache::new();
        let mut deferred = DeferredStrings::new();
        let mut instances = Vec::new();
        while !reader.is_empty() {
            if reader.remaining() == 1 && rest.last() == Some(&0) {
                break;
            }
            let record = JoinInstance::decode_incremental(
                &self.schema,
                &limits,
                &mut cache,
                &mut deferred,
                &mut reader,
            )
            .map_err(|error| NetworkError::Rejected(error.to_string()))?;
            instances.push(record);
        }
        self.apply_join_data(JoinData {
            peer_id: SERVER_PEER,
            instances,
        })
    }

    fn apply_delete(&mut self, referent: Referent) {
        let Some(reference) = self.instances.resolve(referent) else {
            return;
        };
        if let Some(instance) = self.dom.instance(reference) {
            let _ = instance.destroy();
        }
        self.instances.0.borrow_mut().unbind(reference);
        self.pending_properties
            .retain(|(pending, _, _)| *pending != reference);
        self.pending_parents
            .retain(|(pending, _)| *pending != reference);
    }

    fn apply_join_data(&mut self, data: JoinData) -> Result<(), NetworkError> {
        for record in &data.instances {
            if self.instances.resolve(record.referent).is_some() {
                continue;
            }
            let instance = if record.parent.is_null()
                && rbx_reflection::database().is_service(&record.class)
            {
                match self.dom.root().get_service(&record.class) {
                    Ok(Some(existing)) => existing,
                    _ => self
                        .dom
                        .create_for_load(&record.class)
                        .map_err(|error| NetworkError::Rejected(error.to_string()))?,
                }
            } else {
                self.dom
                    .create_for_load(&record.class)
                    .map_err(|error| NetworkError::Rejected(error.to_string()))?
            };
            self.instances
                .0
                .borrow_mut()
                .bind(record.referent, instance.referent());
            self.visual.bind(record.referent, instance.referent());
        }
        for record in &data.instances {
            let Some(reference) = self.instances.resolve(record.referent) else {
                continue;
            };
            let Some(instance) = self.dom.instance(reference) else {
                continue;
            };
            for (name, value) in &record.properties {
                match self.map_value(value) {
                    Some(value) => {
                        let _ = instance.load_property(name, value);
                    }
                    None => self
                        .pending_properties
                        .push((reference, name.clone(), value.clone())),
                }
            }
            if record.parent.is_null() {
                if !rbx_reflection::database().is_service(&record.class) {
                    // Null means detached; stream-out uses this form.
                }
            } else if let Some(parent) = self.instances.resolve(record.parent) {
                if instance.parent().map(|parent| parent.referent()) != Some(parent)
                    && let Some(parent) = self.dom.instance(parent)
                {
                    let _ = instance.set_parent(Some(&parent));
                }
            } else {
                self.pending_parents.push((reference, record.parent));
            }
        }
        self.retry_pending();
        Ok(())
    }

    fn retry_pending(&mut self) {
        let mut still = Vec::new();
        for (reference, name, value) in std::mem::take(&mut self.pending_properties) {
            let Some(mapped) = self.map_value(&value) else {
                still.push((reference, name, value));
                continue;
            };
            if let Some(instance) = self.dom.instance(reference) {
                let _ = instance.load_property(&name, mapped);
            }
        }
        self.pending_properties = still;
        let mut still = Vec::new();
        for (reference, parent) in std::mem::take(&mut self.pending_parents) {
            let Some(mapped) = self.instances.resolve(parent) else {
                still.push((reference, parent));
                continue;
            };
            if let (Some(instance), Some(parent)) =
                (self.dom.instance(reference), self.dom.instance(mapped))
                && instance.parent().map(|parent| parent.referent()) != Some(mapped)
            {
                let _ = instance.set_parent(Some(&parent));
            }
        }
        self.pending_parents = still;
    }

    /// Rewrites a wire property's instance references to replica handles.
    fn map_value(&self, value: &Variant) -> Option<Variant> {
        match value {
            Variant::Ref(None) => Some(Variant::Ref(None)),
            Variant::Ref(Some(target)) => {
                let instance = u32::try_from(target.get()).ok()?;
                let referent = Referent {
                    peer: SERVER_PEER,
                    instance,
                };
                self.instances
                    .resolve(referent)
                    .map(|reference| Variant::Ref(Some(reference)))
            }
            other => Some(other.clone()),
        }
    }

    fn remote_instance(&self, remote: Ref) -> Result<RemoteInstance, NetworkError> {
        let instance = self
            .dom
            .instance(remote)
            .ok_or_else(|| NetworkError::Rejected("the remote is not in the replica".to_owned()))?;
        Ok(RemoteInstance::new(
            remote,
            remote_kind(instance.class_name())?,
        ))
    }

    fn delivery_to_event(&self, delivery: RemoteDelivery) -> Result<NetworkEvent, NetworkError> {
        match delivery {
            RemoteDelivery::Event { remote, args, .. } => {
                if remote == chat_reference() {
                    // Unknown/malformed records have no channel and are
                    // ignored by the text-chat dispatcher.
                    let message = chat_from_args(&args).unwrap_or(ChatMessageData {
                        channel: chat_reference(),
                        channel_name: String::new(),
                        text: String::new(),
                        metadata: String::new(),
                        message_id: String::new(),
                        timestamp_ms: 0,
                        sender_user_id: 0,
                        sender_name: String::new(),
                        sender_display_name: String::new(),
                        prefix_text: String::new(),
                        status: 1,
                    });
                    return Ok(NetworkEvent::ChatReceived { message });
                }
                Ok(NetworkEvent::RemoteEvent {
                    remote,
                    sender: None,
                    args: wire_args_to_script(&args)?,
                })
            }
            RemoteDelivery::Invocation {
                call, remote, args, ..
            } => Ok(NetworkEvent::RemoteInvocation {
                call: RemoteCall::new(call.get()),
                remote,
                sender: None,
                args: wire_args_to_script(&args)?,
            }),
            RemoteDelivery::Result { call, result } => Ok(NetworkEvent::RemoteResult {
                call: RemoteCall::new(call.get()),
                result: match result {
                    Ok(args) => wire_args_to_script(&args).map_err(|error| error.to_string()),
                    Err(message) => Err(message),
                },
            }),
            _ => Err(NetworkError::Rejected(
                "the remote layer delivered an unknown event".to_owned(),
            )),
        }
    }
}

impl NetworkService for ClientNetwork {
    fn local_player(&self) -> Option<Ref> {
        self.local_player
    }

    fn receive(&mut self) -> Result<(), NetworkError> {
        let now = self.tick();
        if !self.pending_players.is_empty() {
            if self.pending_player_frames > 0 {
                self.pending_player_frames -= 1;
            } else {
                for player in self.pending_players.drain(..) {
                    self.events.push(NetworkEvent::PlayerAdded(player));
                }
            }
        }
        let mut first_error = None;
        match self.session.poll(now) {
            Ok(events) => {
                for event in events {
                    match event {
                        ClientEvent::Rejected {
                            rejection,
                            kick_message,
                        } if !self.session.is_joined() => {
                            let mut text =
                                format!("the server rejected the connection ({rejection:?})");
                            if let Some(kick) = kick_message {
                                text.push_str(": ");
                                text.push_str(&kick_text(Some(kick)));
                            }
                            first_error.get_or_insert(NetworkError::Rejected(text));
                        }
                        _ => {}
                    }
                }
            }
            Err(error) => {
                first_error.get_or_insert(NetworkError::Rejected(format!(
                    "the client session failed: {error}"
                )));
            }
        }
        let payloads = self.take_payloads();
        let mut batch: Vec<Vec<u8>> = Vec::new();
        for message in payloads {
            match message {
                Incoming::JoinData(body) => batch.push(body),
                other => {
                    if !batch.is_empty() {
                        if let Err(error) = self.apply_join_batch(&batch) {
                            first_error.get_or_insert(error);
                        }
                        batch.clear();
                    }
                    if let Err(error) = self.apply_incoming(other)
                        && first_error.is_none()
                    {
                        first_error = Some(error);
                    }
                }
            }
        }
        if !batch.is_empty()
            && let Err(error) = self.apply_join_batch(&batch)
            && first_error.is_none()
        {
            first_error = Some(error);
        }
        let deliveries = self.session.remote_mut().take_events();
        for delivery in deliveries {
            match self.delivery_to_event(delivery) {
                Ok(event) => self.events.push(event),
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        self.session.clear_join_data();
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    fn take_events(&mut self) -> Vec<NetworkEvent> {
        std::mem::take(&mut self.events)
    }

    fn send(&mut self) -> Result<(), NetworkError> {
        let now = self.tick();
        if !self.session.is_joined() {
            self.intent = None;
            return Ok(());
        }
        if let Some(intent) = self.intent.take() {
            let args = intent_args(intent);
            self.session
                .remote_mut()
                .fire_server(
                    RemoteInstance::new(intent_reference(), RemoteKind::UnreliableEvent),
                    args,
                )
                .map_err(remote_error)?;
        }
        self.session
            .send_remotes(now)
            .map(|_| ())
            .map_err(|error| NetworkError::Rejected(format!("sending remotes failed: {error}")))
    }

    fn fire_server(
        &mut self,
        remote: Ref,
        args: RemoteArgs,
        _reliable: bool,
    ) -> Result<(), NetworkError> {
        if !self.session.is_joined() {
            return Ok(());
        }
        let remote = self.remote_instance(remote)?;
        let args = script_args_to_wire(&args)?;
        self.session
            .remote_mut()
            .fire_server(remote, args)
            .map_err(remote_error)
    }

    fn fire_client(
        &mut self,
        _player: Ref,
        _remote: Ref,
        _args: RemoteArgs,
        _reliable: bool,
    ) -> Result<(), NetworkError> {
        Err(NetworkError::Rejected(
            "FireClient can only be called from the server".to_owned(),
        ))
    }

    fn fire_all_clients(
        &mut self,
        _remote: Ref,
        _args: RemoteArgs,
        _reliable: bool,
    ) -> Result<(), NetworkError> {
        Err(NetworkError::Rejected(
            "FireAllClients can only be called from the server".to_owned(),
        ))
    }

    fn invoke_server(&mut self, remote: Ref, args: RemoteArgs) -> Result<RemoteCall, NetworkError> {
        if !self.session.is_joined() {
            return Err(NetworkError::Rejected(
                "the client is not connected".to_owned(),
            ));
        }
        let remote = self.remote_instance(remote)?;
        let args = script_args_to_wire(&args)?;
        let call = self
            .session
            .remote_mut()
            .invoke_server(remote, args)
            .map_err(remote_error)?;
        Ok(RemoteCall::new(call.get()))
    }

    fn invoke_client(
        &mut self,
        _player: Ref,
        _remote: Ref,
        _args: RemoteArgs,
    ) -> Result<RemoteCall, NetworkError> {
        Err(NetworkError::Rejected(
            "InvokeClient can only be called from the server".to_owned(),
        ))
    }

    fn respond(
        &mut self,
        call: RemoteCall,
        result: Result<RemoteArgs, String>,
    ) -> Result<(), NetworkError> {
        let result = match result {
            Ok(args) => script_args_to_wire(&args).map_err(|error| error.to_string()),
            Err(message) => Err(message),
        };
        self.session
            .remote_mut()
            .respond(WireCall::new(call.get()), result)
            .map_err(remote_error)
    }

    fn send_chat(&mut self, mut message: ChatMessageData) -> Result<(), NetworkError> {
        if !self.session.is_joined() {
            return Ok(());
        }
        // The message carries the client replica's reference for the channel.
        // The server owns the wire referent, so send that identity's instance
        // id; the server's channel tree uses the same id.
        if let Some(referent) = self.visual.referent_for(message.channel)
            && let Some(reference) = rbx_variant::Ref::new(u64::from(referent.instance))
        {
            message.channel = reference;
        }
        let args = chat_args(&message);
        self.session
            .remote_mut()
            .fire_server(
                RemoteInstance::new(chat_reference(), RemoteKind::Event),
                args,
            )
            .map_err(remote_error)
    }

    fn set_event_handler(&mut self, remote: Ref, connected: bool) -> Result<(), NetworkError> {
        let remote = self.remote_instance(remote)?;
        self.session
            .remote_mut()
            .set_event_handler(remote, connected)
            .map_err(remote_error)
    }

    fn set_function_ready(&mut self, remote: Ref, ready: bool) -> Result<(), NetworkError> {
        let remote = self.remote_instance(remote)?;
        self.session
            .remote_mut()
            .set_function_ready(remote, ready)
            .map_err(remote_error)
    }
}

impl ClientNetwork {
    fn apply_join_batch(&mut self, bodies: &[Vec<u8>]) -> Result<(), NetworkError> {
        let data = JoinData::decode_many(&self.schema, bodies, &NetValueLimits::DEFAULT)
            .map_err(|error| NetworkError::Rejected(error.to_string()))?;
        self.apply_join_data(data)
    }
}

/// The remote class of one remote instance.
fn remote_kind(class: &str) -> Result<RemoteKind, NetworkError> {
    match class {
        "UnreliableRemoteEvent" => Ok(RemoteKind::UnreliableEvent),
        "RemoteFunction" => Ok(RemoteKind::Function),
        "RemoteEvent" => Ok(RemoteKind::Event),
        other => Err(NetworkError::Rejected(format!(
            "{other} is not a remote event or function"
        ))),
    }
}

fn remote_error(error: RemoteError) -> NetworkError {
    NetworkError::Rejected(error.to_string())
}

fn visual_error(context: &str, error: rbx_net::roblox::VisualError) -> NetworkError {
    NetworkError::Rejected(format!("{context}: {error}"))
}

/// The argument tuple of one character intent.
fn intent_args(intent: MovementIntent) -> WireArgs {
    let yaw = match intent.root_yaw {
        Some(yaw) if intent.camera_relative && yaw.is_finite() => WireValue::Number(f64::from(yaw)),
        _ => WireValue::Nil,
    };
    WireArgs {
        graph: WireGraph::new(),
        values: vec![
            WireValue::Number(f64::from(intent.sequence)),
            WireValue::Number(f64::from(intent.movement.x)),
            WireValue::Number(f64::from(intent.movement.y)),
            WireValue::Number(f64::from(intent.movement.z)),
            WireValue::Bool(intent.jump),
            WireValue::Bool(intent.camera_relative),
            yaw,
        ],
    }
}

/// Encodes one text-chat record as the host-private remote's argument tuple.
fn chat_args(message: &ChatMessageData) -> WireArgs {
    WireArgs {
        graph: WireGraph::new(),
        values: vec![
            WireValue::Instance(message.channel),
            WireValue::String(message.text.as_bytes().to_vec()),
            WireValue::String(message.metadata.as_bytes().to_vec()),
            WireValue::String(message.message_id.as_bytes().to_vec()),
            WireValue::Number(message.timestamp_ms as f64),
            WireValue::Number(message.sender_user_id as f64),
            WireValue::String(message.sender_name.as_bytes().to_vec()),
            WireValue::String(message.sender_display_name.as_bytes().to_vec()),
            WireValue::String(message.prefix_text.as_bytes().to_vec()),
            WireValue::Number(f64::from(message.status)),
            WireValue::String(message.channel_name.as_bytes().to_vec()),
        ],
    }
}

/// Decodes one text-chat record from the host-private remote.
fn chat_from_args(args: &WireArgs) -> Option<ChatMessageData> {
    let value = |index: usize| args.values.get(index);
    let string = |index: usize| match value(index) {
        Some(WireValue::String(bytes)) => Some(String::from_utf8(bytes.clone()).ok()?),
        _ => None,
    };
    let number = |index: usize| match value(index) {
        Some(WireValue::Number(number)) if number.is_finite() => Some(*number),
        _ => None,
    };
    let channel = match value(0) {
        Some(WireValue::Instance(reference)) => *reference,
        Some(WireValue::Nil) => chat_reference(),
        _ => return None,
    };
    Some(ChatMessageData {
        channel,
        channel_name: string(10).unwrap_or_default(),
        text: string(1)?,
        metadata: string(2)?,
        message_id: string(3)?,
        timestamp_ms: number(4)? as i64,
        sender_user_id: number(5)? as i64,
        sender_name: string(6)?,
        sender_display_name: string(7)?,
        prefix_text: string(8)?,
        status: number(9)? as u32,
    })
}

fn remote_number(value: &WireValue) -> Option<f64> {
    match value {
        WireValue::Number(value) => Some(*value),
        _ => None,
    }
}

fn remote_bool(value: &WireValue) -> Option<bool> {
    match value {
        WireValue::Bool(value) => Some(*value),
        _ => None,
    }
}

/// Clamps one intent's world movement to a unit request, rejecting non-finite
/// input.
fn clamp_intent_movement(x: f64, y: f64, z: f64) -> Vector3 {
    let mut movement = Vector3::new(x as f32, y as f32, z as f32);
    if !movement.x.is_finite() || !movement.y.is_finite() || !movement.z.is_finite() {
        return Vector3::ZERO;
    }
    let length = movement.magnitude();
    if length > 1.0 {
        movement = movement * (1.0 / length);
    }
    movement
}

/// Normalizes an angle to `[-π, π]`.
fn normalize_angle(angle: f32) -> f32 {
    let two_pi = std::f32::consts::TAU;
    let normalized = (angle + std::f32::consts::PI).rem_euclid(two_pi) - std::f32::consts::PI;
    if normalized <= -std::f32::consts::PI {
        normalized + two_pi
    } else {
        normalized
    }
}

// -- Value conversion ------------------------------------------------------

fn script_args_to_wire(args: &RemoteArgs) -> Result<WireArgs, NetworkError> {
    let mut graph = WireGraph::new();
    let table_count = args.graph.tables().len();
    for table in args.graph.tables() {
        let id = graph.new_table();
        for (key, value) in table.entries() {
            let key = script_value_to_wire(key, table_count)?;
            let value = script_value_to_wire(value, table_count)?;
            graph
                .insert(id, key, value)
                .map_err(|error| NetworkError::Rejected(format!("remote table: {error}")))?;
        }
    }
    let mut values = Vec::with_capacity(args.values.len());
    for value in &args.values {
        values.push(script_value_to_wire(value, table_count)?);
    }
    Ok(WireArgs { graph, values })
}

fn script_value_to_wire(
    value: &RemoteValue,
    table_count: usize,
) -> Result<WireValue, NetworkError> {
    Ok(match value {
        RemoteValue::Nil => WireValue::Nil,
        RemoteValue::Bool(value) => WireValue::Bool(*value),
        RemoteValue::Number(value) => WireValue::Number(*value),
        RemoteValue::String(bytes) => WireValue::String(bytes.clone()),
        RemoteValue::Buffer(bytes) => WireValue::Buffer(bytes.clone()),
        RemoteValue::Table(id) => {
            if id.get() as usize >= table_count {
                return Err(NetworkError::UnknownTable(*id));
            }
            WireValue::Table(WireTableId::new(id.get()))
        }
        RemoteValue::Instance(reference) => WireValue::Instance(*reference),
        RemoteValue::Enum { enumeration, value } => WireValue::Enum {
            enumeration: enumeration.clone(),
            value: *value,
        },
        RemoteValue::Datatype(variant) => WireValue::Datatype(variant.clone()),
    })
}

fn wire_args_to_script(args: &WireArgs) -> Result<RemoteArgs, NetworkError> {
    let mut graph = RemoteGraph::new();
    let table_count = args.graph.tables().len();
    for table in args.graph.tables() {
        let id = graph.new_table();
        for (key, value) in table.entries() {
            let key = wire_key_to_script(key)?;
            let value = wire_value_to_script(value, table_count)?;
            graph
                .insert(id, key, value)
                .map_err(|error| NetworkError::Rejected(format!("remote table: {error}")))?;
        }
    }
    let mut values = Vec::with_capacity(args.values.len());
    for value in &args.values {
        values.push(wire_value_to_script(value, table_count)?);
    }
    Ok(RemoteArgs { graph, values })
}

/// Restores a numeric table key from the dictionary's canonical decimal text.
///
/// The published dictionary layout stores only string keys. The replication
/// contract preserves numeric keys, so the host parses back exactly the text
/// the codec writes for a finite number (`1`, `-2`, `1.25`) and leaves every
/// other key as a string.
fn wire_key_to_script(key: &WireValue) -> Result<RemoteValue, NetworkError> {
    if let WireValue::String(bytes) = key {
        if let Some(number) = canonical_number(bytes) {
            return Ok(RemoteValue::Number(number));
        }
        return Ok(RemoteValue::String(bytes.clone()));
    }
    wire_value_to_script(key, 0)
}

fn canonical_number(bytes: &[u8]) -> Option<f64> {
    let text = std::str::from_utf8(bytes).ok()?;
    let value: f64 = text.parse().ok()?;
    if !value.is_finite() {
        return None;
    }
    let formatted = if value.fract() == 0.0 {
        format!("{value:.0}")
    } else {
        value.to_string()
    };
    (formatted.as_bytes() == bytes).then_some(value)
}

fn wire_value_to_script(
    value: &WireValue,
    table_count: usize,
) -> Result<RemoteValue, NetworkError> {
    Ok(match value {
        WireValue::Nil => RemoteValue::Nil,
        WireValue::Bool(value) => RemoteValue::Bool(*value),
        WireValue::Number(value) => RemoteValue::Number(*value),
        WireValue::String(bytes) => RemoteValue::String(bytes.clone()),
        WireValue::Buffer(bytes) => RemoteValue::Buffer(bytes.clone()),
        WireValue::Table(id) => {
            if id.get() as usize >= table_count {
                return Err(NetworkError::Rejected(format!(
                    "the remote layer delivered unknown table {id}"
                )));
            }
            RemoteValue::Table(RemoteTableId::new(id.get()))
        }
        WireValue::Instance(reference) => RemoteValue::Instance(*reference),
        WireValue::Enum { enumeration, value } => RemoteValue::Enum {
            enumeration: enumeration.clone(),
            value: *value,
        },
        WireValue::Datatype(variant) => RemoteValue::Datatype(variant.clone()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_conversion_round_trips_shared_tables() {
        let mut graph = RemoteGraph::new();
        let shared = graph.new_table();
        graph
            .insert(
                shared,
                RemoteValue::String(b"k".to_vec()),
                RemoteValue::Number(1.0),
            )
            .expect("insert");
        let args = RemoteArgs {
            graph,
            values: vec![
                RemoteValue::Table(shared),
                RemoteValue::Table(shared),
                RemoteValue::Bool(true),
            ],
        };
        let wire = script_args_to_wire(&args).expect("encode");
        assert_eq!(wire.graph.tables().len(), 1);
        let decoded = wire_args_to_script(&wire).expect("decode");
        assert_eq!(decoded.values[0], decoded.values[1]);
        assert_eq!(decoded.values[2], RemoteValue::Bool(true));
    }

    #[test]
    fn oversized_and_non_finite_movement_is_clamped() {
        let clamped = clamp_intent_movement(1000.0, 0.0, 0.0);
        assert!((clamped.magnitude() - 1.0).abs() < 1.0e-6, "{clamped:?}");
        let zero = clamp_intent_movement(f64::NAN, 0.0, f64::INFINITY);
        assert_eq!(zero.magnitude(), 0.0);
        let half = clamp_intent_movement(0.5, 0.0, 0.0);
        assert!((half.x - 0.5).abs() < 1.0e-6, "{half:?}");
    }

    #[test]
    fn angles_normalize_into_the_closed_range() {
        let pi = std::f32::consts::PI;
        let angle = normalize_angle(pi * 3.0);
        assert!(angle >= -pi && angle <= pi, "{angle}");
        assert!((angle.abs() - pi).abs() < 1.0e-4, "{angle}");
        assert!((normalize_angle(0.0) - 0.0).abs() < 1.0e-6);
        assert!((normalize_angle(pi * 0.5) - pi * 0.5).abs() < 1.0e-6);
    }
}
