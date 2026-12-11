//! The live Roblox client path: ticket, transport, join snapshot, and scripts.
//!
//! This module is the real client behind `player join` and `player play
//! --join`. It acquires nothing itself: a caller hands it a [`PlaceTicket`]
//! from [`crate::engine::auth`]. The ticket's advertised game server is
//! contacted over a UDP RakNet transport, the session runs to `Joined`, the
//! `0x0B` join data is decoded against the server's `0x97` schema, and the
//! resulting `rbx_formats::Tree` is imported into a reflection-backed
//! `rbx_dom::Dom`.
//!
//! A client [`Engine`] then owns the tree in [`ScriptContextKind::Client`]
//! mode. The private network bridge implements
//! [`rbx_script::NetworkService`], applies `0x85` physics and `0x03`
//! specialised property updates during the receive row, and flushes remote
//! calls and the local character's assembly state at the send row.
//!
//! The host is deterministic when driven with explicit deltas: every frame
//! advances a caller-owned millisecond clock. [`LiveClient::connect`] is the
//! convenience wall-clock join used by the command line; tests drive
//! [`PendingJoin::poll`] and [`LiveClient::advance`] themselves.

mod net;

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::fmt;
use std::io;
use std::net::{SocketAddr, ToSocketAddrs};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rbx_dom::{Dom, Instance};
use rbx_formats::dom::ImportReport;
use rbx_net::roblox::join::NetValueLimits;
use rbx_net::roblox::{
    ApplicationMessage, ClientConfig, ClientEvent, ClientInfo, ClientSession, JoinError,
    JoinLimits, JoinRejection, JoinSchema, PlaceNonce, Referent, UdpTransport, with_remote_events,
};
use rbx_raknet::{Address, DisconnectReason};
use rbx_script::{ErrorRecord, NetworkError, NetworkService, OutputRecord, ScriptContextKind};
use rbx_variant::{Ref, Variant};

use super::auth::{PlaceJoin, PlaceTicket};
use super::{Engine, EngineError, PlaceClasses};
use net::{LiveMessage, LiveNetwork, LiveNetworkSetup};

/// The application protocol version the live client claims.
pub const LIVE_PROTOCOL_VERSION: u32 = 36;
/// The real-time budget for a command-line join, in milliseconds.
pub const LIVE_JOIN_TIMEOUT_MS: u64 = 45_000;
/// The delay between polls of the wall-clock join loop.
const LIVE_JOIN_POLL: Duration = Duration::from_millis(2);

/// A failure to connect, decode or run a live client.
pub enum LiveError {
    /// The ticket's non-secret join metadata cannot describe a session.
    Config(String),
    /// A required join-response field was absent.
    MissingMetadata(&'static str),
    /// The join response has no usable game-server address.
    ServerAddress,
    /// The local UDP socket could not be bound.
    Bind(io::ErrorKind),
    /// The session or transport failed.
    Session(rbx_net::roblox::Error),
    /// The join schema or snapshot could not be decoded.
    Join(JoinError),
    /// The join snapshot could not be imported.
    Export(rbx_formats::dom::ExportError),
    /// The instance tree rejected an import or container operation.
    Dom(rbx_dom::DomError),
    /// The client script host could not be created.
    Engine(EngineError),
    /// The server rejected the join.
    Rejected {
        /// The typed rejection.
        rejection: JoinRejection,
        /// The server's `0x98` kick text, when present.
        kick_message: Option<String>,
    },
    /// The connection closed before or after the join.
    Disconnected(DisconnectReason),
    /// The server sent a `0x9B` challenge this client cannot solve.
    ChallengeUnsupported,
    /// The join did not complete in the caller's budget.
    Timeout,
    /// The caller asked to build the client before the join completed.
    NotJoined,
    /// The server completed the join without sending any join data.
    MissingJoinData,
}

impl fmt::Display for LiveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(message) => formatter.write_str(message),
            Self::MissingMetadata(field) => {
                write!(formatter, "the join response is missing {field}")
            }
            Self::ServerAddress => {
                formatter.write_str("the join response has no usable game-server address")
            }
            Self::Bind(kind) => write!(formatter, "could not bind a local UDP socket ({kind:?})"),
            Self::Session(error) => write!(formatter, "the live session failed: {error}"),
            Self::Join(error) => write!(formatter, "the join snapshot is invalid: {error}"),
            Self::Export(error) => {
                write!(formatter, "the join snapshot could not be copied: {error}")
            }
            Self::Dom(error) => write!(formatter, "instance tree error: {error}"),
            Self::Engine(error) => write!(formatter, "{error}"),
            Self::Rejected {
                rejection,
                kick_message,
            } => {
                write!(formatter, "the server rejected the join ({rejection:?})")?;
                if let Some(kick) = kick_message {
                    let mut safe = String::with_capacity(kick.len().min(1024));
                    for character in kick.chars().take(1024) {
                        safe.push(if character.is_control() {
                            '?'
                        } else {
                            character
                        });
                    }
                    write!(formatter, ": {safe}")?;
                }
                Ok(())
            }
            Self::Disconnected(reason) => {
                write!(formatter, "the live connection closed ({reason:?})")
            }
            Self::ChallengeUnsupported => formatter
                .write_str("the server sent a 0x9B challenge, which rustblox does not answer"),
            Self::Timeout => formatter.write_str("the live join timed out"),
            Self::NotJoined => formatter.write_str("the live client has not joined yet"),
            Self::MissingJoinData => {
                formatter.write_str("the server sent no join data after the join")
            }
        }
    }
}

impl fmt::Debug for LiveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, formatter)
    }
}

impl From<EngineError> for LiveError {
    fn from(error: EngineError) -> Self {
        Self::Engine(error)
    }
}

impl From<rbx_dom::DomError> for LiveError {
    fn from(error: rbx_dom::DomError) -> Self {
        Self::Dom(error)
    }
}

impl std::error::Error for LiveError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Session(error) => Some(error),
            Self::Join(error) => Some(error),
            Self::Export(error) => Some(error),
            Self::Dom(error) => Some(error),
            Self::Engine(error) => Some(error),
            Self::Config(_)
            | Self::MissingMetadata(_)
            | Self::ServerAddress
            | Self::Bind(_)
            | Self::Rejected { .. }
            | Self::Disconnected(_)
            | Self::ChallengeUnsupported
            | Self::Timeout
            | Self::NotJoined
            | Self::MissingJoinData => None,
        }
    }
}

/// A client session that has been created but has not finished joining.
///
/// The caller drives [`PendingJoin::poll`] while the remote peer sends its
/// join reply. This split is what lets a test pump a rustblox server on the
/// same thread as the client.
pub struct PendingJoin {
    session: ClientSession,
    place_id: i64,
    player_id: i64,
    payloads: Rc<RefCell<Vec<LiveMessage>>>,
    join_data_end: Rc<Cell<bool>>,
    now_ms: u64,
    failure: Option<LiveError>,
}

impl fmt::Debug for PendingJoin {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PendingJoin")
            .field("place_id", &self.place_id)
            .field("player_id", &self.player_id)
            .field("joined", &self.session.is_joined())
            .field("state", &self.session.state())
            .field("now_ms", &self.now_ms)
            .finish()
    }
}

impl PendingJoin {
    /// Opens the UDP transport and sends the join request.
    ///
    /// The ticket bytes are copied once into the session configuration, which
    /// is the `rbx-net` contract; the source [`PlaceTicket`] still zeroizes
    /// its own buffer. No credential or ticket value is ever placed in an
    /// error message.
    pub fn connect(ticket: &PlaceTicket) -> Result<Self, LiveError> {
        let join = ticket.join();
        let player_id = join
            .user_id
            .filter(|user_id| *user_id > 0)
            .ok_or(LiveError::MissingMetadata("UserId"))?;
        if ticket.is_empty()
            || ticket
                .as_bytes()
                .iter()
                .any(|byte| matches!(*byte, 0 | b'\r' | b'\n'))
        {
            return Err(LiveError::Config(
                "the place ticket contains an invalid byte".to_owned(),
            ));
        }
        if ticket.len() > JoinLimits::DEFAULT.max_ticket_bytes {
            return Err(LiveError::Config(
                "the place ticket is longer than the join limit".to_owned(),
            ));
        }
        let join_data = join.join_data_json();
        if join_data.len() > JoinLimits::DEFAULT.max_client_info_bytes {
            return Err(LiveError::MissingMetadata("join data size"));
        }
        let session_id = join.session_id().unwrap_or_default().to_vec();
        if session_id.len() > JoinLimits::DEFAULT.max_session_id_bytes
            || session_id
                .iter()
                .any(|byte| matches!(*byte, 0 | b'\r' | b'\n'))
        {
            return Err(LiveError::MissingMetadata("SessionId"));
        }
        let server = server_address(join)?;
        let bind = match server {
            Address::V4 { .. } => "0.0.0.0:0",
            Address::V6 { .. } => "[::]:0",
        };
        let transport = UdpTransport::bind(bind).map_err(|error| match error {
            rbx_net::roblox::TransportError::Io { kind, .. } => LiveError::Bind(kind),
            _ => LiveError::Bind(io::ErrorKind::Other),
        })?;
        let config = ClientConfig {
            ticket: ticket.as_bytes().to_vec(),
            player_id,
            protocol_version: LIVE_PROTOCOL_VERSION,
            platform: b"rustblox".to_vec(),
            product_name: b"rustblox".to_vec(),
            session_id,
            client_info: ClientInfo::new(join_data),
            place_nonce: Some(PlaceNonce {
                value: join.place_id,
            }),
            spawn_name: Vec::new(),
            early_data: None,
            challenge_answer: None,
            ..ClientConfig::default()
        };
        let mut session = ClientSession::new(Box::new(transport), server, client_guid(), config);
        let payloads = Rc::new(RefCell::new(Vec::new()));
        let queue = Rc::clone(&payloads);
        let join_data_end = Rc::new(Cell::new(false));
        let end = Rc::clone(&join_data_end);
        session.set_application_handler(Box::new(move |message: ApplicationMessage<'_>| {
            let Some(copied) = LiveMessage::from_application(message) else {
                return;
            };
            if let LiveMessage::ChainItem { id: 0x10, body } = &copied
                && is_end_tag(body)
            {
                end.set(true);
            }
            queue.borrow_mut().push(copied);
        }));
        Ok(Self {
            session,
            place_id: join.place_id,
            player_id,
            payloads,
            join_data_end,
            now_ms: 0,
            failure: None,
        })
    }

    /// Advances the session by the caller's clock.
    ///
    /// A rejection, disconnect or unsupported challenge is returned as a
    /// typed error and remembered, so later calls keep failing instead of
    /// looping until a timeout.
    pub fn poll(&mut self, now_ms: u64) -> Result<Vec<ClientEvent>, LiveError> {
        if self.failure.is_some() {
            return Err(self.failure.take().unwrap_or(LiveError::NotJoined));
        }
        self.now_ms = now_ms;
        let events = self.session.poll(now_ms).map_err(LiveError::Session)?;
        for event in &events {
            match event {
                ClientEvent::Rejected {
                    rejection,
                    kick_message,
                } => {
                    self.failure = Some(LiveError::Rejected {
                        rejection: *rejection,
                        kick_message: kick_message.clone(),
                    });
                }
                ClientEvent::Disconnected(reason) => {
                    self.failure = Some(LiveError::Disconnected(reason.clone()));
                }
                ClientEvent::Challenge(_) => {
                    self.failure = Some(LiveError::ChallengeUnsupported);
                }
                _ => {}
            }
        }
        if let Some(error) = self.failure.take() {
            return Err(error);
        }
        Ok(events)
    }

    /// Whether the application join completed.
    pub fn is_joined(&self) -> bool {
        self.session.is_joined()
    }

    /// Whether the join data and its completion tag arrived.
    ///
    /// `ID_REPLIC_TAG` 13 is what marks the initial snapshot complete; a
    /// multi-batch snapshot is not decoded before it.
    pub fn is_ready(&self) -> bool {
        self.session.is_joined()
            && self.join_data_end.get()
            && !self.session.join_data_bodies().is_empty()
    }

    /// The server-assigned peer id, once the globals arrived.
    pub fn peer_id(&self) -> Option<u32> {
        self.session.peer_id()
    }

    /// The negotiated MTU, once RakNet selected one.
    pub fn mtu(&self) -> Option<u16> {
        self.session.mtu()
    }

    /// Builds the replica and client script host from the completed join.
    pub fn finish(self) -> Result<LiveClient, LiveError> {
        if !self.session.is_joined() {
            return Err(LiveError::NotJoined);
        }
        if self.session.join_data_bodies().is_empty() {
            return Err(LiveError::MissingJoinData);
        }
        let schema_bytes = self
            .session
            .schema()
            .ok_or(LiveError::MissingMetadata("schema"))?
            .bytes
            .clone();
        let schema =
            JoinSchema::decode(&schema_bytes, &NetValueLimits::DEFAULT).map_err(LiveError::Join)?;
        let schema = with_remote_events(schema).map_err(LiveError::Join)?;
        let join = self
            .session
            .decode_join_data(&schema)
            .map_err(LiveError::Join)?;
        let peer = self
            .session
            .peer_id()
            .or((join.peer_id != 0).then_some(join.peer_id))
            .ok_or(LiveError::MissingMetadata("peer id"))?;
        let tree = join.to_tree().map_err(LiveError::Join)?;
        let dom = Dom::new(PlaceClasses::default());
        let report = rbx_formats::dom::tree_to_dom(&tree, &dom, Some(&dom.root()));
        let bindings = snapshot_bindings(&tree, &report.imported, peer);
        let local_player = find_local_player(&dom, self.player_id);
        copy_starter_player_scripts(&dom, local_player.as_ref())?;
        let mut engine = Engine::new(dom, ScriptContextKind::Client)?;
        let network = Rc::new(RefCell::new(
            LiveNetwork::new(
                self.session,
                LiveNetworkSetup {
                    dom: engine.context().dom(),
                    schema,
                    local_player: local_player.as_ref().map(Instance::referent),
                    peer,
                    payloads: self.payloads,
                    join_data_end: self.join_data_end,
                    now_ms: self.now_ms,
                    bindings,
                },
            )
            .map_err(LiveError::Session)?,
        ));
        let service: Rc<RefCell<dyn NetworkService>> = network.clone();
        engine.context_mut().set_network_service(service);
        engine.set_local_player(local_player.as_ref().map(Instance::referent));
        let intent = network.borrow().intent_flag();
        engine
            .characters()
            .borrow_mut()
            .set_intent_sink(Box::new(move |_| intent.set(true)));
        engine.boot();
        let mtu = network.borrow().mtu();
        Ok(LiveClient {
            engine,
            network,
            place_id: self.place_id,
            player_id: self.player_id,
            peer_id: peer,
            mtu,
            local_player: local_player.as_ref().map(Instance::referent),
            report,
            now_ms: self.now_ms,
            network_seen: 0,
        })
    }
}

/// A joined live client with its replica and script host.
pub struct LiveClient {
    engine: Engine,
    network: Rc<RefCell<LiveNetwork>>,
    place_id: i64,
    player_id: i64,
    peer_id: u32,
    mtu: Option<u16>,
    local_player: Option<Ref>,
    report: ImportReport,
    now_ms: u64,
    network_seen: usize,
}

impl fmt::Debug for LiveClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LiveClient")
            .field("place_id", &self.place_id)
            .field("player_id", &self.player_id)
            .field("peer_id", &self.peer_id)
            .field("mtu", &self.mtu)
            .field("local_player", &self.local_player)
            .field("time", &self.engine.time())
            .field("root_children", &self.root_child_count())
            .finish_non_exhaustive()
    }
}

impl LiveClient {
    /// Performs a wall-clock join and builds the client.
    ///
    /// This is the command-line path. Tests should drive [`PendingJoin::poll`]
    /// and [`LiveClient::advance`] with their own clock instead.
    pub fn connect(ticket: &PlaceTicket) -> Result<Self, LiveError> {
        let mut pending = PendingJoin::connect(ticket)?;
        let start = Instant::now();
        loop {
            let now_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
            let _ = pending.poll(now_ms)?;
            if pending.is_ready() {
                return pending.finish();
            }
            if now_ms >= LIVE_JOIN_TIMEOUT_MS {
                return Err(LiveError::Timeout);
            }
            std::thread::sleep(LIVE_JOIN_POLL);
        }
    }

    /// Advances the session clock and runs one client scheduler frame.
    ///
    /// The network receive row runs before `PreAnimation`; the send row runs
    /// after `Heartbeat`, as `docs/spec/frame-pipeline.md` requires.
    pub fn advance(&mut self, seconds: f64) {
        let millis = if seconds.is_finite() && seconds > 0.0 {
            (seconds * 1000.0).round().clamp(0.0, u64::MAX as f64) as u64
        } else {
            0
        };
        self.now_ms = self.now_ms.saturating_add(millis);
        self.network.borrow_mut().set_now_ms(self.now_ms);
        self.engine.advance(seconds);
    }

    /// Advances `frames` frames of `seconds` each.
    pub fn run(&mut self, frames: u64, seconds: f64) {
        for _ in 0..frames {
            self.advance(seconds);
        }
    }

    /// The client script host over the joined replica.
    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    /// Mutable access to the client script host.
    pub fn engine_mut(&mut self) -> &mut Engine {
        &mut self.engine
    }

    /// The requested place id.
    pub fn place_id(&self) -> i64 {
        self.place_id
    }

    /// The claimed player id sent in the join ticket.
    pub fn player_id(&self) -> i64 {
        self.player_id
    }

    /// The server-assigned RakNet peer id.
    pub fn peer_id(&self) -> u32 {
        self.peer_id
    }

    /// The negotiated MTU, when RakNet selected one.
    pub fn mtu(&self) -> Option<u16> {
        self.mtu
    }

    /// The local `Player` instance in the replica, when the snapshot had one.
    pub fn local_player(&self) -> Option<Ref> {
        self.local_player
    }

    /// The import decisions made while materializing the join snapshot.
    pub fn import_report(&self) -> &ImportReport {
        &self.report
    }

    /// The number of children under the replica `DataModel` root.
    pub fn root_child_count(&self) -> usize {
        self.engine.context().dom().root().children().len()
    }

    /// The simulation clock in seconds.
    pub fn time(&self) -> f64 {
        self.engine.time()
    }

    /// The caller-side clock in milliseconds.
    pub fn now_ms(&self) -> u64 {
        self.now_ms
    }

    /// Takes the client's fresh `print` and `warn` records.
    pub fn take_output(&mut self) -> Vec<OutputRecord> {
        self.engine.take_output()
    }

    /// Takes the client's fresh uncaught-error records.
    pub fn take_errors(&mut self) -> Vec<ErrorRecord> {
        self.engine.take_errors()
    }

    /// Takes the client's fresh network failures.
    pub fn take_network_errors(&mut self) -> Vec<NetworkError> {
        let records = self.engine.context().network_errors();
        let start = self.network_seen.min(records.len());
        self.network_seen = records.len();
        records[start..].to_vec()
    }
}

/// Pairs each serialized snapshot referent with the live reference the import
/// allocated for it.
///
/// `tree_to_dom` allocates fresh live references, so a `0x85` or `0x03`
/// referent cannot be resolved by instance id alone. The importer visits the
/// tree breadth-first in the same order as this function; a length mismatch
/// means an instance was skipped and no confident binding exists.
fn snapshot_bindings(
    tree: &rbx_formats::Tree,
    imported: &[Instance],
    server_peer: u32,
) -> Vec<(Referent, Ref)> {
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
        return Vec::new();
    }
    order
        .into_iter()
        .zip(imported)
        .filter_map(|(serialized, instance)| {
            let raw = serialized.get();
            let (peer, instance_id) = if raw >> 32 == 0 {
                (server_peer, u32::try_from(raw).ok()?)
            } else {
                ((raw >> 32) as u32, raw as u32)
            };
            Some((
                Referent {
                    peer,
                    instance: instance_id,
                },
                instance.referent(),
            ))
        })
        .collect()
}

/// Finds the local `Player` by its replicated `UserId`.
///
/// A join snapshot that has not replicated `UserId` (or a server that names
/// the local player differently) falls back to a single `Player` child. With
/// several candidates and no match neither is chosen, because picking one
/// would expose another player's containers as the local player's.
fn find_local_player(dom: &Dom, player_id: i64) -> Option<Instance> {
    let root = dom.root();
    let players = root
        .find_service("Players")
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
        .or_else(|| (candidates.len() == 1).then(|| candidates[0].clone()))
}

fn user_id(player: &Instance) -> Option<i64> {
    match player.get_property("UserId") {
        Some(Variant::Int64(value)) => Some(value),
        Some(Variant::Int32(value)) => Some(i64::from(value)),
        Some(Variant::Float64(value)) if value.is_finite() => Some(value as i64),
        _ => None,
    }
}

/// Copies `StarterPlayer.StarterPlayerScripts` into the local player's
/// `PlayerScripts` before boot.
///
/// The runtime container is created when the snapshot did not carry one, so a
/// `LocalScript` copied from the template is eligible at its first resumption
/// point. `ReplicatedFirst` scripts need no copy: they are already in the
/// replica and boot in the same pass.
fn copy_starter_player_scripts(dom: &Dom, player: Option<&Instance>) -> Result<(), LiveError> {
    let Some(player) = player else {
        return Ok(());
    };
    let root = dom.root();
    let player_scripts = match player.find_first_child_of_class("PlayerScripts") {
        Some(existing) => existing,
        None => {
            let created = dom.create_for_load("PlayerScripts")?;
            created.set_parent(Some(player))?;
            created
        }
    };
    let Some(starter_player) = root.find_first_child_of_class("StarterPlayer") else {
        return Ok(());
    };
    let Some(container) = starter_player.find_first_child_of_class("StarterPlayerScripts") else {
        return Ok(());
    };
    for child in container.children() {
        let tree =
            rbx_formats::dom::dom_to_tree(std::iter::once(&child)).map_err(LiveError::Export)?;
        rbx_formats::dom::tree_to_dom(&tree, dom, Some(&player_scripts));
    }
    Ok(())
}

/// Whether a `0x10` tag body is the initial-join-data completion marker.
///
/// The chain layer fixes a four-byte body for `0x10`; the byte order is not
/// publicly fixed, so both orders of the value `13` are accepted.
fn is_end_tag(body: &[u8]) -> bool {
    body == [0, 0, 0, 13] || body == [13, 0, 0, 0]
}

/// Resolves the advertised game-server address.
fn server_address(join: &PlaceJoin) -> Result<Address, LiveError> {
    let (host, port) = if let Some(address) = join.machine_address.as_deref() {
        (address, join.server_port)
    } else if let Some(connection) = join.server_connections.first() {
        (connection.address.as_str(), Some(connection.port))
    } else if let Some(connection) = join.udmux_endpoints.first() {
        (connection.address.as_str(), Some(connection.port))
    } else {
        return Err(LiveError::MissingMetadata("MachineAddress"));
    };
    let port = port.ok_or(LiveError::MissingMetadata("ServerPort"))?;
    let mut resolved = (host, port)
        .to_socket_addrs()
        .map_err(|_| LiveError::ServerAddress)?;
    let address = resolved.next().ok_or(LiveError::ServerAddress)?;
    Ok(match address {
        SocketAddr::V4(address) => Address::V4 {
            address: address.ip().octets(),
            port: address.port(),
        },
        SocketAddr::V6(address) => Address::V6 {
            family: 23,
            port: address.port(),
            flow_info: address.flowinfo(),
            address: address.ip().octets(),
            scope_id: address.scope_id(),
        },
    })
}

/// A per-process client GUID.
fn client_guid() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos() as u64)
        .unwrap_or(1);
    nanos ^ (u64::from(std::process::id()) << 32) ^ 0x5A5A_A55A_0BAD_F00D
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_join_data_end_tag_accepts_both_byte_orders() {
        assert!(is_end_tag(&[0, 0, 0, 13]));
        assert!(is_end_tag(&[13, 0, 0, 0]));
        assert!(!is_end_tag(&[0, 0, 0, 12]));
        assert!(!is_end_tag(&[]));
    }

    #[test]
    fn a_ticket_with_control_bytes_is_refused_before_binding_a_socket() {
        let mut join = PlaceJoin::default();
        join.user_id = Some(1);
        let ticket = PlaceTicket::from_test_parts(b"BAD\0TICKET".to_vec(), join, 0);
        assert!(matches!(
            PendingJoin::connect(&ticket),
            Err(LiveError::Config(_))
        ));
    }
}
