//! The client endpoint: handshake, replica construction, state application,
//! remotes, queues and the outbound rate limit.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;

use rbx_dom::{Dom, Instance};
use rbx_variant::Ref;

use crate::classes;
use crate::error::{DiscardReason, NetError, ProtocolError};
use crate::ids::{CallId, ClientId, NetId};
use crate::message::{
    CHARACTER_INTENT_MINOR, CharacterIntent, Message, PROTOCOL_VERSION, ParentRef, ProtocolVersion,
    RejectCode, ReplicationOp, decode_message_minor, encode_message_minor,
};
use crate::rate::RemoteRate;
use crate::remote::{BoundedQueue, payload_size};
use crate::transport::{ReceivedFrame, Transport};
use crate::value::{NetGraph, NetValue, RemoteArgs, resolve_instance_refs};
use crate::wire::{Lane, decode_frame, encode_frame};

/// The order a receive phase applies lanes in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReceiveOrder {
    /// Apply replication, then reliable events, functions and unreliable
    /// messages.
    #[default]
    ReplicationFirst,
    /// Apply events, functions and unreliable messages, then replication.
    ///
    /// This is how the replication spec exercises a remote overtaking a
    /// property change.
    RemotesFirst,
}

/// Client configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct ClientConfig {
    /// The protocol version the client offers.
    pub version: ProtocolVersion,
    /// A non-secret handshake tag for logs.
    pub nonce: u64,
    /// Frames per second; controls the outbound rate refill.
    pub tick_rate: u32,
    /// The receive-phase lane order.
    pub receive_order: ReceiveOrder,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            version: PROTOCOL_VERSION,
            nonce: 0,
            tick_rate: 60,
            receive_order: ReceiveOrder::default(),
        }
    }
}

/// An occurrence the client host should handle.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ClientEvent {
    /// The handshake completed.
    Connected {
        /// The server-assigned session id.
        client: ClientId,
        /// The net id of this client's `Player`, when one was associated.
        player: Option<NetId>,
    },
    /// The server refused the connection.
    Rejected {
        /// Why.
        code: RejectCode,
        /// A human-readable detail.
        detail: String,
    },
    /// The initial snapshot has been applied.
    Loaded,
    /// The session ended.
    Disconnected,
    /// A remote event arrived and had a handler.
    RemoteEvent {
        /// The remote instance in this client's data model.
        remote: Ref,
        /// Whether the message used the reliable lane.
        reliable: bool,
        /// The resolved argument tuple.
        args: RemoteArgs,
    },
    /// A remote-function invocation arrived and had a callback assigned.
    RemoteFunctionInvocation {
        /// The server's call id.
        call: CallId,
        /// The remote instance in this client's data model.
        remote: Ref,
        /// The resolved argument tuple.
        args: RemoteArgs,
    },
    /// A server `InvokeClient` completed.
    RemoteFunctionResult {
        /// The call id this client chose.
        call: CallId,
        /// The answer; `Err` carries the server callback's error text.
        result: Result<RemoteArgs, String>,
    },
    /// A part's network-ownership state changed.
    OwnershipChanged {
        /// The part's replica.
        instance: Ref,
        /// The owning client, when one client owns it.
        owner: Option<ClientId>,
        /// Whether the server chooses the owner automatically.
        automatic: bool,
    },
}

/// A client-side handler registration for remote events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoteEventConnection {
    net_id: NetId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    AwaitingWelcome,
    Active,
    Rejected,
    Closed,
}

struct QueuedOutbound {
    message: Message,
    graph: NetGraph,
}

struct QueuedInvocation {
    call: CallId,
    args: RemoteArgs,
}

/// The client side of one session.
pub struct ReplicationClient {
    dom: Dom,
    transport: Box<dyn Transport>,
    config: ClientConfig,
    phase: Phase,
    hello_sent: bool,
    negotiated_minor: u16,
    client_id: Option<ClientId>,
    local_player: Option<NetId>,
    pending_intent: Option<CharacterIntent>,
    replicas: HashMap<NetId, Ref>,
    net_of: HashMap<Ref, NetId>,
    suppressed: HashSet<NetId>,
    attached: HashSet<NetId>,
    loaded: bool,
    loaded_event_sent: bool,
    events: Vec<ClientEvent>,
    diagnostics: Vec<String>,
    handlers: HashSet<NetId>,
    event_queues: HashMap<NetId, BoundedQueue<RemoteArgs>>,
    function_ready: HashSet<NetId>,
    function_queues: HashMap<NetId, BoundedQueue<QueuedInvocation>>,
    received_invocations: HashSet<CallId>,
    pending_calls: HashMap<CallId, NetId>,
    outbound_events: VecDeque<QueuedOutbound>,
    outbound_unreliable: VecDeque<QueuedOutbound>,
    outbound_functions: VecDeque<QueuedOutbound>,
    rate: RemoteRate,
    next_call: u64,
    ownership: HashMap<NetId, (Option<ClientId>, bool)>,
}

impl fmt::Debug for ReplicationClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReplicationClient")
            .field("phase", &self.phase)
            .field("replicas", &self.replicas.len())
            .field("loaded", &self.loaded)
            .finish_non_exhaustive()
    }
}

impl ReplicationClient {
    /// Creates a client with a reflection-backed replica tree and default
    /// configuration.
    pub fn new(transport: Box<dyn Transport>) -> Self {
        Self::with_config(transport, ClientConfig::default())
            .expect("the default client config is valid")
    }

    /// Creates a client with explicit configuration.
    pub fn with_config(
        transport: Box<dyn Transport>,
        config: ClientConfig,
    ) -> Result<Self, NetError> {
        Self::with_dom_and_config(transport, Dom::with_reflection(), config)
    }

    /// Creates a client over an existing replica tree.
    ///
    /// The tree should be reflection-backed ([`Dom::with_reflection`]) so
    /// replicas of `NotCreatable` classes can be created and replicated
    /// properties are restored with `Instance::load_property`, which bypasses
    /// script-access tags while still validating the declared type.
    pub fn with_dom_and_config(
        transport: Box<dyn Transport>,
        dom: Dom,
        config: ClientConfig,
    ) -> Result<Self, NetError> {
        if config.tick_rate == 0 {
            return Err(NetError::InvalidConfig("tick rate must be positive"));
        }
        let rate = RemoteRate::new(
            crate::CLIENT_MESSAGES_PER_SECOND,
            crate::CLIENT_MESSAGES_PER_SECOND,
            config.tick_rate,
        )?;
        Ok(Self {
            dom,
            transport,
            config,
            phase: Phase::AwaitingWelcome,
            hello_sent: false,
            negotiated_minor: 0,
            client_id: None,
            local_player: None,
            pending_intent: None,
            replicas: HashMap::new(),
            net_of: HashMap::new(),
            suppressed: HashSet::new(),
            attached: HashSet::new(),
            loaded: false,
            loaded_event_sent: false,
            events: Vec::new(),
            diagnostics: Vec::new(),
            handlers: HashSet::new(),
            event_queues: HashMap::new(),
            function_ready: HashSet::new(),
            function_queues: HashMap::new(),
            received_invocations: HashSet::new(),
            pending_calls: HashMap::new(),
            outbound_events: VecDeque::new(),
            outbound_unreliable: VecDeque::new(),
            outbound_functions: VecDeque::new(),
            rate,
            next_call: 1,
            ownership: HashMap::new(),
        })
    }

    /// The replica data model.
    pub fn dom(&self) -> &Dom {
        &self.dom
    }

    /// The server-assigned session id, once connected.
    pub fn client_id(&self) -> Option<ClientId> {
        self.client_id
    }

    /// The net id of this client's `Player`, when the server associated one.
    pub fn local_player(&self) -> Option<NetId> {
        self.local_player
    }

    /// Whether the initial snapshot has been applied.
    pub fn is_loaded(&self) -> bool {
        self.loaded
    }

    /// The replica for a net id, including detached and streamed-out ones.
    pub fn replica(&self, net_id: NetId) -> Option<Instance> {
        self.replicas
            .get(&net_id)
            .and_then(|referent| self.dom.instance(*referent))
    }

    /// The net id of a local replica handle.
    pub fn net_id_of(&self, instance: &Instance) -> Option<NetId> {
        let local = self.dom.instance(instance.referent())?;
        if local != *instance {
            return None;
        }
        self.net_of.get(&instance.referent()).copied()
    }

    /// Drains remote, lifecycle and ownership events.
    pub fn take_events(&mut self) -> Vec<ClientEvent> {
        std::mem::take(&mut self.events)
    }

    /// Drains diagnostic messages.
    pub fn take_diagnostics(&mut self) -> Vec<String> {
        std::mem::take(&mut self.diagnostics)
    }

    /// Sends the client hello. [`ReplicationClient::send`] does this
    /// automatically the first time it runs.
    pub fn connect(&mut self) -> Result<(), NetError> {
        self.send()
    }

    /// Receives buffered frames using the configured lane order.
    pub fn receive(&mut self) -> Result<(), NetError> {
        self.receive_with_order(self.config.receive_order)
    }

    /// Receives buffered frames using an explicit lane order.
    pub fn receive_with_order(&mut self, order: ReceiveOrder) -> Result<(), NetError> {
        if matches!(self.phase, Phase::Rejected | Phase::Closed) {
            return Ok(());
        }
        let mut frames = Vec::new();
        loop {
            match self.transport.receive() {
                Ok(Some(frame)) => frames.push(frame),
                Ok(None) => break,
                Err(error) => {
                    self.phase = Phase::Closed;
                    self.events.push(ClientEvent::Disconnected);
                    return Err(NetError::Transport(error));
                }
            }
        }
        if frames.is_empty() {
            if !self.transport.is_connected() && !matches!(self.phase, Phase::Rejected) {
                self.phase = Phase::Closed;
                self.events.push(ClientEvent::Disconnected);
            }
            return Ok(());
        }
        let mut decoded = Vec::with_capacity(frames.len());
        for frame in frames {
            match self.decode_frame(frame) {
                Ok(item) => decoded.push(item),
                Err(error) => return self.fail(error),
            }
        }
        if self.phase == Phase::AwaitingWelcome {
            let Some((lane, message, graph)) = decoded.first().cloned() else {
                return Ok(());
            };
            if lane != Lane::Control {
                return self.fail(ProtocolError::ExpectedWelcome);
            }
            match message {
                Message::ServerReject { code, detail } => {
                    self.phase = Phase::Rejected;
                    self.events.push(ClientEvent::Rejected { code, detail });
                    self.transport.close();
                    return Ok(());
                }
                Message::ServerWelcome {
                    version,
                    client,
                    player,
                    ..
                } => {
                    let expected = self.config.version;
                    if version.major != expected.major || version.minor > expected.minor {
                        return self.fail(ProtocolError::IncompatibleVersion {
                            client: version.major,
                            server: expected.major,
                        });
                    }
                    let Some(client_id) = ClientId::new(client) else {
                        return self.fail(ProtocolError::InvalidHandshake("client id is zero"));
                    };
                    self.client_id = Some(client_id);
                    self.local_player = player;
                    self.negotiated_minor = version.minor;
                    self.phase = Phase::Active;
                    self.events.push(ClientEvent::Connected {
                        client: client_id,
                        player,
                    });
                    let _ = graph;
                    decoded.remove(0);
                }
                _ => return self.fail(ProtocolError::ExpectedWelcome),
            }
        }
        let mut replication = Vec::new();
        let mut reliable_events = Vec::new();
        let mut functions = Vec::new();
        let mut unreliable = Vec::new();
        let mut snapshot = false;
        for (lane, message, graph) in decoded {
            match message {
                Message::SnapshotComplete => {
                    if lane != Lane::Control {
                        return self.fail(ProtocolError::WrongLane {
                            expected: Lane::Control,
                            actual: lane,
                        });
                    }
                    if snapshot || self.loaded {
                        return self.fail(ProtocolError::UnexpectedMessage(
                            "duplicate snapshot completion",
                        ));
                    }
                    snapshot = true;
                }
                Message::Replication(ops) => {
                    if ops.is_empty() {
                        return self.fail(ProtocolError::EmptyReplicationBatch);
                    }
                    replication.push(ops);
                }
                Message::RemoteEvent { remote, args } => {
                    reliable_events.push((remote, args, graph));
                }
                Message::UnreliableEvent { remote, args } => {
                    unreliable.push((remote, args, graph));
                }
                Message::CharacterIntent(_) => {
                    return self.fail(ProtocolError::UnexpectedMessage(
                        "the server sent a client-only character intent",
                    ));
                }
                Message::RemoteFunctionInvoke { call, remote, args } => {
                    functions.push(Ok((call, remote, args, graph)));
                }
                Message::RemoteFunctionResult { call, result } => {
                    functions.push(Err((call, result, graph)));
                }
                Message::ClientHello { .. }
                | Message::ServerWelcome { .. }
                | Message::ServerReject { .. } => {
                    return self.fail(ProtocolError::UnexpectedMessage(
                        "handshake message after the session started",
                    ));
                }
            }
        }
        let mut apply_replication = |client: &mut Self| -> Result<(), NetError> {
            for ops in replication.drain(..) {
                client.apply_replication(ops)?;
            }
            Ok(())
        };
        let mut apply_remotes = |client: &mut Self| -> Result<(), NetError> {
            for (remote, args, graph) in reliable_events.drain(..) {
                client.deliver_remote_event(remote, args, graph, true);
            }
            for item in functions.drain(..) {
                match item {
                    Ok((call, remote, args, graph)) => {
                        client.deliver_invocation(call, remote, args, graph);
                    }
                    Err((call, result, graph)) => {
                        client.deliver_result(call, result, graph);
                    }
                }
            }
            for (remote, args, graph) in unreliable.drain(..) {
                client.deliver_remote_event(remote, args, graph, false);
            }
            Ok(())
        };
        let result = match order {
            ReceiveOrder::ReplicationFirst => {
                apply_replication(self)?;
                apply_remotes(self)
            }
            ReceiveOrder::RemotesFirst => {
                apply_remotes(self)?;
                apply_replication(self)
            }
        };
        if let Err(error) = result {
            return self.fail_net(error);
        }
        if snapshot {
            self.loaded = true;
        }
        if self.loaded && !self.loaded_event_sent {
            self.loaded_event_sent = true;
            self.events.push(ClientEvent::Loaded);
        }
        Ok(())
    }

    fn decode_frame(
        &self,
        frame: ReceivedFrame,
    ) -> Result<(Lane, Message, NetGraph), ProtocolError> {
        let reliability = frame.reliability();
        let bytes = frame.into_bytes();
        let frame = decode_frame(&bytes)?;
        if frame.lane.reliability() != reliability {
            return Err(ProtocolError::LaneReliabilityMismatch {
                lane: frame.lane,
                reliability,
            });
        }
        let (message, graph) = decode_message_minor(frame.payload, self.session_minor())
            .map_err(ProtocolError::MalformedMessage)?;
        if message.lane() != frame.lane {
            return Err(ProtocolError::WrongLane {
                expected: message.lane(),
                actual: frame.lane,
            });
        }
        Ok((frame.lane, message, graph))
    }

    /// The minor a value codec must use for this session.
    ///
    /// Before the welcome arrives the client has not learned the server's
    /// answer, but the protocol guarantees the server never negotiates a
    /// minor above the one the client offered, so its own offered minor is
    /// the correct bound for frames that share a batch with the welcome.
    fn session_minor(&self) -> u16 {
        if matches!(self.phase, Phase::Active) {
            self.negotiated_minor
        } else {
            self.config.version.minor
        }
    }

    fn fail<T>(&mut self, error: ProtocolError) -> Result<T, NetError> {
        self.diagnostics
            .push(format!("protocol violation: {error}"));
        self.phase = Phase::Closed;
        self.transport.close();
        self.events.push(ClientEvent::Disconnected);
        Err(NetError::Protocol(error))
    }

    fn fail_net<T>(&mut self, error: NetError) -> Result<T, NetError> {
        self.diagnostics
            .push(format!("replication failed: {error}"));
        self.phase = Phase::Closed;
        self.transport.close();
        self.events.push(ClientEvent::Disconnected);
        Err(error)
    }

    /// Sends every queued outbound message the rate limit allows.
    pub fn send(&mut self) -> Result<(), NetError> {
        if matches!(self.phase, Phase::Rejected | Phase::Closed) {
            return Ok(());
        }
        if !self.hello_sent {
            let hello = Message::ClientHello {
                version: self.config.version,
                nonce: self.config.nonce,
            };
            self.send_message(&hello, &NetGraph::new())?;
            self.hello_sent = true;
        }
        if matches!(self.phase, Phase::Active)
            && let Some(intent) = self.pending_intent.take()
        {
            self.send_message(&Message::CharacterIntent(intent), &NetGraph::new())?;
        }
        self.rate.refill();
        while !self.outbound_events.is_empty() {
            if !self.rate.reliable_events.try_take() {
                break;
            }
            let Some(item) = self.outbound_events.pop_front() else {
                break;
            };
            self.send_message(&item.message, &item.graph)?;
        }
        while !self.outbound_functions.is_empty() {
            if !self.rate.functions.try_take() {
                break;
            }
            let Some(item) = self.outbound_functions.pop_front() else {
                break;
            };
            self.send_message(&item.message, &item.graph)?;
        }
        while let Some(item) = self.outbound_unreliable.pop_front() {
            if self.rate.unreliable_events.try_take() {
                self.send_message(&item.message, &item.graph)?;
            } else {
                self.diagnostics.push(format!(
                    "unreliable remote event dropped: {}",
                    DiscardReason::Throttled
                ));
            }
        }
        Ok(())
    }

    fn send_message(&mut self, message: &Message, graph: &NetGraph) -> Result<(), NetError> {
        let lane = message.lane();
        let payload = encode_message_minor(message, graph, self.session_minor())?;
        let frame = encode_frame(lane, &payload)?;
        self.transport
            .send(lane.reliability(), &frame)
            .map_err(NetError::Transport)
    }

    /// Queues one frame of character movement intent for the next send.
    ///
    /// Only the newest intent is kept: intent is a per-frame stream, not a
    /// queue, and a late frame is less useful than the current one. The call
    /// is ignored until the server welcomed the session, and always ignored
    /// when the negotiated protocol minor predates the message, because a
    /// peer never sends a message the negotiated minor does not permit.
    pub fn queue_character_intent(&mut self, intent: CharacterIntent) {
        if !matches!(self.phase, Phase::Active) || self.negotiated_minor < CHARACTER_INTENT_MINOR {
            return;
        }
        self.pending_intent = Some(intent);
    }

    /// One request/response pump used by tests: receive, then send.
    pub fn pump(&mut self) -> Result<(), NetError> {
        self.receive()?;
        self.send()
    }

    /// Fires a reliable remote event to the server.
    pub fn fire_server(&mut self, remote: &Instance, args: RemoteArgs) -> Result<(), NetError> {
        let referent = self.local_replica(remote)?;
        let net_id = self
            .net_of
            .get(&referent)
            .copied()
            .ok_or(NetError::NoNetId(referent))?;
        let class = remote.class_name();
        if class != "RemoteEvent" {
            return Err(NetError::InvalidState("the instance is not a RemoteEvent"));
        }
        let size = payload_size(&args, self.session_minor())?;
        if size > crate::MAX_RELIABLE_PAYLOAD {
            return Err(NetError::MessageTooLarge {
                limit: crate::MAX_RELIABLE_PAYLOAD,
                size,
            });
        }
        self.outbound_events.push_back(QueuedOutbound {
            message: Message::RemoteEvent {
                remote: net_id,
                args: args.values,
            },
            graph: args.graph,
        });
        Ok(())
    }

    /// Fires an unreliable remote event to the server.
    ///
    /// An oversized payload is dropped silently.
    pub fn fire_server_unreliable(
        &mut self,
        remote: &Instance,
        args: RemoteArgs,
    ) -> Result<(), NetError> {
        let referent = self.local_replica(remote)?;
        let net_id = self
            .net_of
            .get(&referent)
            .copied()
            .ok_or(NetError::NoNetId(referent))?;
        if remote.class_name() != "UnreliableRemoteEvent" {
            return Err(NetError::InvalidState(
                "the instance is not an UnreliableRemoteEvent",
            ));
        }
        let size = payload_size(&args, self.session_minor())?;
        if size > crate::MAX_UNRELIABLE_PAYLOAD {
            self.diagnostics.push(format!(
                "unreliable remote event dropped: {size} bytes exceeds {}",
                crate::MAX_UNRELIABLE_PAYLOAD
            ));
            return Ok(());
        }
        self.outbound_unreliable.push_back(QueuedOutbound {
            message: Message::UnreliableEvent {
                remote: net_id,
                args: args.values,
            },
            graph: args.graph,
        });
        Ok(())
    }

    /// Invokes a remote function on the server.
    pub fn invoke_server(
        &mut self,
        remote: &Instance,
        args: RemoteArgs,
    ) -> Result<CallId, NetError> {
        let referent = self.local_replica(remote)?;
        let net_id = self
            .net_of
            .get(&referent)
            .copied()
            .ok_or(NetError::NoNetId(referent))?;
        if !classes::is_remote_function(&remote.class_name()) {
            return Err(NetError::InvalidState(
                "the instance is not a RemoteFunction",
            ));
        }
        let size = payload_size(&args, self.session_minor())?;
        if size > crate::MAX_RELIABLE_PAYLOAD {
            return Err(NetError::MessageTooLarge {
                limit: crate::MAX_RELIABLE_PAYLOAD,
                size,
            });
        }
        let call = CallId::new(self.next_call);
        self.next_call = self.next_call.saturating_add(1);
        self.pending_calls.insert(call, net_id);
        self.outbound_functions.push_back(QueuedOutbound {
            message: Message::RemoteFunctionInvoke {
                call,
                remote: net_id,
                args: args.values,
            },
            graph: args.graph,
        });
        Ok(call)
    }

    /// Answers a server `InvokeClient`.
    pub fn respond_to_invocation(
        &mut self,
        call: CallId,
        result: Result<RemoteArgs, String>,
    ) -> Result<(), NetError> {
        if !self.received_invocations.remove(&call) {
            return Err(NetError::InvalidState(
                "no invocation with that call id is outstanding",
            ));
        }
        let (result, graph) = match result {
            Ok(args) => {
                let size = payload_size(&args, self.session_minor())?;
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
        self.outbound_functions.push_back(QueuedOutbound {
            message: Message::RemoteFunctionResult { call, result },
            graph,
        });
        Ok(())
    }

    /// Registers a handler for a replicated remote event.
    ///
    /// A reliable message that arrived while no handler existed is delivered
    /// to the event queue now, in arrival order.
    pub fn connect_remote_event(
        &mut self,
        remote: &Instance,
    ) -> Result<RemoteEventConnection, NetError> {
        let referent = self.local_replica(remote)?;
        if !classes::is_remote_event(&remote.class_name()) {
            return Err(NetError::InvalidState("the instance is not a remote event"));
        }
        let net_id = self
            .net_of
            .get(&referent)
            .copied()
            .ok_or(NetError::NoNetId(referent))?;
        self.handlers.insert(net_id);
        if let Some(mut queue) = self.event_queues.remove(&net_id) {
            while let Some(mut args) = queue.pop_front() {
                self.resolve_args(&mut args);
                self.events.push(ClientEvent::RemoteEvent {
                    remote: referent,
                    reliable: true,
                    args,
                });
            }
        }
        Ok(RemoteEventConnection { net_id })
    }

    /// Removes a handler registration.
    pub fn disconnect_remote_event(&mut self, connection: RemoteEventConnection) {
        self.handlers.remove(&connection.net_id);
    }

    /// Marks whether a remote function has a callback on the client.
    ///
    /// Registering one drains the invocations that arrived while it was
    /// missing, in arrival order.
    pub fn set_function_ready(&mut self, remote: &Instance, ready: bool) -> Result<(), NetError> {
        let referent = self.local_replica(remote)?;
        if !classes::is_remote_function(&remote.class_name()) {
            return Err(NetError::InvalidState(
                "the instance is not a RemoteFunction",
            ));
        }
        let net_id = self
            .net_of
            .get(&referent)
            .copied()
            .ok_or(NetError::NoNetId(referent))?;
        if ready {
            self.function_ready.insert(net_id);
            if let Some(mut queue) = self.function_queues.remove(&net_id) {
                while let Some(mut invocation) = queue.pop_front() {
                    self.resolve_args(&mut invocation.args);
                    self.received_invocations.insert(invocation.call);
                    self.events.push(ClientEvent::RemoteFunctionInvocation {
                        call: invocation.call,
                        remote: referent,
                        args: invocation.args,
                    });
                }
            }
        } else {
            self.function_ready.remove(&net_id);
        }
        Ok(())
    }

    /// The current ownership state of a replica.
    pub fn ownership(&self, instance: &Instance) -> Option<(Option<ClientId>, bool)> {
        let net_id = self.net_id_of(instance)?;
        self.ownership.get(&net_id).copied()
    }

    /// Destroys a server replica locally.
    ///
    /// The server is unaffected and later replication for the identity is
    /// ignored on this client.
    pub fn destroy_local(&mut self, instance: &Instance) -> Result<(), NetError> {
        let referent = self.local_replica(instance)?;
        let net_id = self
            .net_of
            .remove(&referent)
            .ok_or(NetError::NoNetId(referent))?;
        self.replicas.remove(&net_id);
        self.suppressed.insert(net_id);
        self.attached.remove(&net_id);
        self.ownership.remove(&net_id);
        self.event_queues.remove(&net_id);
        self.function_queues.remove(&net_id);
        self.handlers.remove(&net_id);
        self.function_ready.remove(&net_id);
        self.pending_calls.retain(|_, remote| *remote != net_id);
        instance.destroy()?;
        Ok(())
    }

    fn local_replica(&self, instance: &Instance) -> Result<Ref, NetError> {
        let local = self
            .dom
            .instance(instance.referent())
            .ok_or(NetError::ForeignInstance)?;
        if local != *instance {
            return Err(NetError::ForeignInstance);
        }
        if !self.net_of.contains_key(&instance.referent()) {
            return Err(NetError::NoNetId(instance.referent()));
        }
        Ok(instance.referent())
    }

    // -- replication application --------------------------------------------

    fn apply_replication(&mut self, ops: Vec<ReplicationOp>) -> Result<(), NetError> {
        // Create every replica in the batch detached first, so property and
        // parent references can resolve against an instance that appears
        // later in the same batch. State is applied and the replica attached
        // in the second pass, keeping each Create atomic.
        let mut prepared: HashMap<NetId, Instance> = HashMap::new();
        for op in &ops {
            if let ReplicationOp::Create { id, class, .. } = op
                && !self.suppressed.contains(id)
            {
                let instance = self.instantiate_replica(*id, class)?;
                prepared.insert(*id, instance);
            }
        }
        for op in ops {
            match op {
                ReplicationOp::Create {
                    id, parent, state, ..
                } => {
                    if self.suppressed.contains(&id) {
                        continue;
                    }
                    let instance = prepared
                        .remove(&id)
                        .ok_or(NetError::Protocol(ProtocolError::UnexpectedNetId(id)))?;
                    self.finish_create(id, &instance, parent, state)?;
                }
                other => self.apply_op(other)?,
            }
        }
        Ok(())
    }

    fn instantiate_replica(&mut self, id: NetId, class: &str) -> Result<Instance, NetError> {
        if self.replicas.contains_key(&id) {
            return Err(NetError::Protocol(ProtocolError::UnexpectedNetId(id)));
        }
        let instance = if classes::is_service(class) {
            self.dom
                .root()
                .get_service(class)?
                .ok_or(NetError::InvalidState("the class is not a service"))?
        } else {
            self.dom.create_for_load(class)?
        };
        self.replicas.insert(id, instance.referent());
        self.net_of.insert(instance.referent(), id);
        Ok(instance)
    }

    fn finish_create(
        &mut self,
        id: NetId,
        instance: &Instance,
        parent: ParentRef,
        state: crate::message::InstanceState,
    ) -> Result<(), NetError> {
        self.apply_state(instance, &state, false)?;
        if let Some(parent) = self.parent_for(parent)? {
            let current = instance.parent().map(|parent| parent.referent());
            if current != Some(parent.referent()) {
                instance.set_parent(Some(&parent))?;
            }
        }
        if parent != ParentRef::Detached {
            self.attached.insert(id);
        }
        Ok(())
    }

    fn apply_op(&mut self, op: ReplicationOp) -> Result<(), NetError> {
        match op {
            ReplicationOp::Create {
                id,
                class,
                parent,
                state,
            } => {
                let instance = self.instantiate_replica(id, &class)?;
                self.finish_create(id, &instance, parent, state)
            }
            ReplicationOp::Destroy { ids } => self.apply_destroy(&ids),
            ReplicationOp::Reparent { id, parent } => {
                if self.suppressed.contains(&id) {
                    return Ok(());
                }
                let referent = self
                    .replicas
                    .get(&id)
                    .copied()
                    .ok_or(NetError::UnknownNetId(id))?;
                let instance = self
                    .dom
                    .instance(referent)
                    .ok_or(NetError::UnknownNetId(id))?;
                match self.parent_for(parent)? {
                    Some(parent) => instance.set_parent(Some(&parent))?,
                    None => instance.set_parent(None)?,
                }
                if parent == ParentRef::Detached {
                    self.attached.remove(&id);
                } else {
                    self.attached.insert(id);
                }
                Ok(())
            }
            ReplicationOp::SetProperty { id, name, value } => {
                if self.suppressed.contains(&id) {
                    return Ok(());
                }
                let referent = self
                    .replicas
                    .get(&id)
                    .copied()
                    .ok_or(NetError::UnknownNetId(id))?;
                let instance = self
                    .dom
                    .instance(referent)
                    .ok_or(NetError::UnknownNetId(id))?;
                let class = instance.class_name();
                let declared = classes::property_value_type(&class, &name);
                let replicas = &self.replicas;
                let variant =
                    value.to_variant(declared, &|net_id| replicas.get(&net_id).copied())?;
                instance.load_property(&name, variant)?;
                Ok(())
            }
            ReplicationOp::SetAttribute { id, name, value } => {
                if self.suppressed.contains(&id) {
                    return Ok(());
                }
                let referent = self
                    .replicas
                    .get(&id)
                    .copied()
                    .ok_or(NetError::UnknownNetId(id))?;
                let instance = self
                    .dom
                    .instance(referent)
                    .ok_or(NetError::UnknownNetId(id))?;
                match value {
                    Some(value) => {
                        let replicas = &self.replicas;
                        let variant =
                            value.to_variant(None, &|net_id| replicas.get(&net_id).copied())?;
                        instance.set_attribute(&name, variant)?;
                    }
                    None => instance.remove_attribute(&name)?,
                }
                Ok(())
            }
            ReplicationOp::SetTags { id, tags } => {
                if self.suppressed.contains(&id) {
                    return Ok(());
                }
                let referent = self
                    .replicas
                    .get(&id)
                    .copied()
                    .ok_or(NetError::UnknownNetId(id))?;
                let instance = self
                    .dom
                    .instance(referent)
                    .ok_or(NetError::UnknownNetId(id))?;
                self.replace_tags(&instance, &tags)?;
                Ok(())
            }
            ReplicationOp::Resync { id, state } => {
                if self.suppressed.contains(&id) {
                    return Ok(());
                }
                let referent = self
                    .replicas
                    .get(&id)
                    .copied()
                    .ok_or(NetError::UnknownNetId(id))?;
                let instance = self
                    .dom
                    .instance(referent)
                    .ok_or(NetError::UnknownNetId(id))?;
                self.apply_state(&instance, &state, true)
            }
            ReplicationOp::Ownership {
                id,
                owner,
                automatic,
            } => {
                if self.suppressed.contains(&id) {
                    return Ok(());
                }
                let referent = self
                    .replicas
                    .get(&id)
                    .copied()
                    .ok_or(NetError::UnknownNetId(id))?;
                self.ownership.insert(id, (owner, automatic));
                self.events.push(ClientEvent::OwnershipChanged {
                    instance: referent,
                    owner,
                    automatic,
                });
                Ok(())
            }
        }
    }

    fn apply_state(
        &mut self,
        instance: &Instance,
        state: &crate::message::InstanceState,
        replace: bool,
    ) -> Result<(), NetError> {
        let class = instance.class_name();
        for (name, value) in &state.properties {
            let declared = classes::property_value_type(&class, name);
            let replicas = &self.replicas;
            let variant = value.to_variant(declared, &|net_id| replicas.get(&net_id).copied())?;
            instance.load_property(name, variant)?;
        }
        if replace {
            let existing: Vec<String> = instance.attributes().keys().cloned().collect();
            for name in existing {
                if !state.attributes.iter().any(|(kept, _)| *kept == name) {
                    instance.remove_attribute(&name)?;
                }
            }
        }
        for (name, value) in &state.attributes {
            let replicas = &self.replicas;
            let variant = value.to_variant(None, &|net_id| replicas.get(&net_id).copied())?;
            instance.set_attribute(name, variant)?;
        }
        if replace {
            self.replace_tags(instance, &state.tags)?;
        } else {
            for tag in &state.tags {
                instance.add_tag(tag)?;
            }
        }
        Ok(())
    }

    fn replace_tags(&self, instance: &Instance, tags: &[String]) -> Result<(), NetError> {
        let existing = instance.tags();
        for tag in &existing {
            if !tags.contains(tag) {
                instance.remove_tag(tag)?;
            }
        }
        for tag in tags {
            if !existing.contains(tag) {
                instance.add_tag(tag)?;
            }
        }
        Ok(())
    }

    fn parent_for(&self, parent: ParentRef) -> Result<Option<Instance>, NetError> {
        match parent {
            ParentRef::DataModel => Ok(Some(self.dom.root())),
            ParentRef::Detached => Ok(None),
            ParentRef::Instance(id) => {
                let referent = self
                    .replicas
                    .get(&id)
                    .copied()
                    .ok_or(NetError::UnknownNetId(id))?;
                let instance = self
                    .dom
                    .instance(referent)
                    .ok_or(NetError::UnknownNetId(id))?;
                Ok(Some(instance))
            }
        }
    }

    fn apply_destroy(&mut self, ids: &[NetId]) -> Result<(), NetError> {
        let destroyed: HashSet<NetId> = ids.iter().copied().collect();
        let replicas: Vec<Ref> = ids
            .iter()
            .filter(|id| !self.suppressed.contains(id))
            .filter_map(|id| self.replicas.get(id).copied())
            .collect();
        // Detach every direct child that is not part of the destroy set
        // before any destroy runs, so client-only subtrees survive.
        for referent in &replicas {
            let Some(instance) = self.dom.instance(*referent) else {
                continue;
            };
            for child in instance.children() {
                let child_net = self.net_of.get(&child.referent()).copied();
                let keep = match child_net {
                    Some(net) => !destroyed.contains(&net),
                    None => true,
                };
                if keep {
                    let _ = child.set_parent(None);
                }
            }
        }
        for referent in replicas {
            if let Some(instance) = self.dom.instance(referent)
                && self.net_of.contains_key(&referent)
            {
                instance.destroy()?;
            }
            if let Some(id) = self.net_of.remove(&referent) {
                self.replicas.remove(&id);
                self.suppressed.insert(id);
                self.attached.remove(&id);
                self.ownership.remove(&id);
                self.event_queues.remove(&id);
                self.function_queues.remove(&id);
                self.handlers.remove(&id);
                self.function_ready.remove(&id);
                self.pending_calls.retain(|_, remote| *remote != id);
            }
        }
        Ok(())
    }

    // -- remotes -------------------------------------------------------------

    fn deliver_remote_event(
        &mut self,
        remote: NetId,
        args: Vec<NetValue>,
        graph: NetGraph,
        reliable: bool,
    ) {
        let Some(referent) = self.replicas.get(&remote).copied() else {
            self.discard(DiscardReason::NoReplica);
            return;
        };
        let Some(instance) = self.dom.instance(referent) else {
            self.discard(DiscardReason::NoReplica);
            return;
        };
        let expected = if reliable {
            "RemoteEvent"
        } else {
            "UnreliableRemoteEvent"
        };
        if instance.class_name() != expected {
            self.discard(DiscardReason::WrongClass);
            return;
        }
        let mut args = RemoteArgs {
            graph,
            values: args,
        };
        let size = match args.encoded_len_for(self.session_minor()) {
            Ok(size) => size,
            Err(_) => {
                self.discard(DiscardReason::TooLarge);
                return;
            }
        };
        if size
            > if reliable {
                crate::MAX_RELIABLE_PAYLOAD
            } else {
                crate::MAX_UNRELIABLE_PAYLOAD
            }
        {
            self.discard(DiscardReason::TooLarge);
            return;
        }
        if self.handlers.contains(&remote) {
            self.resolve_args(&mut args);
            self.events.push(ClientEvent::RemoteEvent {
                remote: referent,
                reliable,
                args,
            });
            return;
        }
        if !reliable {
            self.discard(DiscardReason::NoHandler);
            return;
        }
        let queue = self.event_queues.entry(remote).or_default();
        if !queue.push(args, size) {
            self.discard(DiscardReason::QueueFull);
        }
    }

    fn deliver_invocation(
        &mut self,
        call: CallId,
        remote: NetId,
        args: Vec<NetValue>,
        graph: NetGraph,
    ) {
        let Some(referent) = self.replicas.get(&remote).copied() else {
            self.discard(DiscardReason::NoReplica);
            return;
        };
        let Some(instance) = self.dom.instance(referent) else {
            self.discard(DiscardReason::NoReplica);
            return;
        };
        if !classes::is_remote_function(&instance.class_name()) {
            self.discard(DiscardReason::WrongClass);
            return;
        }
        let mut args = RemoteArgs {
            graph,
            values: args,
        };
        let size = match args.encoded_len_for(self.session_minor()) {
            Ok(size) => size,
            Err(_) => {
                self.discard(DiscardReason::TooLarge);
                return;
            }
        };
        if size > crate::MAX_RELIABLE_PAYLOAD {
            self.discard(DiscardReason::TooLarge);
            return;
        }
        if self.function_ready.contains(&remote) {
            self.resolve_args(&mut args);
            self.received_invocations.insert(call);
            self.events.push(ClientEvent::RemoteFunctionInvocation {
                call,
                remote: referent,
                args,
            });
            return;
        }
        let queue = self.function_queues.entry(remote).or_default();
        if !queue.push(QueuedInvocation { call, args }, size) {
            self.discard(DiscardReason::QueueFull);
        }
    }

    fn deliver_result(
        &mut self,
        call: CallId,
        result: Result<Vec<NetValue>, String>,
        graph: NetGraph,
    ) {
        if self.pending_calls.remove(&call).is_none() {
            self.discard(DiscardReason::UnknownCall);
            return;
        }
        let result = match result {
            Ok(values) => {
                let mut args = RemoteArgs { graph, values };
                if args
                    .encoded_len_for(self.session_minor())
                    .map(|size| size > crate::MAX_RELIABLE_PAYLOAD)
                    .unwrap_or(true)
                {
                    self.discard(DiscardReason::TooLarge);
                    return;
                }
                let replicas = &self.replicas;
                resolve_instance_refs(&mut args, &|id| replicas.contains_key(&id));
                Ok(args)
            }
            Err(detail) => Err(detail),
        };
        self.events
            .push(ClientEvent::RemoteFunctionResult { call, result });
    }

    fn resolve_args(&self, args: &mut RemoteArgs) {
        let replicas = &self.replicas;
        resolve_instance_refs(args, &|id| replicas.contains_key(&id));
    }

    fn discard(&mut self, reason: DiscardReason) {
        self.diagnostics
            .push(format!("Remote event invocation discarded: {reason}"));
    }
}
