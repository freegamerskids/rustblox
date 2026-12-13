//! The client join state machine.

use rbx_raknet::{Address, DisconnectReason, Event as RakNetEvent, Reliability};

use crate::roblox::application::{
    ApplicationHandler, ApplicationMessage, BatchCompression, ID_DATA, ID_REPLIC_END,
    encode_batch_message, encode_chain,
};
use crate::roblox::build_security::{CRYPTO_HASH, ClientBuild};
use crate::roblox::error::{DecodeError, Error, JoinRejection};
use crate::roblox::join::{JoinData, JoinSchema, NetValueLimits};
use crate::roblox::join_security::{ChallengeSolver, SecurityError, TicketSealer};
use crate::roblox::messages::{
    Challenge, ChallengeAnswer, ClientInfo, CurrentTicket, EarlyData, FeatureReply, Globals,
    ID_CHALLENGE, ID_FEATURE_REPLY, ID_GLOBALS, ID_KICK, ID_MARKER, ID_SCHEMA, ID_SUBMIT_TICKET,
    JoinLimits, JoinRequest, PlaceNonce, SchemaInfo, SubmitTicket, decode_kick_message,
    decode_marker, decode_schema_frame, encode_marker_ack,
};
use crate::roblox::physics::{PhysicsLimits, PhysicsMessage, PhysicsPacket};
use crate::roblox::remote::{ID_REPLIC_EVENT, RemoteInstances, RemoteService};
use crate::roblox::rtcio::{RtcioClientWire, RtcioTransport};
use crate::roblox::session::SessionState;
use crate::roblox::session::wire::{ClientWire, Wire};
use crate::roblox::transport::Transport;

const ID_DATA_MESSAGE: u8 = crate::roblox::application::ID_DATA;

/// A client session's tunables and caller-supplied join material.
///
/// `Debug` redacts the ticket, security key and session id; all three are
/// zeroized on drop.
#[derive(Clone)]
pub struct ClientConfig {
    /// RakNet tunables.
    pub raknet: rbx_raknet::Config,
    /// The caller-supplied opaque join ticket. The session never parses it.
    pub ticket: Vec<u8>,
    /// Claimed Roblox user id.
    pub player_id: i64,
    /// Application protocol version word compared by the server.
    pub protocol_version: u32,
    /// The client build whose ticket-hash mixer derives the `0x8A` pair.
    pub build: ClientBuild,
    /// Opaque engine security key.
    pub security_key: Vec<u8>,
    /// Platform string.
    pub platform: Vec<u8>,
    /// Product string.
    pub product_name: Vec<u8>,
    /// Opaque session identity.
    pub session_id: Vec<u8>,
    /// Explicit `0x8A` ticket-hash words, overriding the derived pair.
    ///
    /// `None` writes the pair [`ClientConfig::build`] derives from the ticket
    /// (`build_security`). A live probe sets an explicit pair to test which
    /// words the server accepts; neither word is secret.
    pub ticket_hash_words: Option<(u64, u64)>,
    /// Explicit `0x8A` `crypto_hash` string, overriding the pinned build.
    ///
    /// `None` writes the pinned build's value, which is empty.
    pub crypto_hash: Option<Vec<u8>>,
    /// The `0x90` client information document.
    pub client_info: ClientInfo,
    /// Optional `0x92` place/nonce.
    pub place_nonce: Option<PlaceNonce>,
    /// `0x8F` spawn name; empty is legal, `None` omits the message.
    pub spawn_name: Option<Vec<u8>>,
    /// Send the `0x8F` spawn name before the `0x8A` ticket.
    pub spawn_before_ticket: bool,
    /// Optional `0xA7` early data.
    pub early_data: Option<EarlyData>,
    /// Complete messages sent before the join request, in order (the
    /// official client's `0xA8`, when one is available).
    pub preamble: Vec<Vec<u8>>,
    /// Answer to a `0x9B` challenge, when one is expected.
    pub challenge_answer: Option<u32>,
    /// Report a validation timeout after this long without a completed join.
    pub join_timeout_ms: u64,
    /// Send an empty `0x83` keepalive after this much application silence.
    pub keepalive_interval_ms: u64,
    /// Join-message policy caps.
    pub limits: JoinLimits,
    /// `0x85` codec caps.
    pub physics_limits: PhysicsLimits,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            raknet: rbx_raknet::Config::default(),
            ticket: Vec::new(),
            player_id: 0,
            protocol_version: 36,
            build: ClientBuild::Desktop,
            security_key: ClientBuild::Desktop.security_key().to_vec(),
            platform: b"rustblox".to_vec(),
            product_name: b"rustblox".to_vec(),
            session_id: Vec::new(),
            ticket_hash_words: None,
            crypto_hash: None,
            client_info: ClientInfo::new(b"{}"),
            place_nonce: None,
            spawn_name: Some(Vec::new()),
            spawn_before_ticket: false,
            early_data: None,
            preamble: Vec::new(),
            challenge_answer: None,
            join_timeout_ms: 30_000,
            keepalive_interval_ms: 10_000,
            limits: JoinLimits::DEFAULT,
            physics_limits: PhysicsLimits::DEFAULT,
        }
    }
}

impl std::fmt::Debug for ClientConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientConfig")
            .field("raknet", &self.raknet)
            .field(
                "ticket",
                &format_args!("<redacted; {} bytes>", self.ticket.len()),
            )
            .field("player_id", &self.player_id)
            .field("protocol_version", &self.protocol_version)
            .field(
                "security_key",
                &format_args!("<redacted; {} bytes>", self.security_key.len()),
            )
            .field("platform", &self.platform)
            .field("product_name", &self.product_name)
            .field(
                "session_id",
                &format_args!("<redacted; {} bytes>", self.session_id.len()),
            )
            .field("client_info", &self.client_info)
            .finish()
    }
}

impl ClientConfig {
    /// Wipes the ticket, security key and session id in place.
    /// [`ClientSession`] calls this when it is dropped.
    pub fn zeroize_secrets(&mut self) {
        use zeroize::Zeroize as _;
        self.ticket.zeroize();
        self.security_key.zeroize();
        self.session_id.zeroize();
    }

    /// Builds the `0x8A` value sent by this configuration.
    pub fn ticket_message(&self) -> SubmitTicket {
        let (hash, hash_xor) = self
            .ticket_hash_words
            .unwrap_or_else(|| self.build.ticket_hash_words(&self.ticket));
        SubmitTicket::Current(CurrentTicket {
            player_id: self.player_id,
            client_ticket: self.ticket.clone(),
            protocol_version: self.protocol_version,
            security_key: self.security_key.clone(),
            platform: self.platform.clone(),
            product_name: self.product_name.clone(),
            ticket_hash: hash,
            ticket_hash_xor: hash_xor,
            crypto_hash: self
                .crypto_hash
                .clone()
                .unwrap_or_else(|| CRYPTO_HASH.to_vec()),
            session_id: self.session_id.clone(),
        })
    }
}

/// A notice that a `0x97` schema frame arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchemaNotice {
    /// The wire form.
    pub format: rbx_raknet::roblox::SchemaFormat,
    /// The decompressed length in bytes.
    pub length: usize,
}

/// The client's view of a completed join.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientJoinInfo {
    /// The server-assigned peer id.
    pub peer_id: u32,
    /// The `0x84` marker that was acknowledged.
    pub marker: u32,
}

/// Events produced by [`ClientSession::poll`] and [`ClientSession::disconnect`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ClientEvent {
    /// The RakNet connection is established; the join messages were sent.
    Connected,
    /// The `0x93` feature reply arrived.
    FeatureReply(FeatureReply),
    /// The `0x9B` challenge arrived.
    Challenge(Challenge),
    /// The `0x81` globals and peer assignment arrived.
    Globals(Globals),
    /// The `0x97` schema frame arrived.
    Schema(SchemaNotice),
    /// The join completed after the `0x84`/`0x04` exchange.
    Joined(ClientJoinInfo),
    /// A connected-pong sample.
    Ping {
        /// Round-trip time in milliseconds.
        rtt_ms: u64,
    },
    /// The join was rejected.
    Rejected {
        /// The typed rejection.
        rejection: JoinRejection,
        /// The `0x98` kick text, when one arrived.
        kick_message: Option<String>,
    },
    /// The session closed.
    Disconnected(DisconnectReason),
}

/// A client session over a [`Transport`] and `rbx-raknet`.
pub struct ClientSession {
    wire: ClientWire,
    config: ClientConfig,
    state: SessionState,
    join_deadline_ms: Option<u64>,
    feature_reply: Option<FeatureReply>,
    globals: Option<Globals>,
    schema: Option<SchemaInfo>,
    marker: Option<u32>,
    joined: Option<ClientJoinInfo>,
    rejection: Option<JoinRejection>,
    reported_rejection: bool,
    kick_message: Option<String>,
    kicked: bool,
    handler: Option<Box<dyn ApplicationHandler>>,
    ticket_sealer: Option<Box<dyn TicketSealer>>,
    challenge_solver: Option<Box<dyn ChallengeSolver>>,
    join_data: Vec<Vec<u8>>,
    remote: RemoteService,
    last_app_sent_ms: u64,
}

impl Drop for ClientSession {
    fn drop(&mut self) {
        self.config.zeroize_secrets();
    }
}

impl ClientSession {
    /// Creates a client session.
    pub fn new(
        transport: Box<dyn Transport>,
        server: Address,
        client_guid: u64,
        config: ClientConfig,
    ) -> Self {
        let wire = Wire::client(config.raknet.clone(), client_guid, server, transport);
        Self::with_wire(ClientWire::raknet(wire), config)
    }

    /// Creates a client session over an opened RtcIo message transport.
    ///
    /// RtcIo supplies reliability and ordering itself
    /// (`docs/spec/rtcio-app.md` §4), so the session does not run `rbx-raknet`
    /// above it: the wire emits `Connected` once the application channels are
    /// open and one `ReliableOrdered` message per channel message. The
    /// `0x8A` join is the first such message (§8).
    pub fn new_rtcio(transport: RtcioTransport, config: ClientConfig) -> Self {
        let wire = ClientWire::rtcio(RtcioClientWire::new(transport));
        Self::with_wire(wire, config)
    }

    fn with_wire(wire: ClientWire, config: ClientConfig) -> Self {
        Self {
            wire,
            config,
            state: SessionState::Connecting,
            join_deadline_ms: None,
            feature_reply: None,
            globals: None,
            schema: None,
            marker: None,
            joined: None,
            rejection: None,
            reported_rejection: false,
            kick_message: None,
            kicked: false,
            handler: None,
            ticket_sealer: None,
            challenge_solver: None,
            join_data: Vec::new(),
            remote: RemoteService::new(
                crate::roblox::remote::RemoteRole::Client,
                crate::roblox::remote::RemoteLimits::default(),
            ),
            last_app_sent_ms: 0,
        }
    }

    /// Registers the application payload sink. Replaces any previous handler.
    pub fn set_application_handler(&mut self, handler: Box<dyn ApplicationHandler>) {
        self.handler = Some(handler);
    }

    /// Installs the `0x8A` sealing step for a live-profile join.
    ///
    /// Without a sealer the session sends the plaintext submit-ticket message,
    /// which is the rustblox-to-rustblox profile. The sealer is used once, when
    /// the connection is established. It must wipe any key material when it is
    /// dropped; the session cannot inspect it.
    pub fn set_ticket_sealer(&mut self, sealer: Box<dyn TicketSealer>) {
        self.ticket_sealer = Some(sealer);
    }

    /// Installs the `0x9B` challenge solver.
    ///
    /// Without a solver the session echoes
    /// [`ClientConfig::challenge_answer`](crate::roblox::ClientConfig::challenge_answer)
    /// or fails the join. The solver replaces that fixed answer with whatever
    /// message it builds.
    pub fn set_challenge_solver(&mut self, solver: Box<dyn ChallengeSolver>) {
        self.challenge_solver = Some(solver);
    }

    /// Installs the decoded join schema and instance map for remotes.
    ///
    /// `local_player` is the client's `Player` handle; it is written into the
    /// `player` argument of `RemoteOnInvokeServer`. Before this call, `0x07`
    /// chain items reach the application handler as opaque payloads.
    ///
    /// # Errors
    ///
    /// Returns an invalid-state error before the join completes.
    pub fn enable_remotes(
        &mut self,
        schema: JoinSchema,
        instances: Box<dyn RemoteInstances>,
        local_player: Option<rbx_variant::Ref>,
    ) -> Result<(), Error> {
        self.require_joined()?;
        self.remote.enable(schema, instances, local_player);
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
    /// The session wraps each `0x07` body in a `0x83` chain. Reliable bodies
    /// use the reliable-ordered lane; unreliable bodies use the unreliable
    /// lane. A body the rate bucket holds back stays queued and is sent at a
    /// later call, except an unreliable one, which is dropped.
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

    /// Application packets the RtcIo wire has delivered to this session.
    ///
    /// Zero on the RakNet path; the live probe uses it to distinguish real
    /// application bytes from local session events.
    pub fn app_packets_received(&self) -> u64 {
        self.wire.received_messages()
    }

    /// The server-assigned peer id after `0x81`.
    pub fn peer_id(&self) -> Option<u32> {
        self.globals.as_ref().map(|globals| globals.peer_id)
    }

    /// The `0x93` feature reply after it arrived.
    pub fn feature_reply(&self) -> Option<&FeatureReply> {
        self.feature_reply.as_ref()
    }

    /// The `0x81` globals after they arrived.
    pub fn globals(&self) -> Option<&Globals> {
        self.globals.as_ref()
    }

    /// The decompressed schema after `0x97`.
    pub fn schema(&self) -> Option<&SchemaInfo> {
        self.schema.as_ref()
    }

    /// The acknowledged `0x84` marker.
    pub fn marker(&self) -> Option<u32> {
        self.marker
    }

    /// The completed join, if any.
    pub fn joined(&self) -> Option<ClientJoinInfo> {
        self.joined
    }

    /// The raw `0x0B` item bodies received so far, in arrival order.
    pub fn join_data_bodies(&self) -> &[Vec<u8>] {
        &self.join_data
    }

    /// Decodes every received `0x0B` body with `schema`.
    ///
    /// Batches share one deferred-string cache, so a resolution in a later
    /// batch can satisfy a digest used in an earlier one.
    ///
    /// # Errors
    ///
    /// Returns [`crate::roblox::JoinError`] when a body is malformed or names
    /// a class, property or shared string the schema does not provide.
    pub fn decode_join_data(
        &self,
        schema: &JoinSchema,
    ) -> Result<JoinData, crate::roblox::JoinError> {
        self.decode_join_data_with_limits(schema, &NetValueLimits::DEFAULT)
    }

    /// Decodes every received `0x0B` body with explicit decoder caps.
    ///
    /// # Errors
    ///
    /// Returns [`crate::roblox::JoinError`] when a body is malformed or names
    /// a class, property or shared string the schema does not provide.
    pub fn decode_join_data_with_limits(
        &self,
        schema: &JoinSchema,
        limits: &NetValueLimits,
    ) -> Result<JoinData, crate::roblox::JoinError> {
        JoinData::decode_many(schema, &self.join_data, limits)
    }

    /// Drops the raw join-data bodies without touching the schema or globals.
    pub fn clear_join_data(&mut self) {
        self.join_data.clear();
    }

    /// Advances the session to `now_ms`, returning everything that happened.
    ///
    /// Malformed messages from the peer are returned as
    /// [`Error::Decode`]; they never panic and do not by themselves close the
    /// transport.
    pub fn poll(&mut self, now_ms: u64) -> Result<Vec<ClientEvent>, Error> {
        let mut out = Vec::new();
        if self.state == SessionState::Closed {
            return Ok(out);
        }
        self.wire.start(now_ms)?;
        if !self.terminal() {
            self.wire.receive(now_ms)?;
            self.wire.poll(now_ms)?;
        }
        self.drain(now_ms, &mut out)?;
        self.check_timeout(now_ms, &mut out)?;
        self.send_keepalive(now_ms)?;
        self.drain(now_ms, &mut out)?;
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
    /// send a session-owned id (`0x8A`, `0x93`, `0x97`, ...).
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

    /// Sends a client-to-server `0x85` physics upload on the unreliable
    /// channel.
    ///
    /// A client uploads only assemblies it owns; ownership is the caller's
    /// policy. The server relays the packet to the other clients.
    ///
    /// # Errors
    ///
    /// Returns [`Error::State`] for a server-direction packet and the typed
    /// `0x85` encoding error otherwise.
    pub fn send_physics(&mut self, now_ms: u64, packet: &PhysicsPacket) -> Result<(), Error> {
        self.require_joined()?;
        if !matches!(packet, PhysicsPacket::Client(_)) {
            return Err(Error::State(
                "a client physics upload must carry client-to-server bodies",
            ));
        }
        let bytes = PhysicsMessage::new(packet.clone()).encode(&self.config.physics_limits)?;
        self.wire.send_unreliable(now_ms, &bytes)?;
        self.last_app_sent_ms = now_ms;
        Ok(())
    }

    /// Sends one `0x85` message, preserving its optional timestamp wrapper.
    ///
    /// # Errors
    ///
    /// Returns [`Error::State`] for a server-direction payload and
    /// [`Error::Physics`] for a malformed or over-limit body.
    pub fn send_physics_message(
        &mut self,
        now_ms: u64,
        message: &PhysicsMessage,
    ) -> Result<(), Error> {
        self.require_joined()?;
        if !matches!(message.packet, PhysicsPacket::Client(_)) {
            return Err(Error::State(
                "a client physics message must carry client-to-server bodies",
            ));
        }
        let bytes = message.encode(&self.config.physics_limits)?;
        self.wire.send_unreliable(now_ms, &bytes)?;
        self.last_app_sent_ms = now_ms;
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

    /// Sends an orderly RakNet disconnect and returns the resulting events.
    pub fn disconnect(
        &mut self,
        now_ms: u64,
        reason: Option<i32>,
    ) -> Result<Vec<ClientEvent>, Error> {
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
        if self.kicked {
            return Err(Error::State("session was kicked"));
        }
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

    fn drain(&mut self, now_ms: u64, out: &mut Vec<ClientEvent>) -> Result<(), Error> {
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
        out: &mut Vec<ClientEvent>,
    ) -> Result<(), Error> {
        match event {
            RakNetEvent::Connected => self.handle_connected(now_ms, out),
            RakNetEvent::Message {
                reliability,
                payload,
                ..
            } => self.handle_message(now_ms, reliability, &payload, out),
            RakNetEvent::Ping { rtt_ms } => {
                out.push(ClientEvent::Ping { rtt_ms });
                Ok(())
            }
            RakNetEvent::Disconnected(reason) => self.handle_disconnect(reason, out),
        }
    }

    fn handle_connected(&mut self, now_ms: u64, out: &mut Vec<ClientEvent>) -> Result<(), Error> {
        if self.state != SessionState::Connecting {
            return Ok(());
        }
        self.state = SessionState::Joining;
        self.join_deadline_ms = Some(now_ms.saturating_add(self.config.join_timeout_ms));
        let ticket = self.config.ticket_message();
        let request = JoinRequest {
            early_data: self.config.early_data.as_ref(),
            client_info: &self.config.client_info,
            place_nonce: self.config.place_nonce,
            ticket: &ticket,
            spawn_name: self.config.spawn_name.as_deref(),
            spawn_before_ticket: self.config.spawn_before_ticket,
        };
        let mut messages = self.config.preamble.clone();
        messages.extend(request.messages(&self.config.limits)?);
        // Probe: write each outgoing join message to a private directory.
        if let Some(dir) = std::env::var_os("RUSTBLOX_MATRIX_DUMP_DIR") {
            for (index, message) in messages.iter().enumerate() {
                let name = format!(
                    "{index:02}-{:02x}.bin",
                    message.first().copied().unwrap_or(0)
                );
                let _ = std::fs::write(std::path::Path::new(&dir).join(name), message);
            }
        }
        for mut message in messages {
            #[cfg(debug_assertions)]
            if message.first() == Some(&ID_SUBMIT_TICKET) {
                // Check the actual varstring before sealing. Neither side of
                // this comparison may appear in a panic or a diagnostic.
                let mut reader = rbx_raknet::wire::Reader::new(&message[1..]);
                reader.var_int()?;
                let encoded = reader.var_string(self.config.limits.max_ticket_bytes)?;
                debug_assert!(
                    encoded == self.config.ticket,
                    "hashed ticket ({} bytes) differs from encoded ticket ({} bytes)",
                    self.config.ticket.len(),
                    encoded.len()
                );
            }
            if message.first() == Some(&ID_SUBMIT_TICKET)
                && let Some(sealer) = self.ticket_sealer.as_mut()
            {
                message = sealer.seal(&message)?;
            }
            self.wire.send(now_ms, &message)?;
        }
        self.last_app_sent_ms = now_ms;
        out.push(ClientEvent::Connected);
        Ok(())
    }

    fn handle_message(
        &mut self,
        now_ms: u64,
        reliability: Reliability,
        payload: &[u8],
        out: &mut Vec<ClientEvent>,
    ) -> Result<(), Error> {
        let Some((&id, _)) = payload.split_first() else {
            return Err(Error::Decode(DecodeError::Truncated {
                needed: 1,
                remaining: 0,
            }));
        };
        // Probe: write received messages to a private directory.
        if let Some(dir) = std::env::var_os("RUSTBLOX_MATRIX_DUMP_DIR") {
            static RX_INDEX: std::sync::atomic::AtomicUsize =
                std::sync::atomic::AtomicUsize::new(0);
            let index = RX_INDEX.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if index < 200 {
                let name = format!("rx{index:03}-{id:02x}.bin");
                let _ = std::fs::write(std::path::Path::new(&dir).join(name), payload);
            }
        }
        let limits = self.config.limits;
        match id {
            ID_FEATURE_REPLY => {
                let reply = FeatureReply::decode(payload, &limits)?;
                self.feature_reply = Some(reply.clone());
                out.push(ClientEvent::FeatureReply(reply));
                Ok(())
            }
            ID_GLOBALS => {
                let globals = Globals::decode(payload, &limits)?;
                self.globals = Some(globals.clone());
                out.push(ClientEvent::Globals(globals));
                self.maybe_join(now_ms, out)
            }
            ID_SCHEMA => {
                let schema = decode_schema_frame(payload, &limits)?;
                let notice = SchemaNotice {
                    format: schema.format,
                    length: schema.bytes.len(),
                };
                if let Some(handler) = self.handler.as_mut() {
                    handler.on_application(ApplicationMessage::Schema {
                        format: schema.format,
                        bytes: &schema.bytes,
                    });
                }
                self.schema = Some(schema);
                out.push(ClientEvent::Schema(notice));
                self.maybe_join(now_ms, out)
            }
            ID_MARKER => {
                let marker = decode_marker(payload)?;
                let ack = encode_marker_ack(marker);
                self.wire.send(now_ms, &ack)?;
                self.marker = Some(marker);
                self.maybe_join(now_ms, out)
            }
            ID_CHALLENGE => {
                let challenge = Challenge::decode(payload, &limits)?;
                let challenge_id = challenge.challenge;
                out.push(ClientEvent::Challenge(challenge.clone()));
                if let Some(solver) = self.challenge_solver.as_mut() {
                    let message = solver.solve(&challenge)?;
                    if message.first() != Some(&ID_CHALLENGE) {
                        return Err(Error::Security(SecurityError::Unsupported(
                            "challenge solver returned a non-0x9B message",
                        )));
                    }
                    return self.wire.send(now_ms, &message);
                }
                match self.config.challenge_answer {
                    Some(answer) => {
                        let message = ChallengeAnswer {
                            challenge: challenge_id,
                            answer,
                        }
                        .encode();
                        self.wire.send(now_ms, &message)?;
                        Ok(())
                    }
                    None => self.fail_join(now_ms, JoinRejection::ChallengeFailed, out),
                }
            }
            ID_KICK => {
                self.kick_message = Some(decode_kick_message(payload, &limits)?);
                self.kicked = true;
                Ok(())
            }
            ID_DATA_MESSAGE => {
                if self.kicked {
                    return Ok(());
                }
                self.dispatch_application(reliability, payload)
            }
            _ => {
                if self.kicked {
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
        let enabled = self.remote.is_enabled();
        let ClientSession {
            handler,
            join_data,
            remote,
            ..
        } = self;
        let mut sink = |reliability: Reliability, body: &[u8]| -> Result<(), Error> {
            remote
                .receive_item(reliability, None, body)
                .map_err(Error::from)
        };
        let sink: Option<crate::roblox::application::RemoteSink<'_>> =
            if enabled { Some(&mut sink) } else { None };
        crate::roblox::application::dispatch_with_remote(
            handler.as_deref_mut(),
            sink,
            Some(join_data),
            reliability,
            payload,
            &limits,
        )
    }

    fn maybe_join(&mut self, now_ms: u64, out: &mut Vec<ClientEvent>) -> Result<(), Error> {
        if self.state != SessionState::Joining {
            return Ok(());
        }
        let (Some(globals), Some(_), Some(marker)) =
            (self.globals.as_ref(), self.schema.as_ref(), self.marker)
        else {
            return Ok(());
        };
        let info = ClientJoinInfo {
            peer_id: globals.peer_id,
            marker,
        };
        self.state = SessionState::Joined;
        self.join_deadline_ms = None;
        self.last_app_sent_ms = now_ms;
        self.joined = Some(info);
        out.push(ClientEvent::Joined(info));
        Ok(())
    }

    fn check_timeout(&mut self, now_ms: u64, out: &mut Vec<ClientEvent>) -> Result<(), Error> {
        if self.state != SessionState::Joining {
            return Ok(());
        }
        if self
            .join_deadline_ms
            .is_some_and(|deadline| now_ms >= deadline)
        {
            self.fail_join(now_ms, JoinRejection::Timeout, out)?;
        }
        Ok(())
    }

    fn fail_join(
        &mut self,
        now_ms: u64,
        rejection: JoinRejection,
        out: &mut Vec<ClientEvent>,
    ) -> Result<(), Error> {
        if self.reported_rejection {
            return Ok(());
        }
        self.reported_rejection = true;
        self.rejection = Some(rejection);
        out.push(ClientEvent::Rejected {
            rejection,
            kick_message: self.kick_message.take(),
        });
        self.state = SessionState::Closing;
        self.wire.close(now_ms, Some(rejection.reason_code()))?;
        self.drain(now_ms, out)
    }

    fn send_keepalive(&mut self, now_ms: u64) -> Result<(), Error> {
        if self.state != SessionState::Joined || self.kicked {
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
        out: &mut Vec<ClientEvent>,
    ) -> Result<(), Error> {
        if self.state == SessionState::Closed {
            return Ok(());
        }
        let was_joined = self.state == SessionState::Joined;
        self.remote.disconnect();
        self.state = SessionState::Closed;
        if !was_joined && !self.reported_rejection {
            let rejection = self
                .rejection
                .or_else(|| JoinRejection::from_disconnect_reason(&reason));
            if let Some(rejection) = rejection {
                self.reported_rejection = true;
                out.push(ClientEvent::Rejected {
                    rejection,
                    kick_message: self.kick_message.take(),
                });
            } else if self.kick_message.is_some() {
                self.reported_rejection = true;
                out.push(ClientEvent::Rejected {
                    rejection: JoinRejection::Other(0),
                    kick_message: self.kick_message.take(),
                });
            }
        }
        out.push(ClientEvent::Disconnected(reason));
        Ok(())
    }
}

impl std::fmt::Debug for ClientSession {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ClientSession")
            .field("state", &self.state)
            .field("joined", &self.joined)
            .field("peer_id", &self.peer_id())
            .field("mtu", &self.mtu())
            .finish()
    }
}
