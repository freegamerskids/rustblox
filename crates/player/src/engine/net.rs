//! One in-process server and client session over `rbx-net` loopback transports.
//!
//! A [`Session`] owns one server [`Engine`] and one client [`Engine`] per
//! connected player. The server's place tree is replicated to every client by
//! `rbx-net`; the script hosts drive the frame phases and call the network
//! service's receive and send points inside [`Engine::advance`], following
//! `docs/spec/frame-pipeline.md`.
//!
//! The session is deterministic: it never reads a wall clock, the handshake is
//! completed synchronously during construction, and every frame runs the same
//! fixed pipeline.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::rc::Rc;

use rbx_dom::{Dom, Instance};
use rbx_math::{BrickColor, Vector3};
use rbx_net::{
    CallId, CharacterRotation, ClientEvent, ClientId, CodecError, LoopbackTransport, NetError,
    NetGraph, NetId, NetValue, RemoteArgs as WireArgs, RemoteConnection, RemoteEventConnection,
    ReplicationClient, ReplicationServer, ServerEvent, TableId,
};
use rbx_script::{
    ErrorRecord, NetworkError, NetworkEvent, NetworkService, OutputKind, RemoteArgs, RemoteCall,
    RemoteGraph, RemoteTableId, RemoteValue, ScriptContextKind, ScriptError, ScriptMetadata,
};
use rbx_variant::{Ref, Variant};

use super::humanoid::MovementIntent;
use super::{CharacterSystem, Engine, EngineError, ReflectionMetadata};

/// The number of join pumps after which a client that has not loaded is an
/// error. The handshake completes in one pump; the margin leaves room for a
/// future multi-frame snapshot.
const JOIN_PUMPS: usize = 4;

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
    /// The network layer rejected an operation.
    Net(NetError),
    /// The instance tree rejected an operation.
    Dom(rbx_dom::DomError),
    /// A remote value could not be encoded for the wire.
    Codec(CodecError),
    /// A starter container could not be exported for copying.
    Export(rbx_formats::dom::ExportError),
    /// The arguments do not describe a valid session.
    InvalidConfig(&'static str),
    /// A client did not finish its join within the bounded join pumps.
    ClientNotLoaded,
}

impl fmt::Display for SessionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Engine(error) => write!(formatter, "script host error: {error}"),
            Self::Script(error) => write!(formatter, "script host error: {error}"),
            Self::Net(error) => write!(formatter, "network error: {error}"),
            Self::Dom(error) => write!(formatter, "instance tree error: {error}"),
            Self::Codec(error) => write!(formatter, "remote value error: {error}"),
            Self::Export(error) => write!(formatter, "starter container error: {error}"),
            Self::InvalidConfig(message) => formatter.write_str(message),
            Self::ClientNotLoaded => formatter.write_str("the client did not finish joining"),
        }
    }
}

impl std::error::Error for SessionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Engine(error) => Some(error),
            Self::Script(error) => Some(error),
            Self::Net(error) => Some(error),
            Self::Dom(error) => Some(error),
            Self::Codec(error) => Some(error),
            Self::Export(error) => Some(error),
            Self::InvalidConfig(_) | Self::ClientNotLoaded => None,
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

impl From<NetError> for SessionError {
    fn from(error: NetError) -> Self {
        Self::Net(error)
    }
}

impl From<rbx_dom::DomError> for SessionError {
    fn from(error: rbx_dom::DomError) -> Self {
        Self::Dom(error)
    }
}

impl From<CodecError> for SessionError {
    fn from(error: CodecError) -> Self {
        Self::Codec(error)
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
    client_id: ClientId,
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
        if !dt.is_finite() || dt < 0.0 {
            return Err(SessionError::InvalidConfig(
                "the frame delta must be finite and non-negative",
            ));
        }
        let metadata: Rc<dyn ScriptMetadata> = Rc::new(ReflectionMetadata::default());
        let mut server = Engine::with_metadata_and_content(
            dom,
            ScriptContextKind::Server,
            Rc::clone(&metadata),
            content.clone(),
        )
        .map_err(SessionError::Engine)?;
        setup(&mut server);
        let server_dom = server.context().dom();
        let players =
            server
                .context_mut()
                .get_service("Players")?
                .ok_or(SessionError::InvalidConfig(
                    "the Players service is unavailable",
                ))?;
        let net = ReplicationServer::from_dom((*server_dom).clone());
        let server_characters = server.characters();
        let server_network = Rc::new(RefCell::new(ServerNetwork::new(
            net,
            Rc::clone(&server_dom),
            server_characters,
        )));
        let service: Rc<RefCell<dyn NetworkService>> = server_network.clone();
        server.context_mut().set_network_service(service);

        // Phase one: create every player and finish its join, while the
        // server scripts have not started yet.
        let mut joining = Vec::with_capacity(clients);
        for index in 0..clients {
            let player = server_dom.create_for_load("Player")?;
            player.set_property("Name", Variant::String(format!("Player{}", index + 1)))?;
            // Team defaults the character spawner reads before the first
            // frame; the reflection dump leaves both unset.
            player.set_property("Neutral", Variant::Bool(true))?;
            player.set_property(
                "TeamColor",
                Variant::BrickColor(BrickColor::from_name("White").unwrap_or(BrickColor::DEFAULT)),
            )?;
            player.set_parent(Some(&players))?;
            let (server_end, client_end) = LoopbackTransport::pair();
            let client_id = server_network
                .borrow_mut()
                .connect(Box::new(server_end), &player)?;
            server_network
                .borrow_mut()
                .register_player(client_id, player.referent());

            let mut client = ReplicationClient::new(Box::new(client_end));
            client.connect()?;
            let mut loaded = false;
            for _ in 0..JOIN_PUMPS {
                server_network.borrow_mut().pump_join()?;
                client.receive()?;
                if client.is_loaded() {
                    loaded = true;
                    break;
                }
            }
            if !loaded {
                return Err(SessionError::ClientNotLoaded);
            }
            joining.push((client_id, client));
        }

        // Phase two: start the server scripts now that every client is in the
        // session, so remote registrations cover all of them.
        server.boot();

        // Phase three: start each client over its replica.
        let mut handles = Vec::with_capacity(clients);
        for (client_id, client) in joining {
            let local_player = client
                .local_player()
                .and_then(|net_id| client.replica(net_id));
            copy_starter_player_scripts(&server_dom, &client, local_player.as_ref())?;
            let client_dom = client.dom().clone();
            let mut engine = Engine::with_metadata_and_content(
                client_dom,
                ScriptContextKind::Client,
                Rc::clone(&metadata),
                content.clone(),
            )
            .map_err(SessionError::Engine)?;
            let client_network = Rc::new(RefCell::new(ClientNetwork::new(
                client,
                engine.context().dom(),
                local_player.as_ref().map(Instance::referent),
            )));
            let service: Rc<RefCell<dyn NetworkService>> = client_network.clone();
            engine.context_mut().set_network_service(service);
            // The native controller reports its per-frame move, jump and
            // facing through the character system; forward the newest snapshot
            // to this client's network endpoint for the next send phase.
            let sink_network = Rc::clone(&client_network);
            engine
                .characters()
                .borrow_mut()
                .set_intent_sink(Box::new(move |intent| {
                    sink_network.borrow_mut().queue_intent(intent);
                }));
            engine.boot();
            handles.push(ClientHandle { engine, client_id });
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
        let ids: Vec<ClientId> = self.clients.iter().map(|client| client.client_id).collect();
        let mut network = self.server_network.borrow_mut();
        for id in ids {
            network.server.disconnect(id)?;
        }
        Ok(())
    }
}

/// Copies the server's `StarterPlayerScripts` contents into the joining
/// client's `PlayerScripts`, creating that client-only container.
fn copy_starter_player_scripts(
    server_dom: &Dom,
    client: &ReplicationClient,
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
            let created = client.dom().create_for_load("PlayerScripts")?;
            created.set_parent(Some(player))?;
            created
        }
    };
    for child in container.children() {
        let tree =
            rbx_formats::dom::dom_to_tree(std::iter::once(&child)).map_err(SessionError::Export)?;
        rbx_formats::dom::tree_to_dom(&tree, client.dom(), Some(&player_scripts));
    }
    Ok(())
}

// -- Server side -----------------------------------------------------------

struct ServerNetwork {
    server: ReplicationServer,
    dom: Rc<Dom>,
    characters: Rc<RefCell<CharacterSystem>>,
    events: Vec<NetworkEvent>,
    event_handlers: HashMap<Ref, RemoteConnection>,
    outbound_calls: HashMap<(ClientId, CallId), RemoteCall>,
    inbound_calls: HashMap<RemoteCall, (ClientId, CallId)>,
    player_of: HashMap<ClientId, Ref>,
    added_players: HashSet<Ref>,
    pending_removals: Vec<Ref>,
    next_call: u64,
}

impl fmt::Debug for ServerNetwork {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ServerNetwork")
            .field("players", &self.player_of.len())
            .field("events", &self.events.len())
            .finish_non_exhaustive()
    }
}

impl ServerNetwork {
    fn new(
        server: ReplicationServer,
        dom: Rc<Dom>,
        characters: Rc<RefCell<CharacterSystem>>,
    ) -> Self {
        Self {
            server,
            dom,
            characters,
            events: Vec::new(),
            event_handlers: HashMap::new(),
            outbound_calls: HashMap::new(),
            inbound_calls: HashMap::new(),
            player_of: HashMap::new(),
            added_players: HashSet::new(),
            pending_removals: Vec::new(),
            next_call: 1,
        }
    }

    fn connect(
        &mut self,
        transport: Box<dyn rbx_net::Transport>,
        player: &Instance,
    ) -> Result<ClientId, SessionError> {
        Ok(self.server.connect(transport, Some(player))?)
    }

    fn register_player(&mut self, client: ClientId, player: Ref) {
        self.player_of.insert(client, player);
    }

    fn pump_join(&mut self) -> Result<(), SessionError> {
        self.server.receive()?;
        self.server.send()?;
        Ok(())
    }

    fn allocate_call(&mut self) -> RemoteCall {
        let call = RemoteCall::new(self.next_call);
        self.next_call = self.next_call.saturating_add(1);
        call
    }

    fn player_client(&self, player: Ref) -> Option<ClientId> {
        self.player_of
            .iter()
            .find_map(|(client, known)| (*known == player).then_some(*client))
    }

    fn remote_instance(&self, remote: Ref) -> Option<Instance> {
        self.dom.instance(remote)
    }

    fn instance_resolver(&self) -> impl Fn(NetId) -> Option<Ref> + '_ {
        |id| self.server.instance(id).map(|instance| instance.referent())
    }
}

impl NetworkService for ServerNetwork {
    fn local_player(&self) -> Option<Ref> {
        None
    }

    fn receive(&mut self) -> Result<(), NetworkError> {
        self.server.receive().map_err(reject)?;
        let _ = self.server.take_diagnostics();
        let events = self.server.take_events();
        for event in events {
            match event {
                ServerEvent::ClientConnected {
                    player: Some(id), ..
                } => {
                    let Some(instance) = self.server.instance(id) else {
                        continue;
                    };
                    let referent = instance.referent();
                    if self.added_players.insert(referent) {
                        self.events.push(NetworkEvent::PlayerAdded(referent));
                    }
                }
                ServerEvent::ClientDisconnected { client, .. } => {
                    if let Some(player) = self.player_of.remove(&client) {
                        if self.added_players.remove(&player) {
                            self.events.push(NetworkEvent::PlayerRemoving {
                                player,
                                // rbx-net currently reports only local closes,
                                // which map to `PlayerExitReason.Unknown`.
                                reason: 0,
                            });
                        }
                        self.pending_removals.push(player);
                    }
                }
                ServerEvent::RemoteEvent {
                    client,
                    remote,
                    args,
                    ..
                } => {
                    let sender = self.player_of.get(&client).copied();
                    let args = {
                        let resolve = self.instance_resolver();
                        net_args_to_script(&args, &resolve)?
                    };
                    self.events.push(NetworkEvent::RemoteEvent {
                        remote,
                        sender,
                        args,
                    });
                }
                ServerEvent::RemoteFunctionInvocation {
                    client,
                    call,
                    remote,
                    args,
                } => {
                    let sender = self.player_of.get(&client).copied();
                    let token = self.allocate_call();
                    self.inbound_calls.insert(token, (client, call));
                    let args = {
                        let resolve = self.instance_resolver();
                        net_args_to_script(&args, &resolve)?
                    };
                    self.events.push(NetworkEvent::RemoteInvocation {
                        call: token,
                        remote,
                        sender,
                        args,
                    });
                }
                ServerEvent::CharacterIntent {
                    humanoid, intent, ..
                } => {
                    let movement =
                        Vector3::new(intent.movement[0], intent.movement[1], intent.movement[2]);
                    self.characters.borrow_mut().apply_network_intent(
                        humanoid,
                        movement,
                        intent.jump,
                        intent.rotation == CharacterRotation::CameraRelative,
                        intent.root_yaw,
                    );
                }
                ServerEvent::RemoteFunctionResult {
                    client,
                    call,
                    result,
                } => {
                    let Some(token) = self.outbound_calls.remove(&(client, call)) else {
                        continue;
                    };
                    let result = match result {
                        Ok(args) => {
                            let resolve = self.instance_resolver();
                            net_args_to_script(&args, &resolve).map_err(|error| error.to_string())
                        }
                        Err(message) => Err(message),
                    };
                    self.events.push(NetworkEvent::RemoteResult {
                        call: token,
                        result,
                    });
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn take_events(&mut self) -> Vec<NetworkEvent> {
        std::mem::take(&mut self.events)
    }

    fn send(&mut self) -> Result<(), NetworkError> {
        let sent = self.server.send();
        // Replication has already observed these occurrences; the emission
        // observer dispatched them to scripts.
        let _ = self.server.take_dom_events();
        let _ = self.server.take_diagnostics();
        // The leave handlers have run by the send point; destroy the
        // departing `Player` now so the next send replicates the automatic
        // destroy to the remaining clients.
        for referent in std::mem::take(&mut self.pending_removals) {
            if let Some(player) = self.dom.instance(referent) {
                let _ = player.destroy();
            }
        }
        sent.map_err(reject)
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
        reliable: bool,
    ) -> Result<(), NetworkError> {
        let Some(client) = self.player_client(player) else {
            // The player has disconnected; the message is discarded.
            return Ok(());
        };
        let Some(instance) = self.remote_instance(remote) else {
            return Err(NetworkError::Rejected("unknown remote event".to_owned()));
        };
        let dom = Rc::clone(&self.dom);
        let wire = {
            let server = &mut self.server;
            script_args_to_net(&dom, &args, &mut |instance| assign_net_id(server, instance))?
        };
        if reliable {
            self.server
                .fire_client(client, &instance, wire)
                .map_err(reject)?;
        } else {
            self.server
                .fire_client_unreliable(client, &instance, wire)
                .map_err(reject)?;
        }
        Ok(())
    }

    fn fire_all_clients(
        &mut self,
        remote: Ref,
        args: RemoteArgs,
        reliable: bool,
    ) -> Result<(), NetworkError> {
        let Some(instance) = self.remote_instance(remote) else {
            return Err(NetworkError::Rejected("unknown remote event".to_owned()));
        };
        let dom = Rc::clone(&self.dom);
        let wire = {
            let server = &mut self.server;
            script_args_to_net(&dom, &args, &mut |instance| assign_net_id(server, instance))?
        };
        if reliable {
            self.server
                .fire_all_clients(&instance, wire)
                .map_err(reject)?;
        } else {
            self.server
                .fire_all_clients_unreliable(&instance, wire)
                .map_err(reject)?;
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
        let Some(client) = self.player_client(player) else {
            return Err(NetworkError::Rejected(
                "InvokeClient can only be called on a connected player".to_owned(),
            ));
        };
        let Some(instance) = self.remote_instance(remote) else {
            return Err(NetworkError::Rejected("unknown remote function".to_owned()));
        };
        let dom = Rc::clone(&self.dom);
        let wire = {
            let server = &mut self.server;
            script_args_to_net(&dom, &args, &mut |instance| assign_net_id(server, instance))?
        };
        let call = self
            .server
            .invoke_client(client, &instance, wire)
            .map_err(reject)?;
        let token = self.allocate_call();
        self.outbound_calls.insert((client, call), token);
        Ok(token)
    }

    fn respond(
        &mut self,
        call: RemoteCall,
        result: Result<RemoteArgs, String>,
    ) -> Result<(), NetworkError> {
        let Some((client, wire_call)) = self.inbound_calls.remove(&call) else {
            return Ok(());
        };
        let dom = Rc::clone(&self.dom);
        let result = match result {
            Ok(args) => {
                let wire = {
                    let server = &mut self.server;
                    script_args_to_net(&dom, &args, &mut |instance| {
                        assign_net_id(server, instance)
                    })?
                };
                Ok(wire)
            }
            Err(message) => Err(message),
        };
        self.server
            .respond_to_invocation(client, wire_call, result)
            .map_err(reject)
    }

    fn set_event_handler(&mut self, remote: Ref, connected: bool) -> Result<(), NetworkError> {
        let Some(instance) = self.remote_instance(remote) else {
            return Ok(());
        };
        if connected {
            if !self.event_handlers.contains_key(&remote) {
                let connection = self
                    .server
                    .connect_remote_event(&instance)
                    .map_err(reject)?;
                self.event_handlers.insert(remote, connection);
            }
        } else if let Some(connection) = self.event_handlers.remove(&remote) {
            self.server.disconnect_remote_event(connection);
        }
        Ok(())
    }

    fn set_function_ready(&mut self, remote: Ref, ready: bool) -> Result<(), NetworkError> {
        let Some(instance) = self.remote_instance(remote) else {
            return Ok(());
        };
        self.server
            .set_function_ready(&instance, ready)
            .map_err(reject)
    }

    fn consumes_dom_events(&self) -> bool {
        true
    }
}

// -- Client side -----------------------------------------------------------

struct ClientNetwork {
    client: ReplicationClient,
    dom: Rc<Dom>,
    events: Vec<NetworkEvent>,
    event_handlers: HashMap<Ref, RemoteEventConnection>,
    outbound_calls: HashMap<CallId, RemoteCall>,
    inbound_calls: HashMap<RemoteCall, CallId>,
    local_player: Option<Ref>,
    next_call: u64,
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
    fn new(client: ReplicationClient, dom: Rc<Dom>, local_player: Option<Ref>) -> Self {
        Self {
            client,
            dom,
            events: Vec::new(),
            event_handlers: HashMap::new(),
            outbound_calls: HashMap::new(),
            inbound_calls: HashMap::new(),
            local_player,
            next_call: 1,
        }
    }

    fn allocate_call(&mut self) -> RemoteCall {
        let call = RemoteCall::new(self.next_call);
        self.next_call = self.next_call.saturating_add(1);
        call
    }

    fn instance_resolver(&self) -> impl Fn(NetId) -> Option<Ref> + '_ {
        |id| self.client.replica(id).map(|instance| instance.referent())
    }

    /// Hands the controller's newest movement snapshot to the wire endpoint.
    fn queue_intent(&mut self, intent: MovementIntent) {
        let rotation = if intent.camera_relative {
            CharacterRotation::CameraRelative
        } else {
            CharacterRotation::MovementRelative
        };
        self.client
            .queue_character_intent(rbx_net::CharacterIntent {
                sequence: intent.sequence,
                movement: [intent.movement.x, intent.movement.y, intent.movement.z],
                jump: intent.jump,
                rotation,
                root_yaw: if intent.camera_relative {
                    intent.root_yaw
                } else {
                    None
                },
            });
    }
}

impl NetworkService for ClientNetwork {
    fn local_player(&self) -> Option<Ref> {
        self.local_player
    }

    fn receive(&mut self) -> Result<(), NetworkError> {
        self.client.receive().map_err(reject)?;
        let _ = self.client.take_diagnostics();
        let events = self.client.take_events();
        for event in events {
            match event {
                ClientEvent::RemoteEvent { remote, args, .. } => {
                    let args = {
                        let resolve = self.instance_resolver();
                        net_args_to_script(&args, &resolve)?
                    };
                    self.events.push(NetworkEvent::RemoteEvent {
                        remote,
                        sender: None,
                        args,
                    });
                }
                ClientEvent::RemoteFunctionInvocation { call, remote, args } => {
                    let args = {
                        let resolve = self.instance_resolver();
                        net_args_to_script(&args, &resolve)?
                    };
                    let token = self.allocate_call();
                    self.inbound_calls.insert(token, call);
                    self.events.push(NetworkEvent::RemoteInvocation {
                        call: token,
                        remote,
                        sender: None,
                        args,
                    });
                }
                ClientEvent::RemoteFunctionResult { call, result } => {
                    let Some(token) = self.outbound_calls.remove(&call) else {
                        continue;
                    };
                    let result = match result {
                        Ok(args) => {
                            let resolve = self.instance_resolver();
                            net_args_to_script(&args, &resolve).map_err(|error| error.to_string())
                        }
                        Err(message) => Err(message),
                    };
                    self.events.push(NetworkEvent::RemoteResult {
                        call: token,
                        result,
                    });
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn take_events(&mut self) -> Vec<NetworkEvent> {
        std::mem::take(&mut self.events)
    }

    fn send(&mut self) -> Result<(), NetworkError> {
        let sent = self.client.send();
        let _ = self.client.take_diagnostics();
        sent.map_err(reject)
    }

    fn fire_server(
        &mut self,
        remote: Ref,
        args: RemoteArgs,
        reliable: bool,
    ) -> Result<(), NetworkError> {
        let Some(instance) = self.dom.instance(remote) else {
            return Ok(());
        };
        let dom = Rc::clone(&self.dom);
        let wire = {
            let client = &self.client;
            script_args_to_net(&dom, &args, &mut |instance| client.net_id_of(instance))?
        };
        if reliable {
            self.client.fire_server(&instance, wire).map_err(reject)
        } else {
            self.client
                .fire_server_unreliable(&instance, wire)
                .map_err(reject)
        }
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
        let Some(instance) = self.dom.instance(remote) else {
            return Err(NetworkError::Rejected("unknown remote function".to_owned()));
        };
        let dom = Rc::clone(&self.dom);
        let wire = {
            let client = &self.client;
            script_args_to_net(&dom, &args, &mut |instance| client.net_id_of(instance))?
        };
        let call = self.client.invoke_server(&instance, wire).map_err(reject)?;
        let token = self.allocate_call();
        self.outbound_calls.insert(call, token);
        Ok(token)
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
        let Some(wire_call) = self.inbound_calls.remove(&call) else {
            return Ok(());
        };
        let dom = Rc::clone(&self.dom);
        let result = match result {
            Ok(args) => {
                let wire = {
                    let client = &self.client;
                    script_args_to_net(&dom, &args, &mut |instance| client.net_id_of(instance))?
                };
                Ok(wire)
            }
            Err(message) => Err(message),
        };
        self.client
            .respond_to_invocation(wire_call, result)
            .map_err(reject)
    }

    fn set_event_handler(&mut self, remote: Ref, connected: bool) -> Result<(), NetworkError> {
        let Some(instance) = self.dom.instance(remote) else {
            return Ok(());
        };
        if connected {
            if !self.event_handlers.contains_key(&remote) {
                let connection = self
                    .client
                    .connect_remote_event(&instance)
                    .map_err(reject)?;
                self.event_handlers.insert(remote, connection);
            }
        } else if let Some(connection) = self.event_handlers.remove(&remote) {
            self.client.disconnect_remote_event(connection);
        }
        Ok(())
    }

    fn set_function_ready(&mut self, remote: Ref, ready: bool) -> Result<(), NetworkError> {
        let Some(instance) = self.dom.instance(remote) else {
            return Ok(());
        };
        self.client
            .set_function_ready(&instance, ready)
            .map_err(reject)
    }
}

fn reject(error: impl fmt::Display) -> NetworkError {
    NetworkError::Rejected(error.to_string())
}

/// Assigns (or reads) the server net id behind an instance.
fn assign_net_id(server: &mut ReplicationServer, instance: &Instance) -> Option<NetId> {
    match server.instance_value(instance) {
        Ok(NetValue::Instance(id)) => id,
        _ => None,
    }
}

// -- Value conversion ------------------------------------------------------

/// Converts a script tuple into the wire form, allocating instance identities
/// through `instance_value` when the sender is the authoritative side.
fn script_args_to_net(
    dom: &Dom,
    args: &RemoteArgs,
    instance_value: &mut dyn FnMut(&Instance) -> Option<NetId>,
) -> Result<WireArgs, SessionError> {
    let mut graph = NetGraph::new();
    for table in args.graph.tables() {
        let id = graph.new_table();
        for (key, value) in table.entries() {
            let key = script_key_to_net(dom, key, instance_value)?;
            let value = script_value_to_net(dom, value, instance_value)?;
            graph.insert(id, key, value)?;
        }
    }
    let mut values = Vec::with_capacity(args.values.len());
    for value in &args.values {
        values.push(script_value_to_net(dom, value, instance_value)?);
    }
    Ok(WireArgs { graph, values })
}

fn script_value_to_net(
    dom: &Dom,
    value: &RemoteValue,
    instance_value: &mut dyn FnMut(&Instance) -> Option<NetId>,
) -> Result<NetValue, SessionError> {
    Ok(match value {
        RemoteValue::Nil => NetValue::Nil,
        RemoteValue::Bool(value) => NetValue::Bool(*value),
        RemoteValue::Number(value) => NetValue::Number(*value),
        RemoteValue::String(bytes) => NetValue::String(bytes.clone()),
        RemoteValue::Buffer(bytes) => NetValue::Buffer(bytes.clone()),
        RemoteValue::Table(id) => NetValue::Table(TableId::new(id.get())),
        RemoteValue::Instance(referent) => {
            let id = dom
                .instance(*referent)
                .and_then(|instance| instance_value(&instance));
            NetValue::Instance(id)
        }
        RemoteValue::Enum { enumeration, value } => NetValue::Enum {
            enumeration: enumeration.clone(),
            value: *value,
        },
        RemoteValue::Datatype(variant) => {
            NetValue::from_variant(variant, None, &|_| None).unwrap_or(NetValue::Nil)
        }
    })
}

/// A table key never becomes `nil`; an instance identity the receiver cannot
/// resolve is converted to its script name instead, matching the rule that a
/// non-string key becomes text.
fn script_key_to_net(
    dom: &Dom,
    value: &RemoteValue,
    instance_value: &mut dyn FnMut(&Instance) -> Option<NetId>,
) -> Result<NetValue, SessionError> {
    match value {
        RemoteValue::Instance(referent) => {
            if let Some(instance) = dom.instance(*referent)
                && let Some(id) = instance_value(&instance)
            {
                return Ok(NetValue::Instance(Some(id)));
            }
            let name = dom
                .instance(*referent)
                .map(|instance| instance.get_full_name())
                .unwrap_or_else(|| "Instance".to_owned());
            Ok(NetValue::String(name.into_bytes()))
        }
        RemoteValue::Nil => Err(NetworkError::NilTableKey.into()),
        other => script_value_to_net(dom, other, instance_value),
    }
}

/// Converts a wire tuple into the script form, resolving instances against the
/// receiver's own tree.
fn net_args_to_script(
    args: &WireArgs,
    resolve: &dyn Fn(NetId) -> Option<Ref>,
) -> Result<RemoteArgs, SessionError> {
    let mut graph = RemoteGraph::new();
    for table in args.graph.tables() {
        let id = graph.new_table();
        for (key, value) in table.entries() {
            let key = net_key_to_script(key);
            let value = net_value_to_script(value, resolve);
            graph.insert(id, key, value)?;
        }
    }
    let mut values = Vec::with_capacity(args.values.len());
    for value in &args.values {
        values.push(net_value_to_script(value, resolve));
    }
    Ok(RemoteArgs { graph, values })
}

fn net_key_to_script(key: &rbx_net::NetKey) -> RemoteValue {
    match key {
        rbx_net::NetKey::Number(value) => RemoteValue::Number(*value),
        rbx_net::NetKey::String(bytes) => RemoteValue::String(bytes.clone()),
    }
}

fn net_value_to_script(value: &NetValue, resolve: &dyn Fn(NetId) -> Option<Ref>) -> RemoteValue {
    match value {
        NetValue::Nil => RemoteValue::Nil,
        NetValue::Bool(value) => RemoteValue::Bool(*value),
        NetValue::Number(value) => RemoteValue::Number(*value),
        NetValue::Int32(value) => RemoteValue::Number(f64::from(*value)),
        NetValue::Int64(value) => RemoteValue::Number(*value as f64),
        NetValue::String(bytes) | NetValue::BinaryString(bytes) => {
            RemoteValue::String(bytes.clone())
        }
        NetValue::ProtectedString(value) | NetValue::ContentId(value) => {
            RemoteValue::String(value.as_bytes().to_vec())
        }
        NetValue::Buffer(bytes) => RemoteValue::Buffer(bytes.clone()),
        NetValue::Table(id) => RemoteValue::Table(RemoteTableId::new(id.get())),
        NetValue::Instance(id) => match id.and_then(resolve) {
            Some(referent) => RemoteValue::Instance(referent),
            None => RemoteValue::Nil,
        },
        NetValue::Enum { enumeration, value } => RemoteValue::Enum {
            enumeration: enumeration.clone(),
            value: *value,
        },
        other => match other.to_variant(None, resolve) {
            Ok(variant) => RemoteValue::Datatype(variant),
            Err(_) => RemoteValue::Nil,
        },
    }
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
        let dom = Dom::with_reflection();
        let dom_ref = &dom;
        let wire = script_args_to_net(dom_ref, &args, &mut |_| None).expect("encode");
        assert_eq!(wire.graph.tables().len(), 1);
        let decoded = net_args_to_script(&wire, &|_| None).expect("decode");
        assert_eq!(decoded.values[0], decoded.values[1]);
        assert_eq!(decoded.values[2], RemoteValue::Bool(true));
        let _ = dom.root();
    }
}
