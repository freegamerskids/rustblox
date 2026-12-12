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
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rbx_assets::AssetKind;
use rbx_dom::{Dom, EventArgs, EventObserver, Instance, SignalKind, SignalTarget};
use rbx_formats::dom::ImportReport;
use rbx_net::roblox::join::NetValueLimits;
use rbx_net::roblox::{
    ApplicationMessage, ClientEvent, ClientSession, JoinError, JoinRejection, JoinSchema, Referent,
    RuppHeader, RuppTransport, SecureTransport, SecurityError, Transport, UdpTransport,
    with_remote_events,
};
use rbx_raknet::{Address, DisconnectReason};
use rbx_script::{ErrorRecord, NetworkError, NetworkService, OutputRecord, ScriptContextKind};
use rbx_variant::{Content, Ref, Variant};

use super::auth::{PlaceJoin, PlaceTicket, live_join_config};
use super::{Engine, EngineError, PlaceClasses, SharedContentHost};
use net::{LiveMessage, LiveNetwork, LiveNetworkSetup};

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
    /// A live join security step failed.
    Security(SecurityError),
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
            Self::Security(error) => {
                write!(formatter, "the live join's security step failed: {error}")
            }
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

impl From<SecurityError> for LiveError {
    fn from(error: SecurityError) -> Self {
        Self::Security(error)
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
            Self::Security(error) => Some(error),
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

/// Boot-time configuration a live client applies before its first script line.
///
/// The local play path configures the same settings between engine creation
/// and `Engine::boot`; a live join creates its engine inside
/// [`PendingJoin::finish`], so it needs this bundle to reach the same state.
/// Every field defaults to "use the fallback chrome": no Studio source, no
/// client flags, no extra localizations.
#[derive(Clone, Debug, Default)]
pub struct LiveBootConfig {
    /// A user-supplied `ExtraContent` core-script root.
    pub corescripts_dir: Option<PathBuf>,
    /// Roblox's Studio source packages; wins over `corescripts_dir`.
    pub corescripts_source: Option<PathBuf>,
    /// Where the modules the Studio package omits come from.
    pub corescripts_origin: rbx_coregui::CoreScriptOrigin,
    /// Client locale, when the caller wants a non-default one.
    pub locale: Option<String>,
    /// Core localization tables loaded from the content host.
    pub core_localizations: Vec<rbx_services::localization::LocalizationTableData>,
    /// Merged client flags (`FFlag`/`FInt`/...), applied before boot.
    pub client_settings: Option<rbx_script::ClientSettings>,
    /// Luau bytecode cache root for the Studio source packages.
    pub bytecode_cache: Option<PathBuf>,
    /// Mark the platform as touch-capable before the first script step.
    pub touchscreen: bool,
    /// Install the Luau `PlayerModule` before boot.
    pub scripted_player_module: bool,
    /// Roblox's default player scripts, when a live host resolved them.
    pub player_scripts_source: Option<rbx_coregui::player_scripts::PlayerScriptsSource>,
    /// Default `Animate`/`Health` models, when a live host resolved them.
    pub character_scripts: Option<super::CharacterScriptsSource>,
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
    player_scripts: Option<rbx_coregui::player_scripts::PlayerScriptsSource>,
    character_scripts: Option<super::CharacterScriptsSource>,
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
    /// Supplies the default player and character scripts for a windowed live
    /// join.
    pub fn with_default_scripts(
        mut self,
        player_scripts: Option<rbx_coregui::player_scripts::PlayerScriptsSource>,
        character_scripts: Option<super::CharacterScriptsSource>,
    ) -> Self {
        self.player_scripts = player_scripts;
        self.character_scripts = character_scripts;
        self
    }

    /// Opens the UDP transport and sends the join request.
    ///
    /// The ticket bytes are copied once into the session configuration, which
    /// is the `rbx-net` contract; the source [`PlaceTicket`] still zeroizes
    /// its own buffer. No credential or ticket value is ever placed in an
    /// error message.
    pub fn connect(ticket: &PlaceTicket) -> Result<Self, LiveError> {
        let join = ticket.join();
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
        let live =
            live_join_config(ticket).map_err(|error| LiveError::Config(error.to_string()))?;
        let player_id = live.player_id();
        let config = live.into_client_config();
        let (server, rupp) = live_endpoint(join)?;
        let (relay, relay_port) = match server {
            Address::V4 { address, port } => (address, port),
            Address::V6 { .. } => {
                return Err(LiveError::Config(
                    "the live join target has no IPv4 relay address".to_owned(),
                ));
            }
        };
        let server_public = join.server_early_public_key();
        let bind = match server {
            Address::V4 { .. } => "0.0.0.0:0",
            Address::V6 { .. } => "[::]:0",
        };
        let udp: Box<dyn Transport> =
            Box::new(UdpTransport::bind(bind).map_err(|error| match error {
                rbx_net::roblox::TransportError::Io { kind, .. } => LiveError::Bind(kind),
                _ => LiveError::Bind(io::ErrorKind::Other),
            })?);
        // RUPP is the outer envelope: it frames the datagram the secure layer
        // already sealed. Wrapping the other way round puts the RUPP header
        // inside the AEAD and the edge cannot route it.
        let framed: Box<dyn Transport> = match rupp {
            Some((token, endpoint)) => Box::new(RuppTransport::new(udp, token, endpoint)),
            None => udp,
        };
        let transport: Box<dyn Transport> = match server_public {
            Some(server_public) => {
                let mut secure =
                    SecureTransport::generate(framed, server_public, relay, relay_port)
                        .map_err(LiveError::Security)?;
                // The official client's 1160-byte UDP OCR2 is a 1129-byte
                // inner message plus the 31-byte RUPP header, i.e. the whole
                // datagram is padded to mtu-40. The sealed layer pads before
                // RUPP, so it reserves both the native 40 and the header.
                secure.set_ocr2_overhead(40 + 31);
                if let Some(version) = join.client_key_exchange_version() {
                    secure.set_kex_version(version);
                }
                Box::new(secure)
            }
            // A synthetic or local join script has no early key; keep the
            // plaintext profile for those sessions.
            None => framed,
        };
        let mut session = ClientSession::new(transport, server, client_guid(), config);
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
            player_scripts: None,
            character_scripts: None,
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
        self.finish_with_optional_content(None, false)
    }

    /// Builds the replica with an installed content host.
    ///
    /// The host is primed from the imported snapshot before the client boots,
    /// so place-loaded mesh, texture, image, sound, `SurfaceAppearance` and
    /// animation references are already requested when the first content
    /// phase runs.
    pub fn finish_with_content(self, content: SharedContentHost) -> Result<LiveClient, LiveError> {
        self.finish_with_optional_content(Some(content), false)
    }

    /// Builds a windowed live client with the Luau default player scripts.
    ///
    /// The scripted `PlayerModule` is created in the local `PlayerScripts`
    /// before the client boots. It obeys
    /// `StarterPlayer.CreateDefaultPlayerModule` when the replica carries the
    /// service and otherwise defaults to `true`.
    pub fn finish_with_content_and_player_module(
        self,
        content: SharedContentHost,
    ) -> Result<LiveClient, LiveError> {
        self.finish_with_optional_content(Some(content), true)
    }

    /// Builds the replica with explicit core-script and boot settings.
    ///
    /// This is the live join's equivalent of the local play path's
    /// engine-creation hook: Roblox's Studio source packages, merged client
    /// flags, localizations, locale and the scripted `PlayerModule` are all
    /// installed before the engine boots. `content` supplies the packages and
    /// the localization tables.
    pub fn finish_with_boot_config(
        self,
        content: Option<SharedContentHost>,
        boot: LiveBootConfig,
    ) -> Result<LiveClient, LiveError> {
        self.finish_with_optional_content_and_boot(content, &boot)
    }

    fn finish_with_optional_content(
        self,
        content: Option<SharedContentHost>,
        scripted_player_module: bool,
    ) -> Result<LiveClient, LiveError> {
        let boot = LiveBootConfig {
            scripted_player_module,
            ..LiveBootConfig::default()
        };
        self.finish_with_optional_content_and_boot(content, &boot)
    }

    fn finish_with_optional_content_and_boot(
        self,
        content: Option<SharedContentHost>,
        boot: &LiveBootConfig,
    ) -> Result<LiveClient, LiveError> {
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
        let (report, referents) =
            rbx_formats::dom::tree_to_dom_with_refs(&tree, &dom, Some(&dom.root()));
        let bindings: Vec<(Referent, Ref)> = referents
            .into_iter()
            .filter_map(|(serialized, live)| {
                let raw = serialized.get();
                let (peer, instance) = if raw >> 32 == 0 {
                    (peer, u32::try_from(raw).ok()?)
                } else {
                    ((raw >> 32) as u32, raw as u32)
                };
                Some((Referent { peer, instance }, live))
            })
            .collect();
        let local_player = find_local_player(&dom, self.player_id);
        copy_starter_player_scripts(&dom, local_player.as_ref())?;
        if let Some(host) = &content {
            prime_live_content(host, &dom);
        }
        let mut engine = match &content {
            Some(host) => Engine::with_content(dom, ScriptContextKind::Client, Rc::clone(host))?,
            None => Engine::new(dom, ScriptContextKind::Client)?,
        };
        let content_changes = content
            .as_ref()
            .filter(|host| content_host_active(host))
            .map(|_| install_content_observer(&engine.context().dom()));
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
        if let Some(source) = boot.corescripts_source.clone() {
            engine.set_core_scripts_source(Some(source));
        } else {
            engine.set_core_scripts_dir(boot.corescripts_dir.clone());
        }
        engine.set_core_scripts_origin(boot.corescripts_origin);
        if let Some(locale) = &boot.locale {
            engine.set_locale(locale.clone());
        }
        if !boot.core_localizations.is_empty() {
            engine.set_core_localizations(boot.core_localizations.clone());
        }
        if let Some(settings) = &boot.client_settings {
            engine.context_mut().apply_client_settings(settings);
        }
        engine.set_core_scripts_bytecode_cache(boot.bytecode_cache.clone());
        engine.set_touchscreen_capability(boot.touchscreen);
        engine.set_scripted_player_module(boot.scripted_player_module);
        engine.set_player_scripts_source(
            self.player_scripts
                .clone()
                .or_else(|| boot.player_scripts_source.clone()),
        );
        engine.set_character_scripts(
            self.character_scripts
                .clone()
                .or_else(|| boot.character_scripts.clone()),
        );
        let settings_path =
            std::path::PathBuf::from("./rbx-data").join(rbx_services::settings::SETTINGS_FILE_NAME);
        let place_settings_path = settings_path.with_file_name("PlaceSettings.json");
        if let Err(error) = engine.set_user_settings_path(settings_path) {
            eprintln!("warning: user settings: {error}");
        }
        if let Err(error) = engine.set_place_settings_path(place_settings_path) {
            eprintln!("warning: place settings: {error}");
        }
        for warning in engine.settings_warnings() {
            eprintln!("warning: user settings: {warning}");
        }
        for warning in engine.place_settings_warnings() {
            eprintln!("warning: place settings: {warning}");
        }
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
            content_changes,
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
    content_changes: Option<Rc<RefCell<Vec<ContentChange>>>>,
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
        Self::connect_with(ticket, None, false)
    }

    /// Performs a wall-clock join and builds the client over `content`.
    ///
    /// This is the command-line path for a windowed or headless live client:
    /// the caller resolves the content directory and cache flags, then hands
    /// the opened host to the join so the imported snapshot is primed before
    /// the client boots.
    pub fn connect_with_content(
        ticket: &PlaceTicket,
        content: SharedContentHost,
    ) -> Result<Self, LiveError> {
        Self::connect_with(ticket, Some(content), false)
    }

    /// Performs a wall-clock join for a displayed live window.
    ///
    /// The joined client installs the Luau default player scripts before its
    /// first script line. The headless `join` command uses
    /// [`Self::connect_with_content`] and keeps the native controller.
    pub fn connect_with_content_and_player_module(
        ticket: &PlaceTicket,
        content: SharedContentHost,
    ) -> Result<Self, LiveError> {
        Self::connect_with(ticket, Some(content), true)
    }

    /// Performs a wall-clock join with explicit boot configuration.
    ///
    /// The headless `join` command uses this so Roblox's source core scripts,
    /// merged client flags, localizations and the scripted `PlayerModule` are
    /// installed before the joined engine's first script line.
    pub fn connect_with_content_and_boot_config(
        ticket: &PlaceTicket,
        content: SharedContentHost,
        boot: LiveBootConfig,
    ) -> Result<Self, LiveError> {
        Self::connect_with_boot(ticket, Some(content), boot)
    }

    /// Performs a wall-clock join with Roblox's default player and character
    /// scripts selected by the caller.
    pub fn connect_with_content_and_default_scripts(
        ticket: &PlaceTicket,
        content: SharedContentHost,
        player_scripts: Option<rbx_coregui::player_scripts::PlayerScriptsSource>,
        character_scripts: Option<super::CharacterScriptsSource>,
    ) -> Result<Self, LiveError> {
        Self::connect_with_boot(
            ticket,
            Some(content),
            LiveBootConfig {
                scripted_player_module: true,
                player_scripts_source: player_scripts,
                character_scripts,
                ..LiveBootConfig::default()
            },
        )
    }

    fn connect_with(
        ticket: &PlaceTicket,
        content: Option<SharedContentHost>,
        scripted_player_module: bool,
    ) -> Result<Self, LiveError> {
        let boot = LiveBootConfig {
            scripted_player_module,
            ..LiveBootConfig::default()
        };
        Self::connect_with_boot(ticket, content, boot)
    }

    fn connect_with_boot(
        ticket: &PlaceTicket,
        content: Option<SharedContentHost>,
        boot: LiveBootConfig,
    ) -> Result<Self, LiveError> {
        let mut pending = PendingJoin::connect(ticket)?;
        let start = Instant::now();
        loop {
            let now_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
            let _ = pending.poll(now_ms)?;
            if pending.is_ready() {
                return pending.finish_with_boot_config(content.clone(), boot.clone());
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
        if let (Some(changes), Some(content)) = (&self.content_changes, self.engine.content()) {
            let dom = self.engine.context().dom();
            drain_content_changes(changes, &dom, content);
        }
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

    /// The active content host installed on the client.
    ///
    /// The same host backs the scene builder, the GUI overlay resolver and
    /// the audio resolver. A host with neither a local store nor a remote
    /// manager is reported as absent so the window keeps the null resolver.
    pub fn content(&self) -> Option<&SharedContentHost> {
        self.engine
            .content()
            .filter(|host| content_host_active(host))
    }

    /// Installs package-backed GUI fonts for a windowed host.
    ///
    /// Returns whether a content host backed the installation.
    pub fn install_package_fonts(&mut self) -> bool {
        self.engine.install_package_fonts()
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

    /// Leaves the server cleanly and closes the transport.
    ///
    /// The client sends an orderly RakNet disconnect without an application
    /// reason, exactly as closing the desktop client window does. Calling it
    /// again or after a remote close is a no-op.
    pub fn leave(&mut self) {
        self.network.borrow_mut().leave();
    }

    /// Whether the live transport is still joined and open.
    ///
    /// A window host checks this once per presented frame so a closed
    /// connection closes the window instead of presenting a replica that can
    /// no longer update.
    pub fn is_connected(&self) -> bool {
        self.network.borrow().is_connected()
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

/// One content-bearing property change observed after the join.
struct ContentChange {
    instance: Ref,
    /// The changed property, or `None` when a subtree was attached.
    property: Option<String>,
}

/// One alias group that a class reads as a single asset.
struct ContentGroup {
    properties: &'static [&'static str],
    kind: AssetKind,
}

/// The content alias groups of a class, in request order.
///
/// This mirrors `docs/spec/assets.md` section 8 and adds the
/// `SurfaceAppearance` and `Animation` groups the live client primes before
/// the first content phase. `SpecialMesh` is filtered separately because only
/// `MeshType = FileMesh` reads its asset properties.
fn content_groups(class: &str) -> &'static [ContentGroup] {
    match class {
        "ImageLabel" | "ImageButton" => &[ContentGroup {
            properties: &["ImageContent", "Image"],
            kind: AssetKind::Image,
        }],
        "Decal" | "Texture" => &[
            ContentGroup {
                properties: &["ColorMapContent", "TextureContent", "ColorMap", "Texture"],
                kind: AssetKind::Image,
            },
            ContentGroup {
                properties: &["NormalMapContent", "NormalMap"],
                kind: AssetKind::Image,
            },
            ContentGroup {
                properties: &["RoughnessMapContent", "RoughnessMap"],
                kind: AssetKind::Image,
            },
            ContentGroup {
                properties: &["MetalnessMapContent", "MetalnessMap"],
                kind: AssetKind::Image,
            },
            ContentGroup {
                properties: &["EmissiveMaskContent"],
                kind: AssetKind::Image,
            },
        ],
        "SurfaceAppearance" => &[
            ContentGroup {
                properties: &["ColorMapContent", "ColorMap"],
                kind: AssetKind::Image,
            },
            ContentGroup {
                properties: &["NormalMapContent", "NormalMap"],
                kind: AssetKind::Image,
            },
            ContentGroup {
                properties: &["RoughnessMapContent", "RoughnessMap"],
                kind: AssetKind::Image,
            },
            ContentGroup {
                properties: &["MetalnessMapContent", "MetalnessMap"],
                kind: AssetKind::Image,
            },
            ContentGroup {
                properties: &["EmissiveMaskContent"],
                kind: AssetKind::Image,
            },
        ],
        "MeshPart" => &[
            ContentGroup {
                properties: &["MeshContent", "MeshId"],
                kind: AssetKind::Mesh,
            },
            ContentGroup {
                properties: &["TextureContent", "TextureID"],
                kind: AssetKind::Image,
            },
        ],
        "SpecialMesh" => &[
            ContentGroup {
                properties: &["MeshContent", "MeshId"],
                kind: AssetKind::Mesh,
            },
            ContentGroup {
                properties: &["TextureContent", "TextureId"],
                kind: AssetKind::Image,
            },
        ],
        "Sound" => &[ContentGroup {
            properties: &["AudioContent", "SoundId"],
            kind: AssetKind::Audio,
        }],
        "Animation" => &[ContentGroup {
            properties: &["AnimationContent", "AnimationId"],
            kind: AssetKind::Animation,
        }],
        _ => &[],
    }
}

/// Whether a property write can start a content request.
///
/// The list is deliberately name-only: the DOM emission observer cannot
/// borrow the tree to ask for the class while the triggering operation is in
/// progress. The class and alias group are resolved when the change is drained
/// at the start of the next frame.
fn tracked_content_property(property: &str) -> bool {
    matches!(
        property,
        "ImageContent"
            | "Image"
            | "ColorMapContent"
            | "TextureContent"
            | "ColorMap"
            | "Texture"
            | "NormalMapContent"
            | "NormalMap"
            | "RoughnessMapContent"
            | "RoughnessMap"
            | "MetalnessMapContent"
            | "MetalnessMap"
            | "EmissiveMaskContent"
            | "MeshContent"
            | "MeshId"
            | "TextureID"
            | "TextureId"
            | "AudioContent"
            | "SoundId"
            | "AnimationContent"
            | "AnimationId"
    )
}

/// Whether the host has a local store or a remote manager to answer requests.
fn content_host_active(host: &SharedContentHost) -> bool {
    let mut host = host.borrow_mut();
    let provider = host.provider();
    provider.store().content_dir().is_some() || provider.has_remote()
}

/// Requests every content alias group of the imported snapshot.
///
/// `ContentHost::prime` already covers the classes of assets section 9.3;
/// this scan is the live client's superset, adding `SurfaceAppearance` maps,
/// `Animation` containers and `ImageButton` hover/pressed images before the
/// first content phase.
fn prime_live_content(host: &SharedContentHost, dom: &Dom) {
    if !content_host_active(host) {
        return;
    }
    let mut host = host.borrow_mut();
    let provider = host.provider();
    request_content_subtree(provider, &dom.root());
}

/// Installs the live DOM observer that records content property writes.
///
/// The script host already owns a tree-level emission observer, so the live
/// observer calls it first and then records the occurrence. Requests are made
/// at the next frame start, which is the next content phase boundary.
fn install_content_observer(dom: &Dom) -> Rc<RefCell<Vec<ContentChange>>> {
    let pending = Rc::new(RefCell::new(Vec::new()));
    let previous = dom.event_observer();
    let weak = Rc::downgrade(&pending);
    let observer: EventObserver = Rc::new(move |event| {
        if let Some(previous) = &previous {
            previous(event);
        }
        let Some(pending) = weak.upgrade() else {
            return;
        };
        let SignalTarget::Instance { referent, .. } = *event.signal().target() else {
            return;
        };
        match event.signal().kind() {
            SignalKind::PropertyChanged(property) if tracked_content_property(property) => {
                pending.borrow_mut().push(ContentChange {
                    instance: referent,
                    property: Some(property.clone()),
                });
            }
            SignalKind::ChildAdded => {
                if let EventArgs::Instance(child) = event.args() {
                    pending.borrow_mut().push(ContentChange {
                        instance: *child,
                        property: None,
                    });
                }
            }
            _ => {}
        }
    });
    dom.set_event_observer(Some(observer));
    pending
}

/// Requests the content of every change observed since the previous frame.
fn drain_content_changes(
    pending: &Rc<RefCell<Vec<ContentChange>>>,
    dom: &Dom,
    host: &SharedContentHost,
) {
    let changes = std::mem::take(&mut *pending.borrow_mut());
    if changes.is_empty() || !content_host_active(host) {
        return;
    }
    let root = dom.root();
    let mut host = host.borrow_mut();
    let provider = host.provider();
    let mut seen = HashSet::new();
    for change in changes {
        if !seen.insert((change.instance, change.property.clone())) {
            continue;
        }
        let Some(instance) = dom.instance(change.instance) else {
            continue;
        };
        if !instance.is_descendant_of(&root) {
            continue;
        }
        match change.property {
            Some(property) => request_content_property(provider, &instance, &property),
            None => request_content_subtree(provider, &instance),
        }
    }
}

/// Requests the group that `property` belongs to on `instance`.
fn request_content_property(
    provider: &mut rbx_assets::ContentProvider,
    instance: &Instance,
    property: &str,
) {
    let class = instance.class_name();
    if class == "SpecialMesh" && !special_mesh_reads_assets(instance) {
        return;
    }
    for group in content_groups(class) {
        if group.properties.contains(&property)
            && let Some(asset) = effective_content_ref(instance, group.properties)
        {
            provider.request(&asset, group.kind);
        }
    }
}

/// Requests every content-bearing instance in a subtree.
fn request_content_subtree(provider: &mut rbx_assets::ContentProvider, instance: &Instance) {
    let mut stack = vec![instance.clone()];
    while let Some(current) = stack.pop() {
        let class = current.class_name();
        if class != "SpecialMesh" || special_mesh_reads_assets(&current) {
            for group in content_groups(class) {
                if let Some(asset) = effective_content_ref(&current, group.properties) {
                    provider.request(&asset, group.kind);
                }
            }
        }
        stack.extend(current.children());
    }
}

/// Whether a `SpecialMesh` is the `FileMesh` type that reads its asset fields.
fn special_mesh_reads_assets(instance: &Instance) -> bool {
    match instance.get_property("MeshType") {
        Some(Variant::Enum(value)) => value.0 == 5,
        Some(Variant::Int32(value)) => value == 5,
        _ => false,
    }
}

/// The first non-empty `Content` or `ContentId` alias of `instance`.
fn effective_content_ref(instance: &Instance, properties: &[&str]) -> Option<String> {
    for property in properties {
        let Some(value) = instance.get_property(property) else {
            continue;
        };
        match value {
            Variant::Content(Content::None) => continue,
            Variant::Content(Content::Object(_)) => return None,
            Variant::Content(Content::Uri(uri)) if uri.is_empty() => continue,
            Variant::Content(Content::Uri(uri)) => return Some(uri),
            Variant::ContentId(content) if content.0.is_empty() => continue,
            Variant::ContentId(content) => return Some(content.0),
            Variant::String(text) if text.is_empty() => continue,
            Variant::String(text) => return Some(text),
            _ => continue,
        }
    }
    None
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

/// Resolves the address the join session dials and its optional RUPP header.
///
/// A live join advertises a private `MachineAddress`/`ServerPort` for the game
/// server and a public `UdmuxEndpoints` entry for its relay. The private
/// address is not routable from a client, so when the response carries both a
/// relay and a 16-byte `TokenValue`, the session dials the relay and every
/// datagram is wrapped in a RUPP header carrying that token and the private
/// endpoint. Without a token the session dials the first advertised address
/// directly, which is what a rustblox-to-rustblox session does.
/// The RUPP material a live endpoint supplies: the join token and the inner
/// endpoint TLV value.
pub(crate) type RuppEndpoint = ([u8; 16], [u8; 6]);

pub(crate) fn live_endpoint(
    join: &PlaceJoin,
) -> Result<(Address, Option<RuppEndpoint>), LiveError> {
    if let (Some(relay), Some(token)) = (join.udmux_endpoints.first(), join.token_value()) {
        let token = <[u8; 16]>::try_from(token).map_err(|_| {
            LiveError::Config("the join response's TokenValue is not 16 bytes".to_owned())
        })?;
        let (host, port) = match (join.machine_address.as_deref(), join.server_port) {
            (Some(host), Some(port)) => (host, port),
            _ => (relay.address.as_str(), relay.port),
        };
        let inner = resolve_ipv4(host, port)?;
        let endpoint = RuppHeader::endpoint_value(inner, port);
        let outer = resolve_address(&relay.address, relay.port)?;
        return Ok((outer, Some((token, endpoint))));
    }
    Ok((server_address(join)?, None))
}

/// Resolves a host and port to a RakNet address.
fn resolve_address(host: &str, port: u16) -> Result<Address, LiveError> {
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

/// Resolves an IPv4 host to its four octets.
fn resolve_ipv4(host: &str, port: u16) -> Result<[u8; 4], LiveError> {
    let mut resolved = (host, port)
        .to_socket_addrs()
        .map_err(|_| LiveError::ServerAddress)?;
    match resolved.next().ok_or(LiveError::ServerAddress)? {
        SocketAddr::V4(address) => Ok(address.ip().octets()),
        SocketAddr::V6(_) => Err(LiveError::ServerAddress),
    }
}

/// Resolves the advertised game-server address without a relay.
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
    resolve_address(host, port)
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
    fn a_relay_and_token_select_the_udmux_endpoint() {
        let join =
            PlaceJoin::for_endpoint_test("10.9.8.7", 0xd75f, ("128.116.44.33", 0xd75f), [0x11; 16]);
        let (outer, rupp) = live_endpoint(&join).expect("endpoint");
        assert_eq!(
            outer,
            Address::V4 {
                address: [128, 116, 44, 33],
                port: 0xd75f
            }
        );
        let (token, endpoint) = rupp.expect("rupp metadata");
        assert_eq!(token, [0x11; 16]);
        assert_eq!(endpoint, [10, 9, 8, 7, 0xd7, 0x5f]);
    }

    #[test]
    fn without_a_token_the_machine_address_is_dialled_directly() {
        let mut join = PlaceJoin::default();
        join.machine_address = Some("127.0.0.1".to_owned());
        join.server_port = Some(40_000);
        let (outer, rupp) = live_endpoint(&join).expect("endpoint");
        assert_eq!(
            outer,
            Address::V4 {
                address: [127, 0, 0, 1],
                port: 40_000
            }
        );
        assert!(rupp.is_none());
    }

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
