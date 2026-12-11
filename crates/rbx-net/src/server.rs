//! The authoritative endpoint: replicated scope, net ids, per-client state,
//! remotes, streaming and ownership.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fmt;

use rbx_dom::{Dom, Event, EventArgs, Instance, SignalKind, SignalTarget};
use rbx_math::Vector3;
use rbx_variant::{Ref, Variant};

use crate::classes;
use crate::error::{DiscardReason, NetError, ProtocolError, TransportError};
use crate::ids::{CallId, ClientId, NetId};
use crate::message::{
    CHARACTER_INTENT_BURST, CHARACTER_INTENT_MINOR, CHARACTER_INTENTS_PER_SECOND, CharacterIntent,
    CharacterRotation, InstanceState, Message, PROTOCOL_MINOR, PROTOCOL_VERSION, ParentRef,
    ProtocolVersion, RejectCode, ReplicationOp, decode_message_minor, encode_message,
    encode_message_minor, encode_replication_frames_minor,
};
use crate::rate::TokenBucket;
use crate::remote::{BoundedQueue, payload_size};
use crate::transport::{ReceivedFrame, Reliability, Transport};
use crate::value::{NetGraph, NetValue, RemoteArgs, resolve_instance_refs};
use crate::wire::{Lane, decode_frame, encode_frame};

/// How the server streams `Workspace` content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StreamOutBehavior {
    /// Stream out beyond the minimum radius only under memory pressure.
    #[default]
    LowMemory,
    /// Stream out beyond the target radius without memory pressure.
    Opportunistic,
}

/// How a non-atomic model container streams.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ModelStreamingBehavior {
    /// The container and its non-part descendants replicate at join.
    #[default]
    Legacy,
    /// A container with parts exists only while one of its parts is streamed
    /// in.
    Improved,
}

/// Streaming configuration, mirroring the place settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StreamingConfig {
    /// Whether spatial streaming filters `Workspace`.
    pub enabled: bool,
    /// Content inside this radius never streams out.
    pub min_radius: f32,
    /// Content outside this radius does not stream in.
    pub target_radius: f32,
    /// When content beyond the minimum radius streams out.
    pub stream_out: StreamOutBehavior,
    /// How non-atomic models behave.
    pub model_behavior: ModelStreamingBehavior,
}

impl Default for StreamingConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            min_radius: 64.0,
            target_radius: 1024.0,
            stream_out: StreamOutBehavior::LowMemory,
            model_behavior: ModelStreamingBehavior::Legacy,
        }
    }
}

/// Server configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct ServerConfig {
    /// The most clients the server accepts.
    pub max_clients: usize,
    /// Spatial streaming settings.
    pub streaming: StreamingConfig,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            max_clients: 256,
            streaming: StreamingConfig::default(),
        }
    }
}

/// Why a client session ended.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DisconnectReason {
    /// The transport reported the peer closed.
    Closed,
    /// The transport failed.
    Transport(TransportError),
    /// The peer violated the protocol.
    Protocol(ProtocolError),
    /// The host asked to disconnect the client.
    Local,
}

impl fmt::Display for DisconnectReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Closed => formatter.write_str("the client closed the session"),
            Self::Transport(error) => write!(formatter, "transport error: {error}"),
            Self::Protocol(error) => write!(formatter, "protocol violation: {error}"),
            Self::Local => formatter.write_str("the server disconnected the client"),
        }
    }
}

/// An occurrence the server host should handle.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ServerEvent {
    /// The handshake completed.
    ClientConnected {
        /// The session.
        client: ClientId,
        /// The player's net id, when the connection had a player.
        player: Option<NetId>,
    },
    /// The session ended.
    ClientDisconnected {
        /// The session.
        client: ClientId,
        /// Why it ended.
        reason: DisconnectReason,
    },
    /// A client fired a reliable or unreliable remote event.
    RemoteEvent {
        /// The sender.
        client: ClientId,
        /// The remote instance in the server's data model.
        remote: Ref,
        /// Whether the message used the reliable lane.
        reliable: bool,
        /// The resolved argument tuple.
        args: RemoteArgs,
    },
    /// A client invoked a remote function.
    RemoteFunctionInvocation {
        /// The invoker.
        client: ClientId,
        /// The invoker's call id.
        call: CallId,
        /// The remote instance in the server's data model.
        remote: Ref,
        /// The resolved argument tuple.
        args: RemoteArgs,
    },
    /// A client answered a server `InvokeClient`.
    RemoteFunctionResult {
        /// The responder.
        client: ClientId,
        /// The call id the server chose.
        call: CallId,
        /// The answer; `Err` carries the callback's error text.
        result: Result<RemoteArgs, String>,
    },
    /// A client sent one frame of its character movement intent.
    ///
    /// The server resolved and validated the target before raising this
    /// event: `humanoid` is always the sender's own character. `intent` is
    /// sanitized: its sequence is newer than the last accepted one for the
    /// client, its movement vector is finite and at most unit length, and
    /// `root_yaw`, when present, is finite and normalized.
    CharacterIntent {
        /// The sending client.
        client: ClientId,
        /// The sender's own `Humanoid`.
        humanoid: Ref,
        /// The validated intent.
        intent: CharacterIntent,
    },
}

/// A server-side handler registration for remote events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoteConnection {
    net_id: NetId,
}

/// The ownership state of one part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OwnershipState {
    /// The owning client, when one owns it.
    pub owner: Option<ClientId>,
    /// Whether the server chooses the owner automatically.
    pub automatic: bool,
}

#[derive(Debug, Default)]
struct PendingState {
    properties: BTreeSet<String>,
    attributes: BTreeSet<String>,
    tags: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    AwaitingHello,
    Active,
    Closed,
}

struct QueuedInvocation {
    client: ClientId,
    call: CallId,
    args: RemoteArgs,
}

struct OutboundRemote {
    remote: NetId,
    reliable: bool,
    args: RemoteArgs,
}

struct OutboundFunction {
    message: Message,
    graph: NetGraph,
}

struct ClientSlot {
    id: ClientId,
    transport: Box<dyn Transport>,
    player: Option<Ref>,
    phase: Phase,
    handshaken: bool,
    minor: u16,
    last_intent_sequence: Option<u32>,
    intent_rate: TokenBucket,
    welcome: Option<Message>,
    snapshot_sent: bool,
    known: HashMap<Ref, NetId>,
    attached: HashSet<Ref>,
    attached_order: Vec<Ref>,
    sent_parent: HashMap<Ref, Option<Ref>>,
    scope_dirty: bool,
    focus: Option<Vector3>,
    persistent_models: BTreeSet<Ref>,
    outbound_remotes: VecDeque<OutboundRemote>,
    outbound_functions: VecDeque<OutboundFunction>,
    event_handlers: HashSet<NetId>,
    event_queues: HashMap<(NetId, ClientId), BoundedQueue<RemoteArgs>>,
    function_ready: HashSet<NetId>,
    invocation_queues: HashMap<NetId, BoundedQueue<QueuedInvocation>>,
    outstanding_calls: HashMap<CallId, Ref>,
}

impl ClientSlot {
    fn new(id: ClientId, transport: Box<dyn Transport>, player: Option<Ref>) -> Self {
        Self {
            id,
            transport,
            player,
            phase: Phase::AwaitingHello,
            handshaken: false,
            minor: 0,
            last_intent_sequence: None,
            // The bucket refills once per receive phase. At the protocol's
            // 60 ticks per second it admits 16 frames at once and four per
            // later frame, far above the one-per-frame a controller sends.
            intent_rate: TokenBucket::new(CHARACTER_INTENT_BURST, CHARACTER_INTENTS_PER_SECOND, 60)
                .expect("the protocol intent rate constants are valid"),
            welcome: None,
            snapshot_sent: false,
            known: HashMap::new(),
            attached: HashSet::new(),
            attached_order: Vec::new(),
            sent_parent: HashMap::new(),
            scope_dirty: true,
            focus: None,
            persistent_models: BTreeSet::new(),
            outbound_remotes: VecDeque::new(),
            outbound_functions: VecDeque::new(),
            event_handlers: HashSet::new(),
            event_queues: HashMap::new(),
            function_ready: HashSet::new(),
            invocation_queues: HashMap::new(),
            outstanding_calls: HashMap::new(),
        }
    }
}

/// The server side of a rustblox session set.
pub struct ReplicationServer {
    dom: Dom,
    config: ServerConfig,
    clients: BTreeMap<ClientId, ClientSlot>,
    next_client: u32,
    next_net: u64,
    net_ids: HashMap<Ref, NetId>,
    refs: HashMap<NetId, Ref>,
    pending: HashMap<Ref, PendingState>,
    destroy_pending: Vec<Ref>,
    scope_dirty: bool,
    dom_events: Vec<Event>,
    events: Vec<ServerEvent>,
    diagnostics: Vec<String>,
    ownership: HashMap<Ref, OwnershipState>,
    pending_ownership: Vec<Ref>,
    memory_pressure: bool,
    next_call: u64,
    session_counter: u64,
}

impl fmt::Debug for ReplicationServer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReplicationServer")
            .field("clients", &self.clients.len())
            .field("net_ids", &self.net_ids.len())
            .finish_non_exhaustive()
    }
}

impl ReplicationServer {
    /// Creates a server owning a fresh reflection-backed data model.
    pub fn new() -> Self {
        Self::from_dom(Dom::with_reflection())
    }

    /// Creates a server over an existing data model.
    pub fn from_dom(dom: Dom) -> Self {
        Self::with_config(dom, ServerConfig::default()).expect("the default config is valid")
    }

    /// Creates a server with explicit configuration.
    pub fn with_config(dom: Dom, config: ServerConfig) -> Result<Self, NetError> {
        validate_server_config(&config)?;
        Ok(Self {
            dom,
            config,
            clients: BTreeMap::new(),
            next_client: 1,
            next_net: 1,
            net_ids: HashMap::new(),
            refs: HashMap::new(),
            pending: HashMap::new(),
            destroy_pending: Vec::new(),
            scope_dirty: true,
            dom_events: Vec::new(),
            events: Vec::new(),
            diagnostics: Vec::new(),
            ownership: HashMap::new(),
            pending_ownership: Vec::new(),
            memory_pressure: false,
            next_call: 1,
            session_counter: 1,
        })
    }

    /// The server's data model.
    pub fn dom(&self) -> &Dom {
        &self.dom
    }

    /// The server configuration.
    pub fn config(&self) -> &ServerConfig {
        &self.config
    }

    /// Replaces the streaming configuration and invalidates every scope.
    pub fn set_streaming(&mut self, streaming: StreamingConfig) -> Result<(), NetError> {
        validate_streaming(&streaming)?;
        self.config.streaming = streaming;
        self.scope_dirty = true;
        for slot in self.clients.values_mut() {
            slot.scope_dirty = true;
        }
        Ok(())
    }

    /// Reports whether the host is under memory pressure.
    pub fn set_memory_pressure(&mut self, pressure: bool) {
        if self.memory_pressure != pressure {
            self.memory_pressure = pressure;
            for slot in self.clients.values_mut() {
                slot.scope_dirty = true;
            }
        }
    }

    /// The net id the server assigned to an instance, if any.
    pub fn net_id(&self, instance: &Instance) -> Option<NetId> {
        let local = self.dom.instance(instance.referent())?;
        if local != *instance {
            return None;
        }
        self.net_ids.get(&instance.referent()).copied()
    }

    /// A wire value that references an authoritative instance.
    ///
    /// Assigns a net id when the instance does not have one yet, so a host can
    /// put the reference into a remote argument before the instance reaches
    /// the client.
    pub fn instance_value(&mut self, instance: &Instance) -> Result<NetValue, NetError> {
        let referent = self.local_ref(instance)?;
        Ok(NetValue::Instance(Some(self.ensure_net_id(referent)?)))
    }

    /// The authoritative instance behind a net id.
    pub fn instance(&self, id: NetId) -> Option<Instance> {
        self.refs
            .get(&id)
            .and_then(|referent| self.dom.instance(*referent))
    }

    /// The player associated with a client, by server handle.
    pub fn player_of(&self, client: ClientId) -> Option<Ref> {
        self.clients.get(&client).and_then(|slot| slot.player)
    }

    /// Accepts a new transport, optionally associated with a `Player`.
    pub fn connect(
        &mut self,
        transport: Box<dyn Transport>,
        player: Option<&Instance>,
    ) -> Result<ClientId, NetError> {
        if self.clients.len() >= self.config.max_clients {
            return Err(NetError::InvalidConfig("the server is full"));
        }
        let player = match player {
            Some(player) => {
                let referent = self.local_ref(player)?;
                if !classes::is_player(&player.class_name()) {
                    return Err(NetError::InvalidConfig(
                        "the player must be a Player instance",
                    ));
                }
                self.ensure_net_id(referent)?;
                self.ensure_player_gui(referent)?;
                Some(referent)
            }
            None => None,
        };
        let id = ClientId::allocate(self.next_client);
        self.next_client = self
            .next_client
            .checked_add(1)
            .ok_or(NetError::InvalidConfig("the client id space is exhausted"))?;
        self.clients
            .insert(id, ClientSlot::new(id, transport, player));
        Ok(id)
    }

    /// Creates the default `PlayerGui` container for a joining player when the
    /// host has not supplied one.
    ///
    /// `PlayerGui` is `NotCreatable`, so this uses the loader constructor
    /// rather than `Instance.new`. The container is parented before the client
    /// joins, so it is part of the initial snapshot and scoped to its owner.
    fn ensure_player_gui(&self, player: Ref) -> Result<(), NetError> {
        let Some(player) = self.dom.instance(player) else {
            return Err(NetError::ForeignInstance);
        };
        if player.find_first_child_of_class("PlayerGui").is_some() {
            return Ok(());
        }
        let gui = self.dom.create_for_load("PlayerGui")?;
        gui.set_parent(Some(&player))?;
        Ok(())
    }

    /// Disconnects a client from the server side.
    pub fn disconnect(&mut self, client: ClientId) -> Result<(), NetError> {
        let Some(mut slot) = self.clients.remove(&client) else {
            return Err(NetError::UnknownClient(client));
        };
        self.finish_disconnect(&mut slot, DisconnectReason::Local);
        Ok(())
    }

    /// Drains pending DOM occurrences. The host should dispatch them to its
    /// signal handlers; replication has already observed them.
    pub fn take_dom_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.dom_events)
    }

    /// Drains remote, connection and ownership events.
    pub fn take_events(&mut self) -> Vec<ServerEvent> {
        std::mem::take(&mut self.events)
    }

    /// Drains diagnostic messages, including queue-overflow reports.
    pub fn take_diagnostics(&mut self) -> Vec<String> {
        std::mem::take(&mut self.diagnostics)
    }

    /// Reads every buffered frame from every connection.
    pub fn receive(&mut self) -> Result<(), NetError> {
        let ids: Vec<ClientId> = self.clients.keys().copied().collect();
        for id in ids {
            let Some(mut slot) = self.clients.remove(&id) else {
                continue;
            };
            slot.intent_rate.refill();
            let mut disconnect = None;
            loop {
                match slot.transport.receive() {
                    Ok(Some(frame)) => match self.handle_frame(&mut slot, frame) {
                        FrameOutcome::Continue => {}
                        FrameOutcome::Disconnect(reason) => {
                            disconnect = Some(reason);
                            break;
                        }
                    },
                    Ok(None) => break,
                    Err(error) => {
                        disconnect = Some(DisconnectReason::Transport(error));
                        break;
                    }
                }
            }
            if disconnect.is_none() && !slot.transport.is_connected() {
                disconnect = Some(DisconnectReason::Closed);
            }
            match disconnect {
                Some(reason) => self.finish_disconnect(&mut slot, reason),
                None => {
                    self.clients.insert(id, slot);
                }
            }
        }
        Ok(())
    }

    /// Advances one send phase: observes DOM changes and sends everything
    /// queued for every client.
    pub fn send(&mut self) -> Result<(), NetError> {
        self.observe_dom_events();
        let ids: Vec<ClientId> = self.clients.keys().copied().collect();
        for id in ids {
            let Some(mut slot) = self.clients.remove(&id) else {
                continue;
            };
            let result = self.send_to_client(&mut slot);
            self.clients.insert(id, slot);
            if let Err(error) = result {
                if let Some(mut slot) = self.clients.remove(&id) {
                    let reason = match &error {
                        NetError::Protocol(protocol) => {
                            DisconnectReason::Protocol(protocol.clone())
                        }
                        NetError::Transport(transport) => {
                            DisconnectReason::Transport(transport.clone())
                        }
                        _ => DisconnectReason::Local,
                    };
                    self.finish_disconnect(&mut slot, reason);
                }
                return Err(error);
            }
        }
        self.pending.clear();
        self.scope_dirty = false;
        self.pending_ownership.clear();
        self.cleanup_destroyed();
        Ok(())
    }

    /// One request/response pump used by tests: receive, then send.
    pub fn pump(&mut self) -> Result<(), NetError> {
        self.receive()?;
        self.send()
    }

    /// Sends a reliable remote event to one client.
    ///
    /// Returns an error when the payload exceeds the reliable limit. A remote
    /// the client has not received is discarded with a diagnostic.
    pub fn fire_client(
        &mut self,
        client: ClientId,
        remote: &Instance,
        args: RemoteArgs,
    ) -> Result<(), NetError> {
        self.fire(client, remote, args, true)
    }

    /// Sends a reliable remote event to every connected client.
    pub fn fire_all_clients(
        &mut self,
        remote: &Instance,
        args: RemoteArgs,
    ) -> Result<(), NetError> {
        let ids: Vec<ClientId> = self.clients.keys().copied().collect();
        for id in ids {
            self.fire_client(id, remote, args.clone())?;
        }
        Ok(())
    }

    /// Sends an unreliable remote event to one client.
    ///
    /// An oversized payload is dropped silently, as the replication spec
    /// requires.
    pub fn fire_client_unreliable(
        &mut self,
        client: ClientId,
        remote: &Instance,
        args: RemoteArgs,
    ) -> Result<(), NetError> {
        self.fire(client, remote, args, false)
    }

    /// Sends an unreliable remote event to every connected client.
    pub fn fire_all_clients_unreliable(
        &mut self,
        remote: &Instance,
        args: RemoteArgs,
    ) -> Result<(), NetError> {
        let ids: Vec<ClientId> = self.clients.keys().copied().collect();
        for id in ids {
            self.fire_client_unreliable(id, remote, args.clone())?;
        }
        Ok(())
    }

    fn fire(
        &mut self,
        client: ClientId,
        remote: &Instance,
        args: RemoteArgs,
        reliable: bool,
    ) -> Result<(), NetError> {
        let referent = self.local_ref(remote)?;
        let class = remote.class_name();
        let expected = if reliable {
            "RemoteEvent"
        } else {
            "UnreliableRemoteEvent"
        };
        if class != expected {
            return Err(NetError::InvalidState(
                "the remote instance has the wrong class for this method",
            ));
        }
        let minor = self
            .clients
            .get(&client)
            .map_or(PROTOCOL_MINOR, |slot| slot.minor);
        let size = payload_size(&args, minor)?;
        if reliable {
            if size > crate::MAX_RELIABLE_PAYLOAD {
                return Err(NetError::MessageTooLarge {
                    limit: crate::MAX_RELIABLE_PAYLOAD,
                    size,
                });
            }
        } else if size > crate::MAX_UNRELIABLE_PAYLOAD {
            self.diagnostics.push(format!(
                "unreliable remote event dropped: {size} bytes exceeds {}",
                crate::MAX_UNRELIABLE_PAYLOAD
            ));
            return Ok(());
        }
        let Some(slot) = self.clients.get_mut(&client) else {
            return Err(NetError::UnknownClient(client));
        };
        let Some(net_id) = slot.known.get(&referent).copied() else {
            self.diagnostics.push(format!(
                "remote event discarded: {client} has no replica for the remote"
            ));
            return Ok(());
        };
        slot.outbound_remotes.push_back(OutboundRemote {
            remote: net_id,
            reliable,
            args,
        });
        Ok(())
    }

    /// Invokes a remote function on one client.
    pub fn invoke_client(
        &mut self,
        client: ClientId,
        remote: &Instance,
        args: RemoteArgs,
    ) -> Result<CallId, NetError> {
        let referent = self.local_ref(remote)?;
        if !classes::is_remote_function(&remote.class_name()) {
            return Err(NetError::InvalidState(
                "the instance is not a RemoteFunction",
            ));
        }
        let minor = self
            .clients
            .get(&client)
            .map_or(PROTOCOL_MINOR, |slot| slot.minor);
        let size = payload_size(&args, minor)?;
        if size > crate::MAX_RELIABLE_PAYLOAD {
            return Err(NetError::MessageTooLarge {
                limit: crate::MAX_RELIABLE_PAYLOAD,
                size,
            });
        }
        let call = CallId::new(self.next_call);
        self.next_call = self.next_call.saturating_add(1);
        let slot = self
            .clients
            .get_mut(&client)
            .ok_or(NetError::UnknownClient(client))?;
        let Some(net_id) = slot.known.get(&referent).copied() else {
            self.diagnostics.push(format!(
                "remote function discarded: {client} has no replica for the remote"
            ));
            return Ok(call);
        };
        slot.outbound_functions.push_back(OutboundFunction {
            message: Message::RemoteFunctionInvoke {
                call,
                remote: net_id,
                args: args.values.clone(),
            },
            graph: args.graph,
        });
        slot.outstanding_calls.insert(call, referent);
        Ok(call)
    }

    /// Answers a client's remote-function invocation.
    pub fn respond_to_invocation(
        &mut self,
        client: ClientId,
        call: CallId,
        result: Result<RemoteArgs, String>,
    ) -> Result<(), NetError> {
        let (result, graph) = match result {
            Ok(args) => {
                let minor = self
                    .clients
                    .get(&client)
                    .map_or(PROTOCOL_MINOR, |slot| slot.minor);
                let size = payload_size(&args, minor)?;
                if size > crate::MAX_RELIABLE_PAYLOAD {
                    return Err(NetError::MessageTooLarge {
                        limit: crate::MAX_RELIABLE_PAYLOAD,
                        size,
                    });
                }
                (Ok(args.values), args.graph)
            }
            Err(detail) => (Err(detail), NetGraph::new()),
        };
        let slot = self
            .clients
            .get_mut(&client)
            .ok_or(NetError::UnknownClient(client))?;
        slot.outbound_functions.push_back(OutboundFunction {
            message: Message::RemoteFunctionResult { call, result },
            graph,
        });
        Ok(())
    }

    /// Marks whether a remote function has a callback on the server.
    ///
    /// Registering one drains the invocations that arrived while it was
    /// missing, in arrival order per sender.
    pub fn set_function_ready(&mut self, remote: &Instance, ready: bool) -> Result<(), NetError> {
        let referent = self.local_ref(remote)?;
        if !classes::is_remote_function(&remote.class_name()) {
            return Err(NetError::InvalidState(
                "the instance is not a RemoteFunction",
            ));
        }
        let net_id = self.ensure_net_id(referent)?;
        let mut drained = Vec::new();
        let refs = &self.refs;
        for slot in self.clients.values_mut() {
            if ready {
                slot.function_ready.insert(net_id);
                if let Some(mut queue) = slot.invocation_queues.remove(&net_id) {
                    while let Some(mut invocation) = queue.pop_front() {
                        let known = &slot.known;
                        resolve_instance_refs(&mut invocation.args, &|id| {
                            refs.get(&id)
                                .is_some_and(|referent| known.contains_key(referent))
                        });
                        drained.push(ServerEvent::RemoteFunctionInvocation {
                            client: invocation.client,
                            call: invocation.call,
                            remote: referent,
                            args: invocation.args,
                        });
                    }
                }
            } else {
                slot.function_ready.remove(&net_id);
            }
        }
        self.events.extend(drained);
        Ok(())
    }

    /// Registers a server handler for a remote event.
    pub fn connect_remote_event(
        &mut self,
        remote: &Instance,
    ) -> Result<RemoteConnection, NetError> {
        let referent = self.local_ref(remote)?;
        if !classes::is_remote_event(&remote.class_name()) {
            return Err(NetError::InvalidState("the instance is not a remote event"));
        }
        let net_id = self.ensure_net_id(referent)?;
        let mut drained = Vec::new();
        let refs = &self.refs;
        for slot in self.clients.values_mut() {
            slot.event_handlers.insert(net_id);
            let keys: Vec<(NetId, ClientId)> = slot
                .event_queues
                .keys()
                .filter(|(remote, _)| *remote == net_id)
                .copied()
                .collect();
            let mut keys = keys;
            keys.sort();
            for key in keys {
                if let Some(mut queue) = slot.event_queues.remove(&key) {
                    while let Some(mut args) = queue.pop_front() {
                        let known = &slot.known;
                        resolve_instance_refs(&mut args, &|id| {
                            refs.get(&id)
                                .is_some_and(|referent| known.contains_key(referent))
                        });
                        drained.push(ServerEvent::RemoteEvent {
                            client: key.1,
                            remote: referent,
                            reliable: true,
                            args,
                        });
                    }
                }
            }
        }
        self.events.extend(drained);
        Ok(RemoteConnection { net_id })
    }

    /// Removes a server handler for a remote event.
    pub fn disconnect_remote_event(&mut self, connection: RemoteConnection) {
        for slot in self.clients.values_mut() {
            slot.event_handlers.remove(&connection.net_id);
        }
    }

    /// Sets a client's replication focus.
    pub fn set_replication_focus(
        &mut self,
        client: ClientId,
        focus: Vector3,
    ) -> Result<(), NetError> {
        let slot = self
            .clients
            .get_mut(&client)
            .ok_or(NetError::UnknownClient(client))?;
        slot.focus = Some(focus);
        slot.scope_dirty = true;
        Ok(())
    }

    /// Sets a client's replication focus from an instance's position.
    pub fn set_replication_focus_instance(
        &mut self,
        client: ClientId,
        instance: &Instance,
    ) -> Result<(), NetError> {
        self.local_ref(instance)?;
        let position = self
            .position_of(instance.referent())
            .ok_or(NetError::InvalidState("the focus instance has no position"))?;
        self.set_replication_focus(client, position)
    }

    /// Makes a model persistent for one client.
    pub fn add_persistent_player(
        &mut self,
        model: &Instance,
        client: ClientId,
    ) -> Result<(), NetError> {
        let referent = self.local_ref(model)?;
        let slot = self
            .clients
            .get_mut(&client)
            .ok_or(NetError::UnknownClient(client))?;
        slot.persistent_models.insert(referent);
        slot.scope_dirty = true;
        Ok(())
    }

    /// Removes a model's persistent registration for one client.
    pub fn remove_persistent_player(
        &mut self,
        model: &Instance,
        client: ClientId,
    ) -> Result<(), NetError> {
        let referent = self.local_ref(model)?;
        let slot = self
            .clients
            .get_mut(&client)
            .ok_or(NetError::UnknownClient(client))?;
        slot.persistent_models.remove(&referent);
        slot.scope_dirty = true;
        Ok(())
    }

    /// Makes one client the network owner of a part's assembly.
    pub fn set_network_owner(
        &mut self,
        part: &Instance,
        owner: Option<ClientId>,
    ) -> Result<(), NetError> {
        if let Some(owner) = owner
            && !self.clients.contains_key(&owner)
        {
            return Err(NetError::UnknownClient(owner));
        }
        self.assign_ownership(
            part,
            OwnershipState {
                owner,
                automatic: false,
            },
        )
    }

    /// Returns a part to automatic network ownership.
    pub fn set_network_ownership_auto(&mut self, part: &Instance) -> Result<(), NetError> {
        self.assign_ownership(
            part,
            OwnershipState {
                owner: None,
                automatic: true,
            },
        )
    }

    /// The current owner of a part, or `None` when the server owns it.
    pub fn network_owner(&self, part: &Instance) -> Option<ClientId> {
        self.ownership
            .get(&part.referent())
            .and_then(|state| state.owner)
    }

    /// Whether a part uses automatic network ownership.
    pub fn network_ownership_auto(&self, part: &Instance) -> bool {
        self.ownership
            .get(&part.referent())
            .is_none_or(|state| state.automatic)
    }

    fn finish_disconnect(&mut self, slot: &mut ClientSlot, reason: DisconnectReason) {
        slot.phase = Phase::Closed;
        slot.transport.close();
        self.events.push(ServerEvent::ClientDisconnected {
            client: slot.id,
            reason,
        });
        let released: Vec<Ref> = self
            .ownership
            .iter()
            .filter(|(_, state)| state.owner == Some(slot.id))
            .map(|(referent, _)| *referent)
            .collect();
        for referent in released {
            self.ownership.insert(
                referent,
                OwnershipState {
                    owner: None,
                    automatic: true,
                },
            );
            if !self.pending_ownership.contains(&referent) {
                self.pending_ownership.push(referent);
            }
        }
    }

    fn assign_ownership(&mut self, part: &Instance, state: OwnershipState) -> Result<(), NetError> {
        let referent = self.local_ref(part)?;
        if !classes::is_base_part(&part.class_name()) {
            return Err(NetError::NotOwnable("not a BasePart"));
        }
        if matches!(
            part.get_property("Anchored"),
            Some(rbx_variant::Variant::Bool(true))
        ) {
            return Err(NetError::NotOwnable("Anchored parts cannot be owned"));
        }
        if !self.in_workspace(referent) {
            return Err(NetError::NotOwnable("the part is not in Workspace"));
        }
        let current = self
            .ownership
            .get(&referent)
            .copied()
            .unwrap_or(OwnershipState {
                owner: None,
                automatic: true,
            });
        if current == state {
            return Ok(());
        }
        self.ownership.insert(referent, state);
        if !self.pending_ownership.contains(&referent) {
            self.pending_ownership.push(referent);
        }
        Ok(())
    }

    fn local_ref(&self, instance: &Instance) -> Result<Ref, NetError> {
        let local = self
            .dom
            .instance(instance.referent())
            .ok_or(NetError::ForeignInstance)?;
        if local != *instance {
            return Err(NetError::ForeignInstance);
        }
        Ok(instance.referent())
    }

    fn ensure_net_id(&mut self, referent: Ref) -> Result<NetId, NetError> {
        if let Some(id) = self.net_ids.get(&referent) {
            return Ok(*id);
        }
        let id = NetId::new(self.next_net)
            .ok_or(NetError::InvalidState("the net id space is exhausted"))?;
        self.next_net = self
            .next_net
            .checked_add(1)
            .ok_or(NetError::InvalidState("the net id space is exhausted"))?;
        self.net_ids.insert(referent, id);
        self.refs.insert(id, referent);
        Ok(id)
    }

    fn in_workspace(&self, referent: Ref) -> bool {
        let mut current = Some(referent);
        while let Some(id) = current {
            let Some(instance) = self.dom.instance(id) else {
                return false;
            };
            if classes::is_workspace(&instance.class_name()) {
                return true;
            }
            current = instance.parent().map(|parent| parent.referent());
        }
        false
    }

    fn position_of(&self, referent: Ref) -> Option<Vector3> {
        let instance = self.dom.instance(referent)?;
        if let Some(rbx_variant::Variant::CFrame(frame)) = instance.get_property("CFrame") {
            return Some(frame.position());
        }
        if let Some(rbx_variant::Variant::Vector3(position)) = instance.get_property("Position") {
            return Some(position);
        }
        None
    }

    // -- event observation ---------------------------------------------------

    fn observe_dom_events(&mut self) {
        let events = self.dom.drain_events();
        for event in &events {
            if matches!(
                event.signal().kind(),
                SignalKind::TagInstanceAdded(_) | SignalKind::TagInstanceRemoved(_)
            ) {
                if let EventArgs::Instance(instance) = event.args() {
                    self.pending.entry(*instance).or_default().tags = true;
                }
                continue;
            }
            let SignalTarget::Instance { referent, .. } = event.signal().target() else {
                continue;
            };
            let referent = *referent;
            match event.signal().kind() {
                SignalKind::PropertyChanged(name) => {
                    self.note_property_changed(referent, name);
                }
                SignalKind::Changed => {
                    if let EventArgs::Changed(name) = event.args() {
                        self.note_property_changed(referent, name);
                    }
                }
                SignalKind::AttributeChangedSignal(_) => {
                    if let SignalKind::AttributeChangedSignal(name) = event.signal().kind() {
                        self.pending
                            .entry(referent)
                            .or_default()
                            .attributes
                            .insert(name.clone());
                    }
                }
                SignalKind::AttributeChanged => {
                    if let EventArgs::AttributeChanged(name) = event.args() {
                        self.pending
                            .entry(referent)
                            .or_default()
                            .attributes
                            .insert(name.clone());
                    }
                }
                SignalKind::ChildAdded
                | SignalKind::ChildRemoved
                | SignalKind::DescendantAdded
                | SignalKind::DescendantRemoving
                | SignalKind::AncestryChanged
                | SignalKind::ServiceAdded => {
                    self.scope_dirty = true;
                }
                SignalKind::Destroying => {
                    self.destroy_pending.push(referent);
                }
                _ => {}
            }
        }
        self.dom_events.extend(events);
    }

    fn note_property_changed(&mut self, referent: Ref, name: &str) {
        if name == "Parent" {
            self.scope_dirty = true;
            return;
        }
        self.pending
            .entry(referent)
            .or_default()
            .properties
            .insert(name.to_owned());
        if matches!(name, "CFrame" | "Position") {
            self.scope_dirty = true;
        }
    }

    fn cleanup_destroyed(&mut self) {
        let destroyed = std::mem::take(&mut self.destroy_pending);
        for referent in destroyed {
            if let Some(id) = self.net_ids.remove(&referent) {
                self.refs.remove(&id);
                for slot in self.clients.values_mut() {
                    slot.event_handlers.remove(&id);
                    slot.function_ready.remove(&id);
                    slot.event_queues.retain(|(remote, _), _| *remote != id);
                    slot.invocation_queues.remove(&id);
                    slot.outstanding_calls
                        .retain(|_, remote| *remote != referent);
                }
            }
            self.ownership.remove(&referent);
            self.pending.remove(&referent);
        }
    }

    // -- frame handling ------------------------------------------------------

    fn handle_frame(&mut self, slot: &mut ClientSlot, frame: ReceivedFrame) -> FrameOutcome {
        let reliability = frame.reliability();
        let bytes = frame.into_bytes();
        let frame = match decode_frame(&bytes) {
            Ok(frame) => frame,
            Err(error) => return FrameOutcome::Disconnect(DisconnectReason::Protocol(error)),
        };
        if frame.lane.reliability() != reliability {
            return FrameOutcome::Disconnect(DisconnectReason::Protocol(
                ProtocolError::LaneReliabilityMismatch {
                    lane: frame.lane,
                    reliability,
                },
            ));
        }
        let minor = if slot.handshaken {
            slot.minor
        } else {
            // The negotiated minor is not known before the hello; a hello
            // carries no values and every other pre-handshake message is a
            // protocol violation.
            PROTOCOL_MINOR
        };
        let (message, graph) = match decode_message_minor(frame.payload, minor) {
            Ok(decoded) => decoded,
            Err(error) => {
                return FrameOutcome::Disconnect(DisconnectReason::Protocol(
                    ProtocolError::MalformedMessage(error),
                ));
            }
        };
        if message.lane() != frame.lane {
            return FrameOutcome::Disconnect(DisconnectReason::Protocol(
                ProtocolError::WrongLane {
                    expected: message.lane(),
                    actual: frame.lane,
                },
            ));
        }
        if !slot.handshaken {
            return self.handle_handshake(slot, message);
        }
        match message {
            Message::ClientHello { .. } => FrameOutcome::Disconnect(DisconnectReason::Protocol(
                ProtocolError::AlreadyHandshaken,
            )),
            Message::ServerWelcome { .. }
            | Message::ServerReject { .. }
            | Message::SnapshotComplete => FrameOutcome::Disconnect(DisconnectReason::Protocol(
                ProtocolError::InvalidHandshake("the client sent a server-only message"),
            )),
            Message::Replication(_) => FrameOutcome::Disconnect(DisconnectReason::Protocol(
                ProtocolError::UnexpectedMessage("the client sent replication state"),
            )),
            Message::RemoteEvent { remote, args } => {
                self.handle_inbound_event(slot, remote, args, graph, true);
                FrameOutcome::Continue
            }
            Message::UnreliableEvent { remote, args } => {
                self.handle_inbound_event(slot, remote, args, graph, false);
                FrameOutcome::Continue
            }
            Message::CharacterIntent(intent) => {
                if slot.minor < CHARACTER_INTENT_MINOR {
                    FrameOutcome::Disconnect(DisconnectReason::Protocol(
                        ProtocolError::UnexpectedMessage(
                            "the client sent a character intent the negotiated minor does not carry",
                        ),
                    ))
                } else {
                    self.handle_character_intent(slot, intent);
                    FrameOutcome::Continue
                }
            }
            Message::RemoteFunctionInvoke { call, remote, args } => {
                self.handle_inbound_invocation(slot, call, remote, args, graph);
                FrameOutcome::Continue
            }
            Message::RemoteFunctionResult { call, result } => {
                self.handle_inbound_result(slot, call, result, graph);
                FrameOutcome::Continue
            }
        }
    }

    fn handle_handshake(&mut self, slot: &mut ClientSlot, message: Message) -> FrameOutcome {
        let Message::ClientHello { version, .. } = message else {
            return FrameOutcome::Disconnect(DisconnectReason::Protocol(
                ProtocolError::ExpectedHello,
            ));
        };
        let negotiated = match ProtocolVersion::negotiate(PROTOCOL_VERSION, version) {
            Ok(negotiated) => negotiated,
            Err(error) => {
                let reject = Message::ServerReject {
                    code: RejectCode::IncompatibleVersion,
                    detail: format!("server protocol is {PROTOCOL_VERSION}"),
                };
                let _ = send_control(&mut *slot.transport, &reject);
                return FrameOutcome::Disconnect(DisconnectReason::Protocol(error));
            }
        };
        let player = slot
            .player
            .and_then(|referent| self.net_ids.get(&referent).copied());
        let session = self.session_counter;
        self.session_counter = self.session_counter.saturating_add(1);
        slot.welcome = Some(Message::ServerWelcome {
            version: negotiated,
            session,
            client: slot.id.get(),
            player,
        });
        slot.handshaken = true;
        slot.minor = negotiated.minor;
        slot.phase = Phase::Active;
        self.events.push(ServerEvent::ClientConnected {
            client: slot.id,
            player,
        });
        FrameOutcome::Continue
    }

    /// Validates one client character intent and resolves its target.
    ///
    /// The sequence, rate, magnitude and ownership checks happen here so the
    /// host only ever sees an intent that names the sender's own `Humanoid`
    /// with finite, clamped values.
    fn handle_character_intent(&mut self, slot: &mut ClientSlot, intent: CharacterIntent) {
        if !slot.intent_rate.try_take() {
            self.diagnostics
                .push("character intent discarded: rate limit".to_owned());
            return;
        }
        if slot
            .last_intent_sequence
            .is_some_and(|last| intent.sequence <= last)
        {
            return;
        }
        let Some(player) = slot.player else {
            self.diagnostics
                .push("character intent discarded: the session has no player".to_owned());
            return;
        };
        let Some(player_instance) = self.dom.instance(player) else {
            self.diagnostics
                .push("character intent discarded: the player was destroyed".to_owned());
            return;
        };
        let Some(Variant::Ref(Some(character))) = player_instance.get_property("Character") else {
            self.diagnostics
                .push("character intent discarded: the player has no character".to_owned());
            return;
        };
        let Some(character_instance) = self.dom.instance(character) else {
            self.diagnostics
                .push("character intent discarded: the character was destroyed".to_owned());
            return;
        };
        let Some(humanoid) = character_instance.find_first_child_of_class("Humanoid") else {
            self.diagnostics
                .push("character intent discarded: the character has no Humanoid".to_owned());
            return;
        };

        let [x, y, z] = intent.movement;
        let mut movement = if x.is_finite() && y.is_finite() && z.is_finite() {
            Vector3::new(x, y, z)
        } else {
            Vector3::ZERO
        };
        let length = movement.magnitude();
        if length > 1.0 {
            movement = movement * (1.0 / length);
        } else if !length.is_finite() {
            movement = Vector3::ZERO;
        }
        let root_yaw = match intent.rotation {
            CharacterRotation::CameraRelative => intent.root_yaw.and_then(|yaw| {
                if yaw.is_finite() {
                    let turn = std::f32::consts::TAU;
                    Some((yaw + std::f32::consts::PI).rem_euclid(turn) - std::f32::consts::PI)
                } else {
                    None
                }
            }),
            CharacterRotation::MovementRelative => None,
        };
        slot.last_intent_sequence = Some(intent.sequence);
        self.events.push(ServerEvent::CharacterIntent {
            client: slot.id,
            humanoid: humanoid.referent(),
            intent: CharacterIntent {
                sequence: intent.sequence,
                movement: [movement.x, movement.y, movement.z],
                jump: intent.jump,
                rotation: intent.rotation,
                root_yaw,
            },
        });
    }

    fn handle_inbound_event(
        &mut self,
        slot: &mut ClientSlot,
        remote: NetId,
        mut args: Vec<NetValue>,
        graph: NetGraph,
        reliable: bool,
    ) {
        let Some(referent) = self.refs.get(&remote).copied() else {
            self.diagnostics.push(format!(
                "remote event discarded: no instance for net id {remote}"
            ));
            return;
        };
        if !slot.known.contains_key(&referent) {
            self.diagnostics.push(format!(
                "remote event discarded: the client has no replica for net id {remote}"
            ));
            return;
        }
        let Some(instance) = self.dom.instance(referent) else {
            return;
        };
        let expected = if reliable {
            "RemoteEvent"
        } else {
            "UnreliableRemoteEvent"
        };
        if instance.class_name() != expected {
            self.discard(slot.id, DiscardReason::WrongClass);
            return;
        }
        let mut resolved = RemoteArgs {
            graph,
            values: std::mem::take(&mut args),
        };
        match payload_size(&resolved, slot.minor) {
            Ok(size) if size > limit_for(reliable) => {
                self.discard(slot.id, DiscardReason::TooLarge);
                return;
            }
            Ok(_) => {}
            Err(_) => {
                self.discard(slot.id, DiscardReason::TooLarge);
                return;
            }
        }
        if slot.event_handlers.contains(&remote) {
            let refs = &self.refs;
            let known = &slot.known;
            resolve_instance_refs(&mut resolved, &|id| {
                refs.get(&id)
                    .is_some_and(|referent| known.contains_key(referent))
            });
            self.events.push(ServerEvent::RemoteEvent {
                client: slot.id,
                remote: referent,
                reliable,
                args: resolved,
            });
        } else if !reliable {
            self.discard(slot.id, DiscardReason::NoHandler);
        } else {
            let key = (remote, slot.id);
            let size = resolved.encoded_len_for(slot.minor).unwrap_or(0);
            let queue = slot.event_queues.entry(key).or_default();
            if !queue.push(resolved, size) {
                self.discard(slot.id, DiscardReason::QueueFull);
            }
        }
    }

    fn handle_inbound_invocation(
        &mut self,
        slot: &mut ClientSlot,
        call: CallId,
        remote: NetId,
        args: Vec<NetValue>,
        graph: NetGraph,
    ) {
        let Some(referent) = self.refs.get(&remote).copied() else {
            self.discard(slot.id, DiscardReason::NoReplica);
            return;
        };
        if !slot.known.contains_key(&referent) {
            self.discard(slot.id, DiscardReason::NoReplica);
            return;
        }
        let Some(instance) = self.dom.instance(referent) else {
            return;
        };
        if !classes::is_remote_function(&instance.class_name()) {
            self.discard(slot.id, DiscardReason::WrongClass);
            return;
        }
        let mut resolved = RemoteArgs {
            graph,
            values: args,
        };
        if resolved
            .encoded_len_for(slot.minor)
            .map(|size| size > crate::MAX_RELIABLE_PAYLOAD)
            .unwrap_or(true)
        {
            self.discard(slot.id, DiscardReason::TooLarge);
            return;
        }
        if slot.function_ready.contains(&remote) {
            let refs = &self.refs;
            let known = &slot.known;
            resolve_instance_refs(&mut resolved, &|id| {
                refs.get(&id)
                    .is_some_and(|referent| known.contains_key(referent))
            });
            self.events.push(ServerEvent::RemoteFunctionInvocation {
                client: slot.id,
                call,
                remote: referent,
                args: resolved,
            });
        } else {
            let size = resolved.encoded_len_for(slot.minor).unwrap_or(0);
            let queue = slot.invocation_queues.entry(remote).or_default();
            if !queue.push(
                QueuedInvocation {
                    client: slot.id,
                    call,
                    args: resolved,
                },
                size,
            ) {
                self.discard(slot.id, DiscardReason::QueueFull);
            }
        }
    }

    fn handle_inbound_result(
        &mut self,
        slot: &mut ClientSlot,
        call: CallId,
        result: Result<Vec<NetValue>, String>,
        graph: NetGraph,
    ) {
        if slot.outstanding_calls.remove(&call).is_none() {
            self.discard(slot.id, DiscardReason::UnknownCall);
            return;
        }
        let result = match result {
            Ok(values) => {
                let mut args = RemoteArgs { graph, values };
                if args
                    .encoded_len_for(slot.minor)
                    .map(|size| size > crate::MAX_RELIABLE_PAYLOAD)
                    .unwrap_or(true)
                {
                    self.discard(slot.id, DiscardReason::TooLarge);
                    return;
                }
                let refs = &self.refs;
                let known = &slot.known;
                resolve_instance_refs(&mut args, &|id| {
                    refs.get(&id)
                        .is_some_and(|referent| known.contains_key(referent))
                });
                Ok(args)
            }
            Err(detail) => Err(detail),
        };
        self.events.push(ServerEvent::RemoteFunctionResult {
            client: slot.id,
            call,
            result,
        });
    }

    fn discard(&mut self, client: ClientId, reason: DiscardReason) {
        self.diagnostics.push(format!(
            "remote event invocation discarded: {reason} ({client})"
        ));
    }

    // -- send phase ----------------------------------------------------------

    fn send_to_client(&mut self, slot: &mut ClientSlot) -> Result<(), NetError> {
        if slot.phase != Phase::Active {
            return Ok(());
        }
        if let Some(welcome) = slot.welcome.take() {
            send_control(&mut *slot.transport, &welcome)?;
        }
        let (ops, initial) = self.build_client_ops(slot)?;
        for payload in encode_replication_frames_minor(&NetGraph::new(), &ops, slot.minor)? {
            let frame = encode_frame(Lane::Replication, &payload)?;
            slot.transport
                .send(Reliability::ReliableOrdered, &frame)
                .map_err(NetError::Transport)?;
        }
        if initial {
            send_control(&mut *slot.transport, &Message::SnapshotComplete)?;
            slot.snapshot_sent = true;
            // Persistent models are delivered after the initial snapshot, so
            // the next pass must recompute scope.
            slot.scope_dirty = true;
        }
        while let Some(remote) = slot.outbound_remotes.pop_front() {
            let message = if remote.reliable {
                Message::RemoteEvent {
                    remote: remote.remote,
                    args: remote.args.values,
                }
            } else {
                Message::UnreliableEvent {
                    remote: remote.remote,
                    args: remote.args.values,
                }
            };
            let lane = if remote.reliable {
                Lane::Event
            } else {
                Lane::Unreliable
            };
            let payload = encode_message_minor(&message, &remote.args.graph, slot.minor)?;
            let frame = encode_frame(lane, &payload)?;
            slot.transport
                .send(lane.reliability(), &frame)
                .map_err(NetError::Transport)?;
        }
        while let Some(function) = slot.outbound_functions.pop_front() {
            let payload = encode_message_minor(&function.message, &function.graph, slot.minor)?;
            let frame = encode_frame(Lane::Function, &payload)?;
            slot.transport
                .send(Reliability::ReliableOrdered, &frame)
                .map_err(NetError::Transport)?;
        }
        Ok(())
    }

    fn build_client_ops(
        &mut self,
        slot: &mut ClientSlot,
    ) -> Result<(Vec<ReplicationOp>, bool), NetError> {
        let mut ops = Vec::new();
        let destroy_ids: Vec<NetId> = self
            .destroy_pending
            .iter()
            .filter(|referent| slot.known.contains_key(referent))
            .filter_map(|referent| self.net_ids.get(referent).copied())
            .collect();
        if !destroy_ids.is_empty() {
            ops.push(ReplicationOp::Destroy {
                ids: destroy_ids.clone(),
            });
            for referent in &self.destroy_pending {
                slot.known.remove(referent);
                slot.attached.remove(referent);
                slot.sent_parent.remove(referent);
            }
            slot.attached_order
                .retain(|referent| !self.destroy_pending.contains(referent));
        }
        let recompute = slot.scope_dirty || self.scope_dirty;
        let (desired_order, desired_parents) = if recompute {
            self.desired_scope(slot)
        } else {
            (slot.attached_order.clone(), slot.sent_parent.clone())
        };
        for referent in &desired_order {
            self.ensure_net_id(*referent)?;
        }
        let desired_set: HashSet<Ref> = desired_order.iter().copied().collect();
        let old_attached = slot.attached.clone();
        let old_parents = slot.sent_parent.clone();
        let mut created = HashSet::new();
        let mut resynced = HashSet::new();
        let mut created_ownership = Vec::new();
        if recompute {
            let mut detach_roots = Vec::new();
            let root = self.dom.root().referent();
            for referent in &old_attached {
                if desired_set.contains(referent) {
                    continue;
                }
                let parent = self.parent_of(*referent);
                let boundary = match parent {
                    Some(parent) if parent == root => true,
                    Some(parent) => {
                        !(old_attached.contains(&parent) && !desired_set.contains(&parent))
                    }
                    None => true,
                };
                if boundary {
                    detach_roots.push(*referent);
                }
            }
            detach_roots.sort();
            if !detach_roots.is_empty() {
                let pending: Vec<ReplicationOp> = detach_roots
                    .iter()
                    .filter_map(|referent| {
                        self.net_ids
                            .get(referent)
                            .map(|id| ReplicationOp::Reparent {
                                id: *id,
                                parent: ParentRef::Detached,
                            })
                    })
                    .collect();
                ops.extend(pending);
            }
            for referent in &desired_order {
                let id = self.net_ids[referent];
                if !slot.known.contains_key(referent) {
                    let class = self
                        .dom
                        .instance(*referent)
                        .map(|instance| instance.class_name())
                        .ok_or(NetError::NoNetId(*referent))?;
                    let state = self.full_state(*referent)?;
                    let parent = self.wire_parent(desired_parents[referent])?;
                    ops.push(ReplicationOp::Create {
                        id,
                        class,
                        parent,
                        state,
                    });
                    created.insert(*referent);
                    if let Some(state) = self.ownership.get(referent) {
                        created_ownership.push((id, *state));
                    }
                } else if !old_attached.contains(referent) {
                    let state = self.full_state(*referent)?;
                    ops.push(ReplicationOp::Resync { id, state });
                    resynced.insert(*referent);
                }
            }
        }
        let mut dirty_refs: Vec<Ref> = self
            .pending
            .keys()
            .filter(|referent| desired_set.contains(referent))
            .filter(|referent| old_attached.contains(referent))
            .filter(|referent| !created.contains(referent) && !resynced.contains(referent))
            .copied()
            .collect();
        dirty_refs.sort();
        for referent in dirty_refs {
            let Some(pending) = self.pending.get(&referent) else {
                continue;
            };
            let Some(id) = self.net_ids.get(&referent).copied() else {
                continue;
            };
            if !pending.properties.is_empty() {
                let Some(instance) = self.dom.instance(referent) else {
                    continue;
                };
                let class = instance.class_name();
                let stored = instance.properties();
                for name in &pending.properties {
                    if classes::property_not_replicated(&class, name) {
                        continue;
                    }
                    if let Some(value) =
                        property_wire_value(&instance, name, &stored, &|referent| {
                            self.net_ids.get(&referent).copied()
                        })
                    {
                        ops.push(ReplicationOp::SetProperty {
                            id,
                            name: name.clone(),
                            value,
                        });
                    }
                }
                if pending.attributes.is_empty() && !pending.tags {
                    continue;
                }
                let attributes = instance.attributes();
                for name in &pending.attributes {
                    let value = attributes.get(name).and_then(|value| {
                        NetValue::from_variant(value, None, &|referent| {
                            self.net_ids.get(&referent).copied()
                        })
                    });
                    ops.push(ReplicationOp::SetAttribute {
                        id,
                        name: name.clone(),
                        value,
                    });
                }
                if pending.tags {
                    ops.push(ReplicationOp::SetTags {
                        id,
                        tags: sorted_tags(&instance),
                    });
                }
            } else {
                let Some(instance) = self.dom.instance(referent) else {
                    continue;
                };
                if !pending.attributes.is_empty() {
                    let attributes = instance.attributes();
                    for name in &pending.attributes {
                        let value = attributes.get(name).and_then(|value| {
                            NetValue::from_variant(value, None, &|referent| {
                                self.net_ids.get(&referent).copied()
                            })
                        });
                        ops.push(ReplicationOp::SetAttribute {
                            id,
                            name: name.clone(),
                            value,
                        });
                    }
                }
                if pending.tags {
                    ops.push(ReplicationOp::SetTags {
                        id,
                        tags: sorted_tags(&instance),
                    });
                }
            }
        }
        if recompute {
            for referent in &desired_order {
                if created.contains(referent) {
                    continue;
                }
                let desired_parent = desired_parents[referent];
                let parent = self.wire_parent(desired_parent)?;
                let needs_reparent = !old_attached.contains(referent)
                    || old_parents.get(referent).copied().flatten() != desired_parent;
                if needs_reparent {
                    ops.push(ReplicationOp::Reparent {
                        id: self.net_ids[referent],
                        parent,
                    });
                }
            }
            for referent in &desired_order {
                if let Some(id) = self.net_ids.get(referent) {
                    slot.known.insert(*referent, *id);
                }
            }
            slot.attached = desired_set;
            slot.attached_order = desired_order;
            slot.sent_parent = desired_parents.clone();
            slot.scope_dirty = false;
        }
        let created_ownership_ids: HashSet<NetId> =
            created_ownership.iter().map(|(id, _)| *id).collect();
        for (id, state) in created_ownership {
            ops.push(ReplicationOp::Ownership {
                id,
                owner: state.owner,
                automatic: state.automatic,
            });
        }
        for referent in &self.pending_ownership {
            if let Some(id) = self.net_ids.get(referent)
                && slot.known.contains_key(referent)
                && !created_ownership_ids.contains(id)
            {
                let state = self.ownership.get(referent).copied().unwrap_or_default();
                ops.push(ReplicationOp::Ownership {
                    id: *id,
                    owner: state.owner,
                    automatic: state.automatic,
                });
            }
        }
        let initial = !slot.snapshot_sent;
        Ok((ops, initial))
    }

    fn wire_parent(&mut self, parent: Option<Ref>) -> Result<ParentRef, NetError> {
        match parent {
            None => Ok(ParentRef::DataModel),
            Some(parent) => Ok(ParentRef::Instance(self.ensure_net_id(parent)?)),
        }
    }

    fn parent_of(&self, referent: Ref) -> Option<Ref> {
        self.dom
            .instance(referent)
            .and_then(|instance| instance.parent())
            .map(|parent| parent.referent())
    }

    // -- scope ---------------------------------------------------------------

    fn desired_scope(&self, slot: &ClientSlot) -> (Vec<Ref>, HashMap<Ref, Option<Ref>>) {
        let mut order = Vec::new();
        let mut parents = HashMap::new();
        let root = self.dom.root().referent();
        let mut stack: Vec<(Ref, WalkContext)> = Vec::new();
        let mut root_children = self.dom.root().children();
        // The initial snapshot places ReplicatedFirst before the rest of the
        // data model. The sort is stable, so every other service keeps its
        // creation order.
        root_children.sort_by_key(|child| child.class_name() != "ReplicatedFirst");
        for child in root_children.into_iter().rev() {
            stack.push((child.referent(), WalkContext::default()));
        }
        while let Some((referent, context)) = stack.pop() {
            let Some(instance) = self.dom.instance(referent) else {
                continue;
            };
            let class = instance.class_name();
            if classes::class_not_replicated(&class) || is_template_container(&class) {
                continue;
            }
            if classes::is_player_container(&class) {
                let Some(parent) = instance.parent() else {
                    continue;
                };
                if !classes::is_player(&parent.class_name())
                    || Some(parent.referent()) != slot.player
                {
                    continue;
                }
            }
            let mut child_context = context;
            let mut eligible = true;
            if context.include_all {
                // A persistent or atomic model is included as one unit.
            } else if context.in_workspace {
                if let Some(_part) = context.part {
                    // Follows an already-eligible part.
                } else if classes::is_base_part(&class) {
                    let position = self.position_of(referent).unwrap_or(Vector3::ZERO);
                    eligible = self.part_visible(slot, referent, position);
                    child_context.part = eligible.then_some(referent);
                } else if classes::is_model(&class) {
                    let mode = self.model_streaming_mode(referent);
                    let persistent = mode == ModelMode::Persistent
                        || (mode == ModelMode::PersistentPerPlayer
                            && slot.persistent_models.contains(&referent));
                    let atomic = mode == ModelMode::Atomic
                        || (mode == ModelMode::PersistentPerPlayer && !persistent);
                    if persistent {
                        if self.config.streaming.enabled && !slot.snapshot_sent {
                            eligible = false;
                        } else {
                            child_context.include_all = true;
                        }
                    } else if atomic {
                        if !self.subtree_has_part(referent)
                            || self.subtree_has_visible_part(referent, slot)
                        {
                            child_context.include_all = true;
                        } else {
                            eligible = false;
                        }
                    } else if self.config.streaming.model_behavior
                        == ModelStreamingBehavior::Improved
                        && self.subtree_has_part(referent)
                        && !self.subtree_has_visible_part(referent, slot)
                    {
                        eligible = false;
                    }
                }
            } else if classes::is_workspace(&class) {
                child_context.in_workspace = true;
            }
            if !eligible {
                continue;
            }
            let parent = instance.parent().map(|parent| parent.referent());
            order.push(referent);
            parents.insert(
                referent,
                match parent {
                    Some(parent) if parent != root => Some(parent),
                    _ => None,
                },
            );
            let context = WalkContext {
                include_all: child_context.include_all,
                ..child_context
            };
            for child in instance.children().into_iter().rev() {
                stack.push((child.referent(), context));
            }
        }
        (order, parents)
    }

    fn part_visible(&self, slot: &ClientSlot, referent: Ref, position: Vector3) -> bool {
        if !self.config.streaming.enabled {
            return true;
        }
        let focus = slot.focus.unwrap_or(Vector3::ZERO);
        let distance = (position - focus).magnitude();
        if distance <= self.config.streaming.target_radius {
            return true;
        }
        if !slot.attached.contains(&referent) {
            return false;
        }
        if distance <= self.config.streaming.min_radius {
            return true;
        }
        match self.config.streaming.stream_out {
            StreamOutBehavior::LowMemory => !self.memory_pressure,
            StreamOutBehavior::Opportunistic => false,
        }
    }

    fn subtree_has_part(&self, referent: Ref) -> bool {
        let Some(instance) = self.dom.instance(referent) else {
            return false;
        };
        for descendant in instance.descendants() {
            if classes::is_base_part(&descendant.class_name()) {
                return true;
            }
        }
        false
    }

    fn subtree_has_visible_part(&self, referent: Ref, slot: &ClientSlot) -> bool {
        let Some(instance) = self.dom.instance(referent) else {
            return false;
        };
        let candidates = std::iter::once(instance.clone()).chain(instance.descendants());
        for candidate in candidates {
            if classes::is_base_part(&candidate.class_name()) {
                let position = self
                    .position_of(candidate.referent())
                    .unwrap_or(Vector3::ZERO);
                if self.part_visible(slot, candidate.referent(), position) {
                    return true;
                }
            }
        }
        false
    }

    fn model_streaming_mode(&self, referent: Ref) -> ModelMode {
        let Some(instance) = self.dom.instance(referent) else {
            return ModelMode::Nonatomic;
        };
        let value = instance.get_property("ModelStreamingMode");
        let raw = match value {
            Some(rbx_variant::Variant::Enum(value)) => value.0,
            _ => 0,
        };
        match raw {
            1 => ModelMode::Atomic,
            2 => ModelMode::Persistent,
            3 => ModelMode::PersistentPerPlayer,
            4 => ModelMode::Nonatomic,
            _ => ModelMode::Nonatomic,
        }
    }

    // -- state serialisation -------------------------------------------------

    fn full_state(&self, referent: Ref) -> Result<InstanceState, NetError> {
        let instance = self
            .dom
            .instance(referent)
            .ok_or(NetError::NoNetId(referent))?;
        let class = instance.class_name();
        let stored = instance.properties();
        let mut properties = Vec::new();
        properties.push((
            "Name".to_owned(),
            NetValue::String(instance.name().into_bytes()),
        ));
        for name in classes::ordinary_property_names(&class) {
            if name == "Name" {
                continue;
            }
            let Some(value) = stored.get(name) else {
                continue;
            };
            let enumeration = classes::property_enum_name(&class, name);
            if let Some(value) = NetValue::from_variant(value, enumeration, &|referent| {
                self.net_ids.get(&referent).copied()
            }) {
                properties.push((name.to_owned(), value));
            }
        }
        let mut attributes = Vec::new();
        for (name, value) in instance.attributes() {
            if let Some(value) = NetValue::from_variant(&value, None, &|referent| {
                self.net_ids.get(&referent).copied()
            }) {
                attributes.push((name, value));
            }
        }
        let state = InstanceState::from_parts(properties, attributes, instance.tags());
        Ok(state)
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct WalkContext {
    in_workspace: bool,
    part: Option<Ref>,
    include_all: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModelMode {
    Atomic,
    Persistent,
    PersistentPerPlayer,
    Nonatomic,
}

enum FrameOutcome {
    Continue,
    Disconnect(DisconnectReason),
}

/// Whether a class is a starter template that is copied per player rather than
/// replicated as a tree.
fn is_template_container(class: &str) -> bool {
    matches!(
        class,
        "StarterGui"
            | "StarterPack"
            | "StarterPlayer"
            | "StarterCharacterScripts"
            | "StarterPlayerScripts"
    )
}

fn validate_server_config(config: &ServerConfig) -> Result<(), NetError> {
    if config.max_clients == 0 {
        return Err(NetError::InvalidConfig("max clients must be positive"));
    }
    validate_streaming(&config.streaming)
}

fn validate_streaming(streaming: &StreamingConfig) -> Result<(), NetError> {
    if !streaming.min_radius.is_finite() || !streaming.target_radius.is_finite() {
        return Err(NetError::InvalidConfig("streaming radii must be finite"));
    }
    if streaming.min_radius < 0.0
        || streaming.target_radius < 0.0
        || streaming.min_radius > streaming.target_radius
    {
        return Err(NetError::InvalidConfig(
            "streaming radii must satisfy 0 <= min <= target",
        ));
    }
    Ok(())
}

fn property_wire_value(
    instance: &Instance,
    name: &str,
    stored: &BTreeMap<String, rbx_variant::Variant>,
    map: &dyn Fn(Ref) -> Option<NetId>,
) -> Option<NetValue> {
    if name == "Name" {
        return Some(NetValue::String(instance.name().into_bytes()));
    }
    let class = instance.class_name();
    let value = stored.get(name)?;
    let enumeration = classes::property_enum_name(&class, name);
    NetValue::from_variant(value, enumeration, map)
}

fn sorted_tags(instance: &Instance) -> Vec<String> {
    let mut tags = instance.tags();
    tags.sort();
    tags
}

fn limit_for(reliable: bool) -> usize {
    if reliable {
        crate::MAX_RELIABLE_PAYLOAD
    } else {
        crate::MAX_UNRELIABLE_PAYLOAD
    }
}

fn send_control(transport: &mut dyn Transport, message: &Message) -> Result<(), NetError> {
    let payload = encode_message(message, &NetGraph::new())?;
    let frame = encode_frame(Lane::Control, &payload)?;
    transport
        .send(Reliability::ReliableOrdered, &frame)
        .map_err(NetError::Transport)
}

impl Default for ReplicationServer {
    fn default() -> Self {
        Self::new()
    }
}
