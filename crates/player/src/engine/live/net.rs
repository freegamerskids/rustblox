//! Script-facing network bridge for a live Roblox client session.
//!
//! The session layer (`rbx-net`) speaks the application protocol; this module
//! adapts it to [`rbx_script::NetworkService`]. It owns the client session's
//! poll and send points, applies the `0x85` physics and `0x03` specialised
//! property carriers to the replica, and converts between the script and wire
//! remote value models.
//!
//! The frame points are the ones `docs/spec/frame-pipeline.md` fixes:
//! [`NetworkService::receive`] runs at the start of the frame before
//! `PreAnimation`, and [`NetworkService::send`] runs after the `Heartbeat`
//! drain. Received data is applied during receive; the script host dispatches
//! the queued remote signals immediately afterwards.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;

use rbx_dom::Dom;
use rbx_net::roblox::join::NetValueLimits;
use rbx_net::roblox::{
    ApplicationMessage, ClientEvent, ClientSession, JoinSchema, NetworkStateTracker,
    PhysicsDirection, PhysicsError, PhysicsLimits, PhysicsMessage, PhysicsPacket, PhysicsReplica,
    Referent, RemoteCall as WireCall, RemoteDelivery, RemoteError, RemoteInstance, RemoteInstances,
    RemoteKind, RemoteValue as WireValue, VisualError, VisualReplica,
};
use rbx_net::roblox::{RemoteArgs as WireArgs, RemoteGraph as WireGraph};
use rbx_raknet::Limits as RakNetLimits;
use rbx_raknet::roblox::{ChainTrailer, decode_chain_body};
use rbx_script::{
    NetworkError, NetworkEvent, NetworkService, RemoteArgs, RemoteCall, RemoteGraph, RemoteValue,
};
use rbx_variant::{Ref, Variant};

use crate::engine::character;

/// One application payload copied out of a session callback.
///
/// The session borrows its receive buffer for the callback, so anything that
/// must be applied after the poll owns a copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LiveMessage {
    /// A self-delimited `0x83` chain item.
    ChainItem { id: u8, body: Vec<u8> },
    /// An id whose body length needs the application schema.
    ChainRemainder { id: u8, rest: Vec<u8> },
    /// A decompressed `0x83/0x16` batch.
    CompressedBatch { bytes: Vec<u8> },
    /// A top-level application message.
    Message { id: u8, body: Vec<u8> },
}

impl LiveMessage {
    /// Copies one callback payload, ignoring the schema notice the network
    /// layer already owns.
    pub(crate) fn from_application(message: ApplicationMessage<'_>) -> Option<Self> {
        // Only the carriers this host applies are copied. Join-data items are
        // already collected by the session and can be large, so they never
        // enter this queue.
        Some(match message {
            ApplicationMessage::ChainItem { id: 0x85, body } => Self::ChainItem {
                id: 0x85,
                body: body.to_vec(),
            },
            ApplicationMessage::ChainItem { id: 0x03, body } => Self::ChainItem {
                id: 0x03,
                body: body.to_vec(),
            },
            ApplicationMessage::ChainItem { id: 0x10, body } => Self::ChainItem {
                id: 0x10,
                body: body.to_vec(),
            },
            ApplicationMessage::ChainRemainder { id: 0x85, rest } => Self::ChainRemainder {
                id: 0x85,
                rest: rest.to_vec(),
            },
            ApplicationMessage::ChainRemainder { id: 0x03, rest } => Self::ChainRemainder {
                id: 0x03,
                rest: rest.to_vec(),
            },
            ApplicationMessage::ChainRemainder { id: 0x10, rest } => Self::ChainRemainder {
                id: 0x10,
                rest: rest.to_vec(),
            },
            ApplicationMessage::CompressedBatch { bytes } => Self::CompressedBatch {
                bytes: bytes.to_vec(),
            },
            ApplicationMessage::Message { id: 0x85, body } => Self::Message {
                id: 0x85,
                body: body.to_vec(),
            },
            ApplicationMessage::Message { id: 0x1B, body } => Self::Message {
                id: 0x1B,
                body: body.to_vec(),
            },
            ApplicationMessage::Message { id: 0x10, body } => Self::Message {
                id: 0x10,
                body: body.to_vec(),
            },
            _ => return None,
        })
    }
}

/// The instance identity map for one live client.
///
/// Referents in the server's namespace map to the low instance ids the join
/// snapshot allocated; another peer's referent packs its peer id into the high
/// half. A reference the join snapshot did not allocate is a client-created
/// instance and is written under [`SELF_PEER`], the local namespace this host
/// uses until the protocol assigns one.
#[derive(Debug, Clone)]
pub(crate) struct LiveInstances {
    server_peer: u32,
    forward: HashMap<Referent, Ref>,
    reverse: HashMap<Ref, Referent>,
    bindings_known: bool,
}

/// The peer namespace this client writes for instances it created itself.
///
/// The application protocol has no documented client peer-id assignment
/// (`docs/spec/net-application-roblox.md` open question 8), so this value is a
/// rustblox-local choice.
pub(crate) const SELF_PEER: u32 = u32::MAX;

impl LiveInstances {
    /// Builds a map for `server_peer` from the snapshot bindings.
    /// Whether a snapshot referent has a live binding.
    pub(crate) fn contains(&self, referent: Referent) -> bool {
        self.forward.contains_key(&referent)
    }

    pub(crate) fn new(server_peer: u32, bindings: &[(Referent, Ref)]) -> Self {
        let mut forward = HashMap::with_capacity(bindings.len());
        let mut reverse = HashMap::with_capacity(bindings.len());
        for (referent, reference) in bindings {
            forward.insert(*referent, *reference);
            reverse.insert(*reference, *referent);
        }
        Self {
            server_peer,
            forward,
            reverse,
            bindings_known: !bindings.is_empty(),
        }
    }
}

impl RemoteInstances for LiveInstances {
    fn resolve(&self, referent: Referent) -> Option<Ref> {
        if referent.is_null() {
            return None;
        }
        if let Some(reference) = self.forward.get(&referent) {
            return Some(*reference);
        }
        if !self.bindings_known {
            return None;
        }
        if referent.peer == SELF_PEER {
            return Ref::new(u64::from(referent.instance));
        }
        if referent.peer == self.server_peer {
            Ref::new(u64::from(referent.instance))
        } else {
            Ref::new((u64::from(referent.peer) << 32) | u64::from(referent.instance))
        }
    }

    fn referent_for(&self, reference: Ref) -> Option<Referent> {
        if let Some(referent) = self.reverse.get(&reference) {
            return Some(*referent);
        }
        let raw = reference.get();
        if raw >> 32 != 0 {
            return Some(Referent {
                peer: (raw >> 32) as u32,
                instance: raw as u32,
            });
        }
        Some(Referent {
            peer: SELF_PEER,
            instance: raw as u32,
        })
    }
}

/// The replica and session material one live network bridge needs.
pub(crate) struct LiveNetworkSetup {
    /// The joined replica.
    pub dom: Rc<Dom>,
    /// The peer's join schema, including the remote event declarations.
    pub schema: JoinSchema,
    /// The local `Player` handle.
    pub local_player: Option<Ref>,
    /// The server's referent namespace.
    pub peer: u32,
    /// Payloads copied out of the session callback before the bridge existed.
    pub payloads: Rc<RefCell<Vec<LiveMessage>>>,
    /// The join-data completion flag.
    pub join_data_end: Rc<Cell<bool>>,
    /// The session clock at the end of the join.
    pub now_ms: u64,
    /// Snapshot referent to live replica bindings.
    pub bindings: Vec<(Referent, Ref)>,
}

/// The live client's script-facing network service.
pub(crate) struct LiveNetwork {
    session: ClientSession,
    dom: Rc<Dom>,
    schema: JoinSchema,
    local_player: Option<Ref>,
    peer: u32,
    events: Vec<NetworkEvent>,
    payloads: Rc<RefCell<Vec<LiveMessage>>>,
    join_data_end: Rc<Cell<bool>>,
    physics: PhysicsReplica,
    visual: VisualReplica,
    network_state: NetworkStateTracker,
    instances: LiveInstances,
    now_ms: u64,
    value_limits: NetValueLimits,
    physics_limits: PhysicsLimits,
    raknet_limits: RakNetLimits,
    character_intent: Rc<Cell<bool>>,
}

impl fmt::Debug for LiveNetwork {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LiveNetwork")
            .field("peer", &self.peer)
            .field("local_player", &self.local_player)
            .field("events", &self.events.len())
            .finish_non_exhaustive()
    }
}

impl LiveNetwork {
    /// Sends an orderly disconnect and closes the session.
    pub(crate) fn leave(&mut self) {
        let _ = self.session.disconnect(self.now_ms, None);
    }

    /// Builds the bridge over a joined session and installs its remote decoder.
    pub(crate) fn new(
        mut session: ClientSession,
        setup: LiveNetworkSetup,
    ) -> Result<Self, rbx_net::roblox::Error> {
        let LiveNetworkSetup {
            dom,
            schema,
            local_player,
            peer,
            payloads,
            join_data_end,
            now_ms,
            bindings,
        } = setup;
        let instances = LiveInstances::new(peer, &bindings);
        session.enable_remotes(schema.clone(), Box::new(instances.clone()), local_player)?;
        let mut physics = PhysicsReplica::new(peer);
        let mut visual = VisualReplica::new(peer);
        let mut network_state = NetworkStateTracker::new(peer);
        for (referent, reference) in &bindings {
            physics.bind(*referent, *reference);
            visual.bind(*referent, *reference);
            network_state.bind(*referent, *reference);
        }
        Ok(Self {
            session,
            dom,
            schema,
            local_player,
            peer,
            events: Vec::new(),
            payloads,
            join_data_end,
            physics,
            visual,
            network_state,
            instances,
            now_ms,
            value_limits: NetValueLimits::DEFAULT,
            physics_limits: PhysicsLimits::DEFAULT,
            raknet_limits: RakNetLimits::default(),
            character_intent: Rc::new(Cell::new(false)),
        })
    }

    /// The flag the character controller sets when it emits an intent.
    pub(crate) fn intent_flag(&self) -> Rc<Cell<bool>> {
        Rc::clone(&self.character_intent)
    }

    /// The session's negotiated MTU.
    pub(crate) fn mtu(&self) -> Option<u16> {
        self.session.mtu()
    }

    /// Whether the transport is still joined and open.
    pub(crate) fn is_connected(&self) -> bool {
        self.session.is_joined() && !self.session.state().is_closed()
    }

    /// Sets the clock used by the next receive and send call.
    pub(crate) fn set_now_ms(&mut self, now_ms: u64) {
        self.now_ms = now_ms;
    }

    /// Applies one queued payload.
    fn apply_message(&mut self, message: LiveMessage) -> Result<(), NetworkError> {
        match message {
            LiveMessage::ChainItem { id, body } => self.apply_item(id, &body),
            LiveMessage::ChainRemainder { id, rest } => self.apply_remainder(id, &rest),
            LiveMessage::CompressedBatch { bytes } => self.apply_chain_bytes(&bytes),
            LiveMessage::Message { id, body } => self.apply_top_level(id, &body),
        }
    }

    /// Applies one chain-item payload.
    fn apply_item(&mut self, id: u8, body: &[u8]) -> Result<(), NetworkError> {
        match id {
            0x85 => self.apply_physics_body(body),
            0x10 => {
                if is_end_tag(body) {
                    self.join_data_end.set(true);
                }
                Ok(())
            }
            0x03 => self.apply_specialized(body),
            _ => Ok(()),
        }
    }

    /// Applies an undelimited chain remainder.
    fn apply_remainder(&mut self, id: u8, rest: &[u8]) -> Result<(), NetworkError> {
        match id {
            0x85 => self.apply_physics_body(rest),
            0x03 => self.apply_specialized(rest),
            0x10 => {
                if is_end_tag(rest.get(..4).unwrap_or(rest)) {
                    self.join_data_end.set(true);
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Applies a top-level application message.
    fn apply_top_level(&mut self, id: u8, body: &[u8]) -> Result<(), NetworkError> {
        match id {
            0x85 | 0x1B => {
                let mut message = Vec::with_capacity(1 + body.len());
                message.push(id);
                message.extend_from_slice(body);
                self.apply_physics_message(&message)
            }
            0x10 => {
                if is_end_tag(body.get(..4).unwrap_or(body)) {
                    self.join_data_end.set(true);
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Parses and applies an uncompressed chain-item stream (a `0x16` batch).
    fn apply_chain_bytes(&mut self, bytes: &[u8]) -> Result<(), NetworkError> {
        let chain = decode_chain_body(bytes, &self.raknet_limits).map_err(|error| {
            NetworkError::Rejected(format!("compressed application batch: {error}"))
        })?;
        for item in chain.items {
            self.apply_item(item.id, item.body)?;
        }
        if let ChainTrailer::Unknown { id, rest } = chain.trailer {
            self.apply_remainder(id, rest)?;
        }
        Ok(())
    }

    /// Decodes a `0x85` body (without its id byte).
    fn apply_physics_body(&mut self, body: &[u8]) -> Result<(), NetworkError> {
        let mut message = Vec::with_capacity(1 + body.len());
        message.push(0x85);
        message.extend_from_slice(body);
        self.apply_physics_message(&message)
    }

    /// Decodes a complete `0x85` or `0x1B` message and applies it.
    fn apply_physics_message(&mut self, message: &[u8]) -> Result<(), NetworkError> {
        let decoded = PhysicsMessage::decode(
            message,
            PhysicsDirection::ServerToClient,
            &self.physics_limits,
        )
        .map_err(|error| physics_error("physics update", error))?;
        let PhysicsPacket::Server(mut bodies) = decoded.packet else {
            return Err(NetworkError::Rejected(
                "a server physics update carried client bodies".to_owned(),
            ));
        };
        // `PhysicsReplica` falls back to instance-id resolution for an
        // unbound referent. A live join snapshot allocates fresh live refs, so
        // an unknown referent could name a different instance; skip it
        // instead of writing a transform to the wrong replica.
        bodies.retain(|body| self.instances.contains(body.referent));
        if bodies.is_empty() {
            return Ok(());
        }
        self.physics
            .apply(&self.dom, &PhysicsPacket::Server(bodies))
            .map_err(|error| physics_error("physics replica", error))?;
        Ok(())
    }

    /// Applies a run of `0x03` bodies as visual or network-state properties.
    ///
    /// A run that names any other property cannot be delimited without the
    /// application schema and is left untouched; the spec scopes this carrier
    /// to the specialised properties and ordinary replication is not yet
    /// applied by this host.
    fn apply_specialized(&mut self, rest: &[u8]) -> Result<(), NetworkError> {
        match self
            .visual
            .apply_chain(&self.dom, &self.schema, rest, &self.value_limits)
        {
            Ok(_) => Ok(()),
            Err(VisualError::NotSpecialized(_)) => {
                match self.network_state.apply_chain(
                    &self.dom,
                    &self.schema,
                    rest,
                    &self.value_limits,
                ) {
                    Ok(_) => Ok(()),
                    Err(VisualError::NotSpecialized(_)) => Ok(()),
                    Err(error) => Err(visual_error("network state", error)),
                }
            }
            Err(error) => Err(visual_error("visual update", error)),
        }
    }

    /// Converts one delivery into the script host's event model.
    fn delivery_to_event(
        &mut self,
        delivery: RemoteDelivery,
    ) -> Result<NetworkEvent, NetworkError> {
        match delivery {
            RemoteDelivery::Event { remote, args, .. } => {
                let args = wire_args_to_script(&args)?;
                Ok(NetworkEvent::RemoteEvent {
                    remote,
                    sender: None,
                    args,
                })
            }
            RemoteDelivery::Invocation {
                call, remote, args, ..
            } => {
                let args = wire_args_to_script(&args)?;
                Ok(NetworkEvent::RemoteInvocation {
                    call: RemoteCall::new(call.get()),
                    remote,
                    sender: None,
                    args,
                })
            }
            RemoteDelivery::Result { call, result } => {
                let result = match result {
                    Ok(args) => wire_args_to_script(&args).map_err(|error| error.to_string()),
                    Err(message) => Err(message),
                };
                Ok(NetworkEvent::RemoteResult {
                    call: RemoteCall::new(call.get()),
                    result,
                })
            }
            _ => Err(NetworkError::Rejected(
                "the remote layer delivered an unknown event".to_owned(),
            )),
        }
    }

    /// Resolves a script handle to the remote class the wire needs.
    fn remote_instance(&self, remote: Ref) -> Result<RemoteInstance, NetworkError> {
        let instance = self
            .dom
            .instance(remote)
            .ok_or_else(|| NetworkError::Rejected("the remote is not in the replica".to_owned()))?;
        let class = instance.class_name();
        let kind = match class {
            "UnreliableRemoteEvent" => RemoteKind::UnreliableEvent,
            "RemoteFunction" => RemoteKind::Function,
            "RemoteEvent" => RemoteKind::Event,
            _ => {
                return Err(NetworkError::Rejected(format!(
                    "{class} is not a remote event or function"
                )));
            }
        };
        Ok(RemoteInstance::new(remote, kind))
    }

    /// Queues the client's local character state for the send point.
    ///
    /// The protocol has no movement-vector packet; section 12.2 makes a
    /// client-owned assembly authoritative through its `0x85` body. The
    /// controller's intent therefore acts as the trigger to upload the local
    /// character's current root transform.
    fn send_character_upload(&mut self) -> Result<(), NetworkError> {
        if !self.character_intent.replace(false) {
            return Ok(());
        }
        let Some(player) = self.local_player else {
            return Ok(());
        };
        let Some(player) = self.dom.instance(player) else {
            return Ok(());
        };
        let Some(Variant::Ref(Some(character))) = player.get_property("Character") else {
            return Ok(());
        };
        let Some(character) = self.dom.instance(character) else {
            return Ok(());
        };
        let Some(root) = character::find_root(&character) else {
            return Ok(());
        };
        let Some(referent) = self.instances.referent_for(root.referent()) else {
            return Ok(());
        };
        let packet = self
            .physics
            .encode_upload(&self.dom, &[referent], &self.physics_limits)
            .map_err(|error| physics_error("character upload", error))?;
        if let Some(packet) = packet {
            self.session
                .send_physics(self.now_ms, &packet)
                .map_err(|error| NetworkError::Rejected(format!("character upload: {error}")))?;
        }
        Ok(())
    }
}

impl NetworkService for LiveNetwork {
    fn local_player(&self) -> Option<Ref> {
        self.local_player
    }

    fn receive(&mut self) -> Result<(), NetworkError> {
        let mut first_error = None;
        let events = self.session.poll(self.now_ms).map_err(|error| {
            NetworkError::Rejected(format!("the live connection failed: {error}"))
        })?;
        for event in events {
            match event {
                ClientEvent::Rejected {
                    rejection,
                    kick_message,
                } => {
                    let mut text = format!("the server rejected the connection ({rejection:?})");
                    if let Some(kick) = kick_message {
                        text.push_str(": ");
                        text.push_str(&redact_control(&kick));
                    }
                    first_error.get_or_insert(NetworkError::Rejected(text));
                }
                ClientEvent::Disconnected(reason) => {
                    first_error.get_or_insert(NetworkError::Rejected(format!(
                        "the connection closed ({reason:?})"
                    )));
                }
                _ => {}
            }
        }
        let payloads: Vec<LiveMessage> = self.payloads.borrow_mut().drain(..).collect();
        for message in payloads {
            if let Err(error) = self.apply_message(message)
                && first_error.is_none()
            {
                first_error = Some(error);
            }
        }
        let deliveries = self.session.remote_mut().take_events();
        for delivery in deliveries {
            match self.delivery_to_event(delivery) {
                Ok(event) => self.events.push(event),
                Err(error) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
            }
        }
        let warnings = self.session.remote_mut().take_warnings();
        if first_error.is_none()
            && let Some(warning) = warnings.first()
        {
            first_error = Some(NetworkError::Rejected(warning.to_string()));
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
        self.session.send_remotes(self.now_ms).map_err(|error| {
            NetworkError::Rejected(format!("sending remote messages failed: {error}"))
        })?;
        self.send_character_upload()
    }

    fn fire_server(
        &mut self,
        remote: Ref,
        args: RemoteArgs,
        _reliable: bool,
    ) -> Result<(), NetworkError> {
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

/// Replaces control characters in server-supplied text so a kick cannot break
/// the host's line-oriented output.
fn redact_control(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars().take(1024) {
        if character.is_control() {
            out.push('?');
        } else {
            out.push(character);
        }
    }
    out
}

/// The value `13` in the chain layer's four-byte `0x10` body, in either byte
/// order the public material leaves open.
fn is_end_tag(body: &[u8]) -> bool {
    body == [0, 0, 0, 13] || body == [13, 0, 0, 0]
}

fn physics_error(context: &str, error: PhysicsError) -> NetworkError {
    NetworkError::Rejected(format!("{context}: {error}"))
}

fn visual_error(context: &str, error: VisualError) -> NetworkError {
    NetworkError::Rejected(format!("{context}: {error}"))
}

fn remote_error(error: RemoteError) -> NetworkError {
    NetworkError::Rejected(error.to_string())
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
            WireValue::Table(rbx_net::roblox::RemoteTableId::new(id.get()))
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
            let key = wire_value_to_script(key, table_count)?;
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
            RemoteValue::Table(rbx_script::RemoteTableId::new(id.get()))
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

    fn reference(raw: u64) -> Ref {
        Ref::new(raw).expect("reference")
    }

    #[test]
    fn remote_instances_use_the_snapshot_bindings() {
        let joined = reference(7);
        let serialized = Referent {
            peer: 3,
            instance: 2,
        };
        let instances = LiveInstances::new(3, &[(serialized, joined)]);
        let referent = instances.referent_for(joined).expect("referent");
        assert_eq!(referent, serialized);
        assert_eq!(instances.resolve(serialized), Some(joined));

        let local = reference(900);
        let referent = instances.referent_for(local).expect("referent");
        assert_eq!(referent.peer, SELF_PEER);
        assert_eq!(referent.instance, 900);
        assert_eq!(instances.resolve(referent), Some(local));
    }

    #[test]
    fn value_round_trip_preserves_tables_and_aliases() {
        let mut graph = RemoteGraph::new();
        let shared = graph.new_table();
        graph
            .insert(
                shared,
                RemoteValue::String(b"k".to_vec()),
                RemoteValue::Number(1.5),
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
        let decoded = wire_args_to_script(&wire).expect("decode");
        assert_eq!(decoded.values[0], decoded.values[1]);
        assert_eq!(decoded.values[2], RemoteValue::Bool(true));
    }

    #[test]
    fn a_table_id_outside_the_graph_is_rejected() {
        let args = RemoteArgs {
            graph: RemoteGraph::new(),
            values: vec![RemoteValue::Table(rbx_script::RemoteTableId::new(4))],
        };
        assert!(matches!(
            script_args_to_wire(&args),
            Err(NetworkError::UnknownTable(_))
        ));
    }

    #[test]
    fn kick_text_cannot_carry_control_characters() {
        assert_eq!(redact_control("a\nb\rc"), "a?b?c");
    }
}
