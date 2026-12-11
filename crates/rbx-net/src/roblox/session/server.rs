//! The server join state machine and ticket boundary.

use rbx_raknet::{DisconnectReason, Event as RakNetEvent, Reliability};

use crate::roblox::application::{
    ApplicationHandler, BatchCompression, ID_DATA, ID_REPLIC_END, encode_batch_message,
    encode_chain,
};
use crate::roblox::error::{DecodeError, Error, JoinRejection};
use crate::roblox::join::{ID_REPLIC_JOIN_DATA, JoinData, JoinSchema, NetValueLimits};
use crate::roblox::messages::{
    Challenge, ChallengeAnswer, ClientInfo, EarlyData, FeatureReply, Globals, ID_CHALLENGE,
    ID_CLIENT_INFO, ID_EARLY_DATA, ID_MARKER_ACK, ID_PLACE_NONCE, ID_SPAWN_NAME, ID_SUBMIT_TICKET,
    JoinLimits, JoinReply, PlaceNonce, SpawnName, SubmitTicket, decode_marker_ack,
    encode_kick_message,
};
use crate::roblox::physics::{PhysicsLimits, PhysicsMessage, PhysicsPacket, PhysicsSnapshot};
use crate::roblox::remote::{ID_REPLIC_EVENT, RemoteInstances, RemoteService};
use crate::roblox::session::wire::Wire;
use crate::roblox::session::{
    REJECT_LINGER_MS, SessionState, TicketRequest, TicketVerdict, TicketVerifier, VerifiedIdentity,
};
use crate::roblox::transport::Transport;
use crate::roblox::visual::{
    NetworkStateUpdate, VisualQueue, VisualUpdate, channel::ID_REPLIC_PROP,
};

/// A configured `0x9B` challenge and the answer the server expects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChallengePolicy {
    /// The challenge sent to the client.
    pub challenge: Challenge,
    /// The answer the client must return; rustblox implements no solver.
    pub expected_answer: u32,
}

/// A server session's tunables and join reply material.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    /// RakNet tunables.
    pub raknet: rbx_raknet::Config,
    /// The `0x93` feature reply.
    pub feature_reply: FeatureReply,
    /// The `0x81` globals, peer id and service roots.
    pub globals: Globals,
    /// The decompressed `0x97` schema and snapshot.
    pub schema: Vec<u8>,
    /// The `0x84` marker.
    pub marker: u32,
    /// An optional `0x9B` challenge; absent by default, as section 8.9.4 says.
    pub challenge: Option<ChallengePolicy>,
    /// The application protocol version a `0x8A` must carry.
    pub protocol_version: u32,
    /// Reject a join that has not completed after this long.
    pub join_timeout_ms: u64,
    /// Send an empty `0x83` keepalive after this much application silence.
    pub keepalive_interval_ms: u64,
    /// Join-message policy caps.
    pub limits: JoinLimits,
    /// `0x85` and specialised-property codec caps.
    pub physics_limits: PhysicsLimits,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            raknet: rbx_raknet::Config::default(),
            feature_reply: FeatureReply::default(),
            globals: Globals::default(),
            schema: Vec::new(),
            marker: 1,
            challenge: None,
            protocol_version: 36,
            join_timeout_ms: 30_000,
            keepalive_interval_ms: 10_000,
            limits: JoinLimits::DEFAULT,
            physics_limits: PhysicsLimits::DEFAULT,
        }
    }
}

/// The server's view of a completed join.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerJoinInfo {
    /// The identity the verifier accepted.
    pub identity: VerifiedIdentity,
    /// The peer id sent in `0x81`.
    pub peer_id: u32,
}

/// Events produced by [`ServerSession::poll`], [`ServerSession::reject`] and
/// [`ServerSession::disconnect`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ServerEvent {
    /// The RakNet connection is established.
    Connected,
    /// The `0xA7` early data arrived.
    EarlyData(EarlyData),
    /// The `0x90` client information arrived.
    ClientInfo(ClientInfo),
    /// The `0x92` place/nonce arrived.
    PlaceNonce(i64),
    /// The `0x8F` spawn name arrived.
    SpawnName(Vec<u8>),
    /// The ticket verifier accepted the join.
    TicketAccepted(VerifiedIdentity),
    /// The `0x04` marker echo completed the join.
    Joined(ServerJoinInfo),
    /// A connected-pong sample.
    Ping {
        /// Round-trip time in milliseconds.
        rtt_ms: u64,
    },
    /// The join was rejected, either locally or by the verifier.
    Rejected {
        /// The typed rejection.
        rejection: JoinRejection,
        /// The kick text sent in `0x98`.
        kick_message: Option<String>,
    },
    /// The session closed.
    Disconnected(DisconnectReason),
}

/// A server session over a [`Transport`] and `rbx-raknet`.
pub struct ServerSession {
    wire: Wire,
    config: ServerConfig,
    verifier: Box<dyn TicketVerifier>,
    state: SessionState,
    join_deadline_ms: Option<u64>,
    early_data: Option<EarlyData>,
    client_info: Option<ClientInfo>,
    place_nonce: Option<i64>,
    spawn_name: Option<Vec<u8>>,
    identity: Option<VerifiedIdentity>,
    feature_reply_sent: bool,
    challenge_sent: bool,
    challenge_passed: bool,
    post_join_sent: bool,
    joined: Option<ServerJoinInfo>,
    rejection: Option<JoinRejection>,
    reported_rejection: bool,
    pending_close_ms: Option<u64>,
    kick_message: Option<String>,
    handler: Option<Box<dyn ApplicationHandler>>,
    remote: RemoteService,
    last_app_sent_ms: u64,
}

impl ServerSession {
    /// Creates a server session for one peer.
    pub fn new(
        transport: Box<dyn Transport>,
        server_guid: u64,
        config: ServerConfig,
        verifier: Box<dyn TicketVerifier>,
    ) -> Self {
        let wire = Wire::server(config.raknet.clone(), server_guid, transport);
        Self {
            wire,
            config,
            verifier,
            state: SessionState::Connecting,
            join_deadline_ms: None,
            early_data: None,
            client_info: None,
            place_nonce: None,
            spawn_name: None,
            identity: None,
            feature_reply_sent: false,
            challenge_sent: false,
            challenge_passed: false,
            post_join_sent: false,
            joined: None,
            rejection: None,
            reported_rejection: false,
            pending_close_ms: None,
            kick_message: None,
            handler: None,
            remote: RemoteService::new(
                crate::roblox::remote::RemoteRole::Server,
                crate::roblox::remote::RemoteLimits::default(),
            ),
            last_app_sent_ms: 0,
        }
    }

    /// Registers the application payload sink. Replaces any previous handler.
    pub fn set_application_handler(&mut self, handler: Box<dyn ApplicationHandler>) {
        self.handler = Some(handler);
    }

    /// Installs the decoded join schema and instance map for remotes.
    ///
    /// Before this call, `0x07` chain items reach the application handler as
    /// opaque payloads. The sender of an invocation or event is always this
    /// connection's verified player, not the wire's `player` referent.
    ///
    /// # Errors
    ///
    /// Returns an invalid-state error before the join completes.
    pub fn enable_remotes(
        &mut self,
        schema: JoinSchema,
        instances: Box<dyn RemoteInstances>,
    ) -> Result<(), Error> {
        self.require_joined()?;
        self.remote.enable(schema, instances, None);
        Ok(())
    }

    /// The remote service, for inspection.
    pub fn remote(&self) -> &RemoteService {
        &self.remote
    }

    /// The remote service, for the script-facing boundary calls.
    pub fn remote_mut(&mut self) -> &mut RemoteService {
        &mut self.remote
    }

    /// Sends the remote bodies the frame's send point releases.
    ///
    /// The session wraps each `0x07` body in a `0x83` chain. Reliable events
    /// and function calls use the reliable-ordered lane; unreliable events use
    /// the unreliable lane. Server-to-client traffic has no documented fixed
    /// rate cap, so the service never delays it.
    ///
    /// # Errors
    ///
    /// Returns an invalid-state error before the join completes or a chain
    /// encoding error.
    pub fn send_remotes(&mut self, now_ms: u64) -> Result<usize, Error> {
        if !self.remote.is_enabled() {
            return Ok(0);
        }
        self.require_joined()?;
        let outgoing = self.remote.take_outgoing(now_ms);
        let limits = self.config.raknet.limits;
        let sent = outgoing.len();
        for item in outgoing {
            let message = encode_chain(&[(ID_REPLIC_EVENT, item.body.as_slice())], &limits)?;
            if item.reliable {
                self.wire.send(now_ms, &message)?;
            } else {
                self.wire.send_unreliable(now_ms, &message)?;
            }
        }
        if sent > 0 {
            self.last_app_sent_ms = now_ms;
        }
        Ok(sent)
    }

    /// The current high-level state.
    pub fn state(&self) -> SessionState {
        self.state
    }

    /// True once the join completed.
    pub fn is_joined(&self) -> bool {
        self.state.is_joined()
    }

    /// The negotiated MTU once RakNet selected one.
    pub fn mtu(&self) -> Option<u16> {
        self.wire.mtu()
    }

    /// The verified identity after the verifier accepted.
    pub fn identity(&self) -> Option<VerifiedIdentity> {
        self.identity
    }

    /// The `0x90` client information after it arrived.
    pub fn client_info(&self) -> Option<&ClientInfo> {
        self.client_info.as_ref()
    }

    /// The `0x92` place/nonce after it arrived.
    pub fn place_nonce(&self) -> Option<i64> {
        self.place_nonce
    }

    /// The `0x8F` spawn name after it arrived.
    pub fn spawn_name(&self) -> Option<&[u8]> {
        self.spawn_name.as_deref()
    }

    /// The `0xA7` early data after it arrived.
    pub fn early_data(&self) -> Option<&EarlyData> {
        self.early_data.as_ref()
    }

    /// The completed join, if any.
    pub fn joined(&self) -> Option<ServerJoinInfo> {
        self.joined
    }

    /// Advances the session to `now_ms`, returning everything that happened.
    pub fn poll(&mut self, now_ms: u64) -> Result<Vec<ServerEvent>, Error> {
        let mut out = Vec::new();
        if self.state == SessionState::Closed {
            return Ok(out);
        }
        if !self.terminal() {
            self.wire.receive(now_ms)?;
            self.wire.poll(now_ms)?;
        }
        self.drain(now_ms, &mut out)?;
        self.check_timeout(now_ms, &mut out)?;
        self.finish_rejection(now_ms, &mut out)?;
        self.send_keepalive(now_ms)?;
        self.drain(now_ms, &mut out)?;
        Ok(out)
    }

    /// Rejects the join with a typed reason.
    ///
    /// The kick is a reliable `0x98`; the `0x15` disconnect follows after
    /// [`REJECT_LINGER_MS`] so the kick can be acknowledged first.
    pub fn reject(
        &mut self,
        now_ms: u64,
        rejection: JoinRejection,
    ) -> Result<Vec<ServerEvent>, Error> {
        let mut out = Vec::new();
        self.begin_reject(now_ms, rejection, &mut out)?;
        Ok(out)
    }

    /// Sends one opaque `0x83` chain on the reliable-ordered channel.
    pub fn send_chain(&mut self, now_ms: u64, items: &[(u8, &[u8])]) -> Result<(), Error> {
        self.require_joined()?;
        let message = crate::roblox::application::encode_chain(items, &self.config.raknet.limits)?;
        self.wire.send(now_ms, &message)?;
        self.last_app_sent_ms = now_ms;
        Ok(())
    }

    /// Sends one opaque application message.
    ///
    /// The session does not interpret the bytes. A caller must not use this to
    /// send a session-owned id (`0x93`, `0x81`, `0x97`, `0x84`, ...).
    pub fn send_raw(&mut self, now_ms: u64, message: &[u8]) -> Result<(), Error> {
        self.require_joined()?;
        if message.is_empty() {
            return Err(Error::Decode(DecodeError::Truncated {
                needed: 1,
                remaining: 0,
            }));
        }
        self.wire.send(now_ms, message)?;
        self.last_app_sent_ms = now_ms;
        Ok(())
    }

    /// Encodes `data` against `schema` and sends it as one or more `0x0B`
    /// `ID_REPLIC_JOIN_DATA` batches on the reliable-ordered channel.
    ///
    /// Batches are split only when the encoded body would not fit the
    /// negotiated chain and message caps. Every batch carries its own count,
    /// zstd frame and deferred-string resolutions, so a receiver may apply
    /// them in order. The caller still sends the `0x10` completion tag after
    /// the last batch; this method does not invent one.
    ///
    /// # Errors
    ///
    /// Returns the session's state or transport failure, or
    /// [`Error::Join`](crate::roblox::Error::Join) when the snapshot cannot be
    /// encoded.
    pub fn send_join_data(
        &mut self,
        now_ms: u64,
        data: &JoinData,
        schema: &JoinSchema,
    ) -> Result<(), Error> {
        self.require_joined()?;
        let limits = self.config.raknet.limits;
        let max_body = limits
            .max_chain_bytes
            .min(limits.max_message_bytes)
            .saturating_sub(3);
        let batches = data.encode_batches(schema, &NetValueLimits::DEFAULT, max_body)?;
        for body in batches {
            self.send_chain(now_ms, &[(ID_REPLIC_JOIN_DATA, body.as_slice())])?;
        }
        Ok(())
    }

    /// Sends one compressed `0x83/0x16` batch.
    pub fn send_batch(
        &mut self,
        now_ms: u64,
        algorithm: BatchCompression,
        bytes: &[u8],
    ) -> Result<(), Error> {
        self.require_joined()?;
        let message = encode_batch_message(algorithm, bytes, &self.config.raknet.limits)?;
        self.wire.send(now_ms, &message)?;
        self.last_app_sent_ms = now_ms;
        Ok(())
    }

    /// Sends a server-to-client `0x85` physics message on the unreliable
    /// channel.
    ///
    /// # Errors
    ///
    /// Returns [`Error::State`] for a client-direction packet and the typed
    /// `0x85` encoding error otherwise.
    pub fn send_physics(&mut self, now_ms: u64, packet: &PhysicsPacket) -> Result<(), Error> {
        self.send_physics_message(now_ms, &PhysicsMessage::new(packet.clone()))
    }

    /// Sends one `0x85` message, preserving its optional timestamp wrapper.
    ///
    /// # Errors
    ///
    /// Returns [`Error::State`] for a client-direction payload and
    /// [`Error::Physics`] for a malformed or over-limit body.
    pub fn send_physics_message(
        &mut self,
        now_ms: u64,
        message: &PhysicsMessage,
    ) -> Result<(), Error> {
        self.require_joined()?;
        if !matches!(message.packet, PhysicsPacket::Server(_)) {
            return Err(Error::State(
                "a server physics message must carry server-to-client bodies",
            ));
        }
        let bytes = message.encode(&self.config.physics_limits)?;
        self.wire.send_unreliable(now_ms, &bytes)?;
        self.last_app_sent_ms = now_ms;
        Ok(())
    }

    /// Encodes and sends every message of a physics snapshot.
    ///
    /// The snapshot is split at body boundaries. A host that serves several
    /// clients should encode once with [`PhysicsSnapshot::encode_packets`]
    /// and send each message through [`ServerSession::send_unreliable_raw`].
    ///
    /// # Errors
    ///
    /// Returns the typed snapshot encoding error.
    pub fn send_physics_snapshot(
        &mut self,
        now_ms: u64,
        snapshot: &PhysicsSnapshot,
    ) -> Result<usize, Error> {
        let packets = snapshot.encode_packets(&self.config.physics_limits)?;
        self.send_physics_packets(now_ms, &packets)
    }

    /// Sends pre-encoded `0x85` messages on the unreliable channel.
    ///
    /// # Errors
    ///
    /// Returns the session state error when the join is not complete.
    pub fn send_physics_packets(
        &mut self,
        now_ms: u64,
        packets: &[Vec<u8>],
    ) -> Result<usize, Error> {
        self.require_joined()?;
        let sent = packets.len();
        for packet in packets {
            self.wire.send_unreliable(now_ms, packet)?;
        }
        if sent > 0 {
            self.last_app_sent_ms = now_ms;
        }
        Ok(sent)
    }

    /// Sends one already-encoded unreliable application message.
    ///
    /// The session does not interpret the bytes. Use this for a shared
    /// physics broadcast that should be encoded only once for every client.
    ///
    /// # Errors
    ///
    /// Returns the session state error when the join is not complete or the
    /// transport rejects the message.
    pub fn send_unreliable_raw(&mut self, now_ms: u64, message: &[u8]) -> Result<(), Error> {
        self.require_joined()?;
        if message.is_empty() {
            return Err(Error::Decode(DecodeError::Truncated {
                needed: 1,
                remaining: 0,
            }));
        }
        self.wire.send_unreliable(now_ms, message)?;
        self.last_app_sent_ms = now_ms;
        Ok(())
    }

    /// Sends a coalesced visual update queue as `0x03` items on the
    /// reliable-ordered chain.
    ///
    /// # Errors
    ///
    /// Returns the typed visual encoding error or a session state error.
    pub fn send_visual_queue(
        &mut self,
        now_ms: u64,
        schema: &JoinSchema,
        queue: &VisualQueue,
        limits: &NetValueLimits,
    ) -> Result<(), Error> {
        let bodies = queue.encode_bodies(schema, limits)?;
        self.send_specialized_bodies(now_ms, &bodies)
    }

    /// Sends one visual update.
    ///
    /// # Errors
    ///
    /// Returns the typed visual encoding error or a session state error.
    pub fn send_visual_update(
        &mut self,
        now_ms: u64,
        schema: &JoinSchema,
        class: &str,
        update: &VisualUpdate,
        limits: &NetValueLimits,
    ) -> Result<(), Error> {
        let body = update.encode_body(schema, class, limits)?;
        self.send_specialized_bodies(now_ms, &[body])
    }

    /// Sends one network-state update (`NetworkOwnerV3`,
    /// `NetworkIsSleeping`) as `0x03` items.
    ///
    /// # Errors
    ///
    /// Returns the typed visual encoding error or a session state error.
    pub fn send_network_state(
        &mut self,
        now_ms: u64,
        schema: &JoinSchema,
        class: &str,
        update: &NetworkStateUpdate,
        limits: &NetValueLimits,
    ) -> Result<(), Error> {
        let bodies = update.encode_bodies(schema, class, limits)?;
        self.send_specialized_bodies(now_ms, &bodies)
    }

    /// Sends already-encoded `0x03` bodies in one reliable-ordered chain.
    ///
    /// # Errors
    ///
    /// Returns a session state or chain encoding error.
    pub fn send_specialized_bodies(
        &mut self,
        now_ms: u64,
        bodies: &[Vec<u8>],
    ) -> Result<(), Error> {
        self.require_joined()?;
        if bodies.is_empty() {
            return Ok(());
        }
        let items: Vec<(u8, &[u8])> = bodies
            .iter()
            .map(|body| (ID_REPLIC_PROP, body.as_slice()))
            .collect();
        self.send_chain(now_ms, &items)
    }

    /// Sends an orderly RakNet disconnect and returns the resulting events.
    pub fn disconnect(
        &mut self,
        now_ms: u64,
        reason: Option<i32>,
    ) -> Result<Vec<ServerEvent>, Error> {
        let mut out = Vec::new();
        if self.state == SessionState::Closed {
            return Ok(out);
        }
        self.state = SessionState::Closing;
        self.wire.close(now_ms, reason)?;
        self.drain(now_ms, &mut out)?;
        Ok(out)
    }

    fn require_joined(&self) -> Result<(), Error> {
        if self.state != SessionState::Joined {
            return Err(Error::State(
                "application messages require a joined session",
            ));
        }
        Ok(())
    }

    fn terminal(&self) -> bool {
        matches!(self.state, SessionState::Closing | SessionState::Closed)
            || self.wire.state() == rbx_raknet::State::Closing
    }

    fn reply(&self) -> JoinReply<'_> {
        JoinReply {
            feature_reply: &self.config.feature_reply,
            challenge: self
                .config
                .challenge
                .as_ref()
                .map(|policy| &policy.challenge),
            globals: &self.config.globals,
            schema: &self.config.schema,
            marker: self.config.marker,
        }
    }

    fn drain(&mut self, now_ms: u64, out: &mut Vec<ServerEvent>) -> Result<(), Error> {
        loop {
            let events = self.wire.take_events();
            if events.is_empty() {
                return Ok(());
            }
            for event in events {
                self.handle_raknet(now_ms, event, out)?;
            }
        }
    }

    fn handle_raknet(
        &mut self,
        now_ms: u64,
        event: RakNetEvent,
        out: &mut Vec<ServerEvent>,
    ) -> Result<(), Error> {
        match event {
            RakNetEvent::Connected => self.handle_connected(now_ms, out),
            RakNetEvent::Message {
                reliability,
                payload,
                ..
            } => self.handle_message(now_ms, reliability, &payload, out),
            RakNetEvent::Ping { rtt_ms } => {
                out.push(ServerEvent::Ping { rtt_ms });
                Ok(())
            }
            RakNetEvent::Disconnected(reason) => self.handle_disconnect(reason, out),
        }
    }

    fn handle_connected(&mut self, now_ms: u64, out: &mut Vec<ServerEvent>) -> Result<(), Error> {
        if self.state != SessionState::Connecting {
            return Ok(());
        }
        self.state = SessionState::Joining;
        self.join_deadline_ms = Some(now_ms.saturating_add(self.config.join_timeout_ms));
        out.push(ServerEvent::Connected);
        Ok(())
    }

    fn handle_message(
        &mut self,
        now_ms: u64,
        reliability: Reliability,
        payload: &[u8],
        out: &mut Vec<ServerEvent>,
    ) -> Result<(), Error> {
        let Some((&id, _)) = payload.split_first() else {
            return Err(Error::Decode(DecodeError::Truncated {
                needed: 1,
                remaining: 0,
            }));
        };
        let limits = self.config.limits;
        match id {
            ID_EARLY_DATA => {
                let early = EarlyData::decode(payload, &limits)?;
                self.early_data = Some(early.clone());
                out.push(ServerEvent::EarlyData(early));
                Ok(())
            }
            ID_CLIENT_INFO => {
                let info = ClientInfo::decode(payload, &limits)?;
                self.client_info = Some(info.clone());
                out.push(ServerEvent::ClientInfo(info));
                if self.state == SessionState::Joining {
                    self.send_feature_reply(now_ms)?;
                    self.maybe_start_post_join(now_ms)?;
                }
                Ok(())
            }
            ID_PLACE_NONCE => {
                let nonce = PlaceNonce::decode(payload)?;
                self.place_nonce = Some(nonce.value);
                out.push(ServerEvent::PlaceNonce(nonce.value));
                Ok(())
            }
            ID_SPAWN_NAME => {
                let spawn = SpawnName::decode(payload, &limits)?;
                self.spawn_name = Some(spawn.name.clone());
                out.push(ServerEvent::SpawnName(spawn.name.clone()));
                Ok(())
            }
            ID_SUBMIT_TICKET => {
                self.handle_ticket(now_ms, payload, out)?;
                Ok(())
            }
            ID_CHALLENGE => {
                self.handle_challenge_answer(now_ms, payload, out)?;
                Ok(())
            }
            ID_MARKER_ACK => {
                let marker = decode_marker_ack(payload)?;
                if self.state != SessionState::Joining || !self.post_join_sent {
                    return Ok(());
                }
                if marker != self.config.marker {
                    return Err(Error::State("marker acknowledgement does not match"));
                }
                let Some(identity) = self.identity else {
                    return Err(Error::State("joined without a verified identity"));
                };
                let info = ServerJoinInfo {
                    identity,
                    peer_id: self.config.globals.peer_id,
                };
                self.state = SessionState::Joined;
                self.join_deadline_ms = None;
                self.joined = Some(info);
                self.last_app_sent_ms = now_ms;
                out.push(ServerEvent::Joined(info));
                Ok(())
            }
            ID_DATA => {
                if self.identity.is_none() {
                    return Err(Error::State("application data before ticket acceptance"));
                }
                if self.state == SessionState::Rejecting {
                    return Ok(());
                }
                self.dispatch_application(reliability, payload)
            }
            _ => {
                if self.identity.is_none() {
                    return Ok(());
                }
                self.dispatch_application(reliability, payload)
            }
        }
    }

    fn dispatch_application(
        &mut self,
        reliability: Reliability,
        payload: &[u8],
    ) -> Result<(), Error> {
        let limits = self.config.raknet.limits;
        let sender = self.identity.map(|identity| identity.player_id);
        let enabled = self.remote.is_enabled();
        let ServerSession {
            handler, remote, ..
        } = self;
        let mut sink = |reliability: Reliability, body: &[u8]| -> Result<(), Error> {
            remote
                .receive_item(reliability, sender, body)
                .map_err(Error::from)
        };
        let sink: Option<crate::roblox::application::RemoteSink<'_>> =
            if enabled { Some(&mut sink) } else { None };
        crate::roblox::application::dispatch_with_remote(
            handler.as_deref_mut(),
            sink,
            None,
            reliability,
            payload,
            &limits,
        )
    }

    fn handle_ticket(
        &mut self,
        now_ms: u64,
        payload: &[u8],
        out: &mut Vec<ServerEvent>,
    ) -> Result<(), Error> {
        if self.state != SessionState::Joining || self.identity.is_some() {
            return Ok(());
        }
        let ticket = SubmitTicket::decode(payload, &self.config.limits)?;
        if ticket.protocol_version() != self.config.protocol_version {
            self.begin_reject(now_ms, JoinRejection::VersionMismatch, out)?;
            return Ok(());
        }
        let request: TicketRequest<'_> = ticket.request();
        let verdict = self.verifier.verify(&request);
        match verdict {
            TicketVerdict::Accepted(identity) => {
                self.identity = Some(identity);
                out.push(ServerEvent::TicketAccepted(identity));
                self.maybe_start_post_join(now_ms)?;
                Ok(())
            }
            TicketVerdict::Rejected(rejection) => {
                self.begin_reject(now_ms, rejection, out)?;
                Ok(())
            }
        }
    }

    fn send_feature_reply(&mut self, now_ms: u64) -> Result<(), Error> {
        if self.feature_reply_sent {
            return Ok(());
        }
        let message = self.reply().feature_message(&self.config.limits)?;
        self.wire.send(now_ms, &message)?;
        self.feature_reply_sent = true;
        Ok(())
    }

    fn maybe_start_post_join(&mut self, now_ms: u64) -> Result<(), Error> {
        if self.state != SessionState::Joining {
            return Ok(());
        }
        if self.identity.is_none() || !self.feature_reply_sent || self.post_join_sent {
            return Ok(());
        }
        if self.config.challenge.is_some() && !self.challenge_passed {
            if !self.challenge_sent {
                let message = self
                    .reply()
                    .challenge_message(&self.config.limits)?
                    .ok_or(Error::State("challenge policy has no challenge"))?;
                self.wire.send(now_ms, &message)?;
                self.challenge_sent = true;
            }
            return Ok(());
        }
        let messages = self.reply().post_challenge_messages(&self.config.limits)?;
        for message in messages {
            self.wire.send(now_ms, &message)?;
        }
        self.post_join_sent = true;
        Ok(())
    }

    fn handle_challenge_answer(
        &mut self,
        now_ms: u64,
        payload: &[u8],
        out: &mut Vec<ServerEvent>,
    ) -> Result<(), Error> {
        let Some(policy) = self.config.challenge.clone() else {
            return Ok(());
        };
        let answer = ChallengeAnswer::decode(payload)?;
        if answer.challenge != policy.challenge.challenge || answer.answer != policy.expected_answer
        {
            self.begin_reject(now_ms, JoinRejection::ChallengeFailed, out)?;
            return Ok(());
        }
        self.challenge_passed = true;
        self.maybe_start_post_join(now_ms)
    }

    fn begin_reject(
        &mut self,
        now_ms: u64,
        rejection: JoinRejection,
        out: &mut Vec<ServerEvent>,
    ) -> Result<(), Error> {
        if self.state == SessionState::Closed
            || self.state == SessionState::Rejecting
            || self.reported_rejection
        {
            return Ok(());
        }
        let text = rejection.message().as_bytes();
        let kick = encode_kick_message(text, &self.config.limits)?;
        self.wire.send(now_ms, &kick)?;
        self.rejection = Some(rejection);
        self.reported_rejection = true;
        self.kick_message = Some(rejection.message().to_owned());
        out.push(ServerEvent::Rejected {
            rejection,
            kick_message: self.kick_message.clone(),
        });
        self.state = SessionState::Rejecting;
        self.pending_close_ms = Some(now_ms.saturating_add(REJECT_LINGER_MS));
        Ok(())
    }

    fn finish_rejection(&mut self, now_ms: u64, out: &mut Vec<ServerEvent>) -> Result<(), Error> {
        let Some(close_at) = self.pending_close_ms else {
            return Ok(());
        };
        if now_ms < close_at {
            return Ok(());
        }
        self.pending_close_ms = None;
        let Some(rejection) = self.rejection else {
            return Ok(());
        };
        self.state = SessionState::Closing;
        self.wire.close(now_ms, Some(rejection.reason_code()))?;
        self.drain(now_ms, out)
    }

    fn check_timeout(&mut self, now_ms: u64, out: &mut Vec<ServerEvent>) -> Result<(), Error> {
        if self.state != SessionState::Joining {
            return Ok(());
        }
        if self
            .join_deadline_ms
            .is_some_and(|deadline| now_ms >= deadline)
        {
            self.begin_reject(now_ms, JoinRejection::Timeout, out)?;
        }
        Ok(())
    }

    fn send_keepalive(&mut self, now_ms: u64) -> Result<(), Error> {
        if self.state != SessionState::Joined {
            return Ok(());
        }
        if now_ms.saturating_sub(self.last_app_sent_ms) < self.config.keepalive_interval_ms {
            return Ok(());
        }
        self.wire.send(now_ms, &[ID_DATA, ID_REPLIC_END])?;
        self.last_app_sent_ms = now_ms;
        Ok(())
    }

    fn handle_disconnect(
        &mut self,
        reason: DisconnectReason,
        out: &mut Vec<ServerEvent>,
    ) -> Result<(), Error> {
        if self.state == SessionState::Closed {
            return Ok(());
        }
        self.state = SessionState::Closed;
        out.push(ServerEvent::Disconnected(reason));
        Ok(())
    }
}

impl std::fmt::Debug for ServerSession {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ServerSession")
            .field("state", &self.state)
            .field("joined", &self.joined)
            .field("identity", &self.identity)
            .field("mtu", &self.mtu())
            .finish()
    }
}
