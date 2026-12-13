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
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rbx_assets::AssetKind;
use rbx_dom::{Dom, EventArgs, EventObserver, Instance, SignalKind, SignalTarget};
use rbx_formats::dom::ImportReport;
use rbx_net::roblox::join::NetValueLimits;
use rbx_net::roblox::{
    ApplicationMessage, ClientEvent, ClientSession, JoinError, JoinRejection, JoinSchema,
    RTCIO_ALPN, RbxTransportJoin, RbxTransportJoinError, Referent, RtcioTransport, RuppEnvelope,
    RuppHeader, RuppTransport, SecureTransport, SecurityError, TokenAdoption, Transport,
    UdpTransport, with_remote_events,
};
use rbx_raknet::{Address, DisconnectReason};
use rbx_rtcio::client::{ExporterKeys, RtcioClient};
use rbx_rtcio::envelope::EdgeEnvelope;
use rbx_script::{ErrorRecord, NetworkError, NetworkService, OutputRecord, ScriptContextKind};
use rbx_variant::{Content, Ref, Variant};

use super::auth::{PlaceJoin, PlaceTicket, live_join_config};
use super::{Engine, EngineError, PlaceClasses, SharedContentHost};
use net::{LiveMessage, LiveNetwork, LiveNetworkSetup};

/// The real-time budget for a command-line join, in milliseconds.
pub const LIVE_JOIN_TIMEOUT_MS: u64 = 45_000;
/// The delay between polls of the wall-clock join loop.
const LIVE_JOIN_POLL: Duration = Duration::from_millis(2);
/// The QUIC/TLS handshake budget for one RbxTransport edge.
const RTCIO_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// The TLS exporter budget once the handshake completes.
const RTCIO_EXPORTER_TIMEOUT: f64 = 1.0;
/// The longest redacted transport diagnostic a caller sees.
const RTCIO_ERROR_CHARS: usize = 1024;

/// Which transport a live join may use.
///
/// The default is [`TransportChoice::Auto`]: RbxTransport (QUIC/RtcIo), which
/// mirrors the client flag `UseRbxTransportClient` (default 1,
/// `docs/spec/net-transport-roblox.md` §5.6b). Every live Game Join carries
/// the NetStack fields; a synthetic join without them fails `Auto` with a
/// typed error. `RakNet` keeps the pre-RbxTransport UDP edge, and `Rtcio`
/// selects RbxTransport explicitly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TransportChoice {
    /// Prefer RbxTransport when the join advertises it.
    #[default]
    Auto,
    /// The UDP RakNet edge only.
    RakNet,
    /// The QUIC/RtcIo edge only.
    Rtcio,
}

impl TransportChoice {
    /// Parses the `--transport` value.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "auto" => Some(Self::Auto),
            "raknet" => Some(Self::RakNet),
            "rtcio" => Some(Self::Rtcio),
            _ => None,
        }
    }

    /// The value spelled on the command line.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::RakNet => "raknet",
            Self::Rtcio => "rtcio",
        }
    }
}

impl fmt::Display for TransportChoice {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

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
    /// The join advertised RbxTransport but its fields are unusable, or the
    /// caller selected `rtcio` for a join that does not advertise it.
    RbxTransport(RbxTransportJoinError),
    /// The RtcIo/QUIC transport failed. The message is redacted.
    Rtcio(String),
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
            Self::RbxTransport(error) => write!(formatter, "RbxTransport: {error}"),
            Self::Rtcio(message) => write!(formatter, "RtcIo transport: {message}"),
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
            | Self::Rtcio(_)
            | Self::Rejected { .. }
            | Self::Disconnected(_)
            | Self::ChallengeUnsupported
            | Self::Timeout
            | Self::NotJoined
            | Self::MissingJoinData => None,
            Self::RbxTransport(error) => Some(error),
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
    failed: bool,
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
        // The no-choice constructor is the synthetic/local join path. The
        // command line goes through [`Self::connect_with_transport`] with
        // [`TransportChoice::Auto`], which prefers RbxTransport.
        Self::connect_with_transport(ticket, TransportChoice::RakNet)
    }

    /// Opens the transport the caller selected and sends the join request.
    ///
    /// `Auto` follows the join script: RbxTransport when the join advertises
    /// it, the RakNet edge otherwise. `Rtcio` against a join without
    /// RbxTransport is a typed [`LiveError::RbxTransport`]. The session's
    /// application messages are unchanged in both cases; the transport is the
    /// only difference.
    pub fn connect_with_transport(
        ticket: &PlaceTicket,
        choice: TransportChoice,
    ) -> Result<Self, LiveError> {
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
        let session_config = live.into_client_config();
        let mut session = match select_rbx_transport(join, choice)? {
            Some(rtcio) => {
                let transport = rtcio_transport(rtcio, join)?;
                ClientSession::new_rtcio(transport, session_config)
            }
            None => {
                let (server, transport) = raknet_transport(join)?;
                ClientSession::new(transport, server, client_guid(), session_config)
            }
        };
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
            failed: false,
            player_scripts: None,
            character_scripts: None,
        })
    }

    /// Advances the session by the caller's clock.
    ///
    /// A local deadline, rejection, disconnect or unsupported challenge is
    /// returned as a typed error and remembered, so later calls keep failing
    /// instead of looping until a timeout.
    pub fn poll(&mut self, now_ms: u64) -> Result<Vec<ClientEvent>, LiveError> {
        if self.failed {
            return Err(LiveError::NotJoined);
        }
        self.now_ms = now_ms;
        let mut events = self.session.poll(now_ms).map_err(LiveError::Session)?;
        if let Some(error) = Self::join_failure(&mut events) {
            self.failed = true;
            return Err(error);
        }
        Ok(events)
    }

    // A rejection and its transport close can arrive in the same poll. The
    // close attributes the rejection: `rbx-net` synthesises
    // `Rejected(Timeout)` at its own join deadline and closes locally, a peer
    // rejects over `Remote`, and an idle transport closes as `Timeout`
    // (`docs/spec/rtcio-app.md` §16.5). Keep the rejection and its kick text
    // for the peer case.
    fn join_failure(events: &mut [ClientEvent]) -> Option<LiveError> {
        let mut disconnect = None;
        let mut rejection = None;
        for event in events {
            match event {
                ClientEvent::Rejected {
                    rejection: rejected,
                    kick_message,
                } => {
                    if rejection.is_none() {
                        rejection = Some((*rejected, kick_message.take()));
                    }
                }
                ClientEvent::Disconnected(reason) => disconnect = Some(reason),
                ClientEvent::Challenge(_) => return Some(LiveError::ChallengeUnsupported),
                _ => {}
            }
        }
        if let Some((rejection, kick_message)) = rejection {
            return Some(Self::attribute_rejection(
                rejection,
                kick_message,
                disconnect.as_deref(),
            ));
        }
        disconnect.map(|reason| LiveError::Disconnected(reason.clone()))
    }

    /// Attributes one [`ClientEvent::Rejected`] to the close in its batch.
    ///
    /// A local deadline is an orderly local close, a peer rejection closes
    /// remotely, and an idle transport closes with
    /// [`DisconnectReason::Timeout`]. Only the remote case carries a server
    /// rejection, so a local deadline becomes [`LiveError::Timeout`] and an
    /// idle transport stays [`LiveError::Disconnected`]. A kick message is
    /// peer text, so a rejection carrying one is kept even when its close is
    /// local.
    fn attribute_rejection(
        rejection: JoinRejection,
        kick_message: Option<String>,
        disconnect: Option<&DisconnectReason>,
    ) -> LiveError {
        if rejection == JoinRejection::Timeout && kick_message.is_none() {
            match disconnect {
                Some(DisconnectReason::Local { .. }) => return LiveError::Timeout,
                Some(DisconnectReason::Timeout) => {
                    return LiveError::Disconnected(DisconnectReason::Timeout);
                }
                _ => {}
            }
        }
        LiveError::Rejected {
            rejection,
            kick_message,
        }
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
        Self::connect_with(ticket, None, false, TransportChoice::Auto)
    }

    /// Performs a wall-clock join with an explicit transport choice.
    pub fn connect_with_transport(
        ticket: &PlaceTicket,
        choice: TransportChoice,
    ) -> Result<Self, LiveError> {
        Self::connect_with(ticket, None, false, choice)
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
        Self::connect_with(ticket, Some(content), false, TransportChoice::Auto)
    }

    /// Performs a wall-clock join over `content` with an explicit transport.
    pub fn connect_with_content_and_transport(
        ticket: &PlaceTicket,
        content: SharedContentHost,
        choice: TransportChoice,
    ) -> Result<Self, LiveError> {
        Self::connect_with(ticket, Some(content), false, choice)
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
        Self::connect_with(ticket, Some(content), true, TransportChoice::Auto)
    }

    /// Performs a wall-clock windowed join with an explicit transport.
    pub fn connect_with_content_and_player_module_and_transport(
        ticket: &PlaceTicket,
        content: SharedContentHost,
        choice: TransportChoice,
    ) -> Result<Self, LiveError> {
        Self::connect_with(ticket, Some(content), true, choice)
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
        Self::connect_with_boot(ticket, Some(content), boot, TransportChoice::Auto)
    }

    /// Performs a wall-clock join with explicit boot configuration and
    /// transport.
    pub fn connect_with_content_and_boot_config_and_transport(
        ticket: &PlaceTicket,
        content: SharedContentHost,
        boot: LiveBootConfig,
        choice: TransportChoice,
    ) -> Result<Self, LiveError> {
        Self::connect_with_boot(ticket, Some(content), boot, choice)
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
            TransportChoice::Auto,
        )
    }

    fn connect_with(
        ticket: &PlaceTicket,
        content: Option<SharedContentHost>,
        scripted_player_module: bool,
        choice: TransportChoice,
    ) -> Result<Self, LiveError> {
        let boot = LiveBootConfig {
            scripted_player_module,
            ..LiveBootConfig::default()
        };
        Self::connect_with_boot(ticket, content, boot, choice)
    }

    fn connect_with_boot(
        ticket: &PlaceTicket,
        content: Option<SharedContentHost>,
        boot: LiveBootConfig,
        choice: TransportChoice,
    ) -> Result<Self, LiveError> {
        let mut pending = PendingJoin::connect_with_transport(ticket, choice)?;
        let start = Instant::now();
        let join_timeout_ms = std::env::var("RUSTBLOX_LIVE_JOIN_TIMEOUT_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(LIVE_JOIN_TIMEOUT_MS);
        loop {
            let now_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
            let _ = pending.poll(now_ms)?;
            if pending.is_ready() {
                return pending.finish_with_boot_config(content.clone(), boot.clone());
            }
            if now_ms >= join_timeout_ms {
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
        self.advance_profiled(seconds, None);
    }

    /// Advances the same live clock and content queue for headless frames,
    /// whether or not the frame driver is collecting timings.
    pub(crate) fn advance_profiled(
        &mut self,
        seconds: f64,
        phases: Option<&mut super::EngineFramePhases>,
    ) {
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
        self.engine.advance_profiled(seconds, phases);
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

/// Applies the caller's transport choice to one join.
fn select_rbx_transport(
    join: &PlaceJoin,
    choice: TransportChoice,
) -> Result<Option<&RbxTransportJoin>, LiveError> {
    match choice {
        TransportChoice::RakNet => Ok(None),
        // `Auto` mirrors the client flag `UseRbxTransportClient`, whose
        // default is 1 (`net-transport-roblox.md` §5.6b): RbxTransport when
        // the join carries its NetStack fields, and a typed failure when it
        // does not. The fields are always present on a live Game Join.
        TransportChoice::Auto | TransportChoice::Rtcio => match join.rbx_transport() {
            Ok(Some(rtcio)) => Ok(Some(rtcio)),
            Ok(None) => Err(LiveError::RbxTransport(RbxTransportJoinError::NotEnabled)),
            Err(error) => Err(LiveError::RbxTransport(error.clone())),
        },
    }
}

/// Opens the QUIC/RtcIo edge and wraps it as the session's datagram transport.
fn rtcio_transport(
    rtcio: &RbxTransportJoin,
    join: &PlaceJoin,
) -> Result<RtcioTransport, LiveError> {
    if quinn_log_enabled() {
        install_quinn_logger();
    }
    let mut config = rtcio.client_config(RTCIO_ALPN);
    // Probe: the edge-address SNI the official client writes.
    if std::env::var("RUSTBLOX_RTCIO_SNI").as_deref() == Ok("ip") {
        config.sni = rtcio.sni_ip();
    }
    let adoption = match std::env::var("RUSTBLOX_RTCIO_TOKEN").ok().as_deref() {
        Some("keep") => TokenAdoption::KeepJoinToken,
        Some("adopt") => TokenAdoption::AdoptServerTokenAfterFirstServerPacket,
        Some("immediate") => TokenAdoption::AdoptServerToken,
        Some("1rtt" | "one-rtt") => TokenAdoption::AdoptServerTokenForOneRtt,
        _ => TokenAdoption::default(),
    };
    let envelope = Arc::new(RuppEnvelope::from_join_with(rtcio, adoption));
    let before = rbx_rtcio::receive_segment_counters();
    let connection = RtcioClient::connect(&config, envelope, RTCIO_CONNECT_TIMEOUT)
        .map_err(|error| LiveError::Rtcio(redact_rtcio_error(&error.to_string(), join)))?;
    let after = rbx_rtcio::receive_segment_counters();
    log::debug!(
        target: "rbx_rtcio",
        "rbx-rtcio: live connect rx segments queued={} dropped={}",
        after.0.saturating_sub(before.0),
        after.1.saturating_sub(before.1)
    );
    // The peer address labels inbound datagrams; the QUIC connection is
    // already bound to the edge.
    let edge = Address::V4 {
        address: rtcio.edge_address(),
        port: rtcio.edge_port(),
    };
    RtcioTransport::from_connection(connection, edge)
        .map_err(|error| LiveError::Rtcio(redact_rtcio_error(&error.to_string(), join)))
}

/// Opens the UDP RakNet edge with its RUPP and sealed-OCR2 layers.
fn raknet_transport(join: &PlaceJoin) -> Result<(Address, Box<dyn Transport>), LiveError> {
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
            let mut secure = SecureTransport::generate(framed, server_public, relay, relay_port)
                .map_err(LiveError::Security)?;
            // The official client's 1160-byte UDP OCR2 is a 1129-byte inner
            // message plus the 31-byte RUPP header, i.e. the whole datagram is
            // padded to mtu-40. The sealed layer pads before RUPP, so it
            // reserves both the native 40 and the header.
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
    Ok((server, transport))
}

/// Removes the RUPP token and the qdmux SNI from a transport diagnostic.
///
/// The SNI embeds the token as hex, so both forms count as session material.
/// The message is also capped at [`RTCIO_ERROR_CHARS`] characters.
fn redact_rtcio_error(message: &str, join: &PlaceJoin) -> String {
    let mut text: String = message.chars().take(RTCIO_ERROR_CHARS).collect();
    if let Ok(Some(rtcio)) = join.rbx_transport() {
        let sni = rtcio.sni_hostname();
        if let Some(label) = sni.split('-').next()
            && !label.is_empty()
        {
            text = text.replace(label, "<redacted-token>");
        }
        if !sni.is_empty() {
            text = text.replace(&sni, "<redacted-sni>");
        }
    }
    text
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

/// One stage a live RbxTransport probe can reach.
///
/// The order is the order the stages become observable: the envelope counters
/// cover the datagrams `rbx-rtcio` exchanges, then connect returns after TLS,
/// then the exporter and the first RtcIo channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RtcioProbeStage {
    /// The probe produced at least one RUPP-wrapped QUIC datagram.
    RuppSent,
    /// The first wrapped datagram was the QUIC Initial (same observation as
    /// [`Self::RuppSent`] at this layer).
    QuicInitialSent,
    /// The edge answered with at least one RUPP-wrapped QUIC datagram; before
    /// TLS completes this is the QUIC Retry.
    Retry,
    /// A client datagram was wrapped after the edge's first reply: the
    /// post-Retry Initial. A stall here with no TLS is the Initial-key
    /// derivation gap of `rtcio-prefix.md` §5.
    PostRetryInitialSent,
    /// The QUIC/TLS handshake completed and the pinned certificate matched.
    TlsEstablished,
    /// The negotiated ALPN was the requested `rbx-rtcio`.
    Alpn,
    /// The TLS exporter returned both directional keys.
    Exporter,
    /// One RtcIo reliable channel opened locally.
    ChannelOpen,
    /// The edge sent application bytes after the handshake.
    FirstAppBytes,
}

impl RtcioProbeStage {
    /// The stage name reported on the command line.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RuppSent => "RUPP sent",
            Self::QuicInitialSent => "QUIC Initial sent",
            Self::Retry => "Retry",
            Self::PostRetryInitialSent => "post-Retry Initial sent",
            Self::TlsEstablished => "TLS established",
            Self::Alpn => "ALPN",
            Self::Exporter => "exporter",
            Self::ChannelOpen => "channel open",
            Self::FirstAppBytes => "first app bytes",
        }
    }
}

impl fmt::Display for RtcioProbeStage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// The SNI form one probe attempt used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RtcioSni {
    /// The edge address string, as the official client's ClientHello carried
    /// it (`rtcio-prefix.md` §4).
    EdgeAddress,
    /// The qdmux hostname of `quic-transport.md` §2.3.
    Hostname,
}

impl RtcioSni {
    /// The value reported on the command line.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::EdgeAddress => "edge-address",
            Self::Hostname => "qdmux-hostname",
        }
    }
}

/// One live probe attempt: one SNI form and one token-adoption policy.
///
/// `error` is already redacted of the RUPP token and the qdmux SNI. An attempt
/// never carries a token, a certificate hash or an exporter key.
#[derive(Debug, Clone)]
pub struct RtcioProbeAttempt {
    /// The SNI form this attempt used.
    pub sni: RtcioSni,
    /// The RUPP token policy this attempt used.
    pub token: TokenAdoption,
    /// Every stage reached, in order.
    pub stages: Vec<RtcioProbeStage>,
    /// Whether TLS completed with a certificate that matched a join pin.
    pub pin_match: bool,
    /// Whether the exporter returned two distinct, nonzero 32-byte keys.
    pub exporter_keys_ok: bool,
    /// The redacted reason the attempt stopped, if it did.
    pub error: Option<String>,
}

impl RtcioProbeAttempt {
    /// Whether `stage` was reached.
    pub fn reached(&self, stage: RtcioProbeStage) -> bool {
        self.stages.contains(&stage)
    }

    /// The furthest stage reached, if any.
    pub fn furthest(&self) -> Option<RtcioProbeStage> {
        self.stages.last().copied()
    }
}

/// Every live probe attempt for one join, and the best result.
///
/// The probe A/Bs the two token timings that `quic-transport.md` §3 and
/// `rtcio-prefix.md` §6 disagree on, using the edge-address SNI first and
/// retrying with the qdmux hostname only when the address form never reaches
/// TLS.
#[derive(Debug, Clone)]
pub struct RtcioProbeReport {
    /// The place id of the join the probe used.
    pub place_id: i64,
    /// Each attempt, in run order.
    pub attempts: Vec<RtcioProbeAttempt>,
}

impl RtcioProbeReport {
    /// The attempt that reached the most stages.
    pub fn best(&self) -> Option<&RtcioProbeAttempt> {
        self.attempts
            .iter()
            .max_by_key(|attempt| attempt.stages.len())
    }

    /// Whether any attempt reached `stage`.
    pub fn reached(&self, stage: RtcioProbeStage) -> bool {
        self.attempts.iter().any(|attempt| attempt.reached(stage))
    }

    /// The furthest stage any attempt reached, if any.
    pub fn furthest(&self) -> Option<RtcioProbeStage> {
        self.attempts
            .iter()
            .filter_map(RtcioProbeAttempt::furthest)
            .max()
    }

    /// Whether any attempt completed TLS against a pinned certificate.
    pub fn pin_match(&self) -> bool {
        self.attempts.iter().any(|attempt| attempt.pin_match)
    }

    /// Whether any attempt derived two distinct, nonzero exporter keys.
    pub fn exporter_keys_ok(&self) -> bool {
        self.attempts.iter().any(|attempt| attempt.exporter_keys_ok)
    }

    /// The best attempt's redacted failure, if it failed.
    pub fn error(&self) -> Option<&str> {
        self.best().and_then(|attempt| attempt.error.as_deref())
    }
}

/// Attempts the live RbxTransport edge of `ticket` and reports every stage.
///
/// Each attempt opens a fresh QUIC connection with the join's RUPP envelope,
/// completes TLS against the pinned certificate, exports the RtcIo session
/// keys, opens the `Replication` control and data channels, sends the normal
/// `0x8A` join and waits up to `wait` for the edge's first application event.
/// The probe runs both token policies with the edge-address SNI; only when
/// neither reaches TLS does it retry with the qdmux hostname. Stages reached
/// before a failure are still reported, so a caller sees how far the live edge
/// got (including a stall right after the post-Retry Initial).
///
/// # Errors
///
/// Returns [`LiveError::RbxTransport`] when the join does not advertise
/// RbxTransport or its fields are invalid. Transport failures are recorded in
/// [`RtcioProbeAttempt::error`] instead, because partial progress is the
/// result.
pub fn probe_rtcio(ticket: &PlaceTicket, wait: Duration) -> Result<RtcioProbeReport, LiveError> {
    if quinn_log_enabled() {
        install_quinn_logger();
    }
    let join = ticket.join();
    let rtcio = match join.rbx_transport() {
        Ok(Some(rtcio)) => rtcio,
        Ok(None) => return Err(LiveError::RbxTransport(RbxTransportJoinError::NotEnabled)),
        Err(error) => return Err(LiveError::RbxTransport(error.clone())),
    };
    let max_attempts = max_probe_attempts();
    let mut attempts = Vec::new();
    'outer: for sni in [RtcioSni::Hostname, RtcioSni::EdgeAddress] {
        let mut reached_tls = false;
        for token in [
            TokenAdoption::KeepJoinToken,
            TokenAdoption::AdoptServerToken,
            TokenAdoption::AdoptServerTokenAfterFirstServerPacket,
        ] {
            let label = format!(
                "attempt={} sni={} token={}",
                attempts.len() + 1,
                sni.as_str(),
                token.as_str()
            );
            let before = rbx_rtcio::receive_segment_counters();
            let attempt = probe_attempt(ticket, join, rtcio, sni, token, &label, wait);
            let after = rbx_rtcio::receive_segment_counters();
            let queued = after.0.saturating_sub(before.0);
            let dropped = after.1.saturating_sub(before.1);
            eprintln!("rtcio-trace {label} rx_segments queued={queued} dropped={dropped}");
            log::debug!("rbx-rtcio: {label} rx segments queued={queued} dropped={dropped}");
            reached_tls |= attempt.reached(RtcioProbeStage::TlsEstablished);
            attempts.push(attempt);
            if attempts.len() >= max_attempts {
                break 'outer;
            }
        }
        if reached_tls {
            break;
        }
    }
    Ok(RtcioProbeReport {
        place_id: join.place_id,
        attempts,
    })
}

fn probe_attempt(
    ticket: &PlaceTicket,
    join: &PlaceJoin,
    rtcio: &RbxTransportJoin,
    sni: RtcioSni,
    token: TokenAdoption,
    label: &str,
    wait: Duration,
) -> RtcioProbeAttempt {
    let mut attempt = RtcioProbeAttempt {
        sni,
        token,
        stages: Vec::new(),
        pin_match: false,
        exporter_keys_ok: false,
        error: None,
    };
    let sni_value = match sni {
        RtcioSni::EdgeAddress => rtcio.sni_ip(),
        RtcioSni::Hostname => rtcio.sni_hostname(),
    };
    let config = rtcio.client_config_with_sni(&sni_value, RTCIO_ALPN);
    let stage = Arc::new(StageEnvelope::new(RuppEnvelope::from_join_with(
        rtcio, token,
    )));
    let trace = trace_enabled();
    let capture = capture_enabled().then(|| Mutex::new(ProbeCapture::new(label)));
    let envelope: Arc<dyn EdgeEnvelope> = if trace || capture.is_some() {
        Arc::new(TraceEnvelope::new(
            Arc::clone(&stage),
            label.to_owned(),
            trace,
            capture,
        ))
    } else {
        Arc::clone(&stage) as Arc<dyn EdgeEnvelope>
    };
    let connection = match RtcioClient::connect(&config, envelope, RTCIO_CONNECT_TIMEOUT) {
        Ok(connection) => connection,
        Err(error) => {
            stage.record_into(&mut attempt.stages);
            attempt.error = Some(redact_rtcio_error(&error.to_string(), join));
            return attempt;
        }
    };
    attempt.pin_match = true;
    stage.record_into(&mut attempt.stages);
    attempt.stages.push(RtcioProbeStage::TlsEstablished);
    attempt.stages.push(RtcioProbeStage::Alpn);
    let keys = match connection.exporter(RTCIO_EXPORTER_TIMEOUT) {
        Ok(keys) => keys,
        Err(error) => {
            attempt.error = Some(redact_rtcio_error(&error.to_string(), join));
            return attempt;
        }
    };
    attempt.exporter_keys_ok = exporter_keys_ok(&keys);
    attempt.stages.push(RtcioProbeStage::Exporter);
    let peer = Address::V4 {
        address: rtcio.edge_address(),
        port: rtcio.edge_port(),
    };
    let transport = match RtcioTransport::from_connection(connection, peer) {
        Ok(transport) => transport,
        Err(error) => {
            attempt.error = Some(redact_rtcio_error(&error.to_string(), join));
            return attempt;
        }
    };
    attempt.stages.push(RtcioProbeStage::ChannelOpen);
    let session_config = match live_join_config(ticket) {
        Ok(config) => config.into_client_config(),
        Err(error) => {
            attempt.error = Some(redact_rtcio_error(&error.to_string(), join));
            return attempt;
        }
    };
    let mut session = ClientSession::new_rtcio(transport, session_config);
    let start = Instant::now();
    let deadline = start + wait;
    loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let now_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
        match session.poll(now_ms) {
            Ok(events) => {
                if trace_enabled() {
                    for event in &events {
                        match event {
                            ClientEvent::Rejected {
                                rejection,
                                kick_message,
                            } => eprintln!(
                                "rtcio-trace {label} event=Rejected code={} reason={rejection:?} kick={:?}",
                                rejection.reason_code(),
                                kick_message
                                    .as_deref()
                                    .map(|text| { text.chars().take(120).collect::<String>() })
                            ),
                            _ => {
                                eprintln!("rtcio-trace {label} event={}", client_event_kind(event))
                            }
                        }
                    }
                }
                if session.app_packets_received() > 0 || session.is_joined() {
                    attempt.stages.push(RtcioProbeStage::FirstAppBytes);
                    break;
                }
            }
            Err(error) => {
                attempt.error = Some(redact_rtcio_error(&error.to_string(), join));
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    attempt
}

fn client_event_kind(event: &ClientEvent) -> &'static str {
    match event {
        ClientEvent::Connected => "Connected",
        ClientEvent::FeatureReply(_) => "FeatureReply",
        ClientEvent::Challenge(_) => "Challenge",
        ClientEvent::Globals(_) => "Globals",
        ClientEvent::Schema(_) => "Schema",
        ClientEvent::Joined(_) => "Joined",
        ClientEvent::Ping { .. } => "Ping",
        ClientEvent::Rejected { .. } => "Rejected",
        ClientEvent::Disconnected(_) => "Disconnected",
        _ => "Other",
    }
}

fn exporter_keys_ok(keys: &ExporterKeys) -> bool {
    keys.c2s != keys.s2c
        && keys.c2s.iter().any(|byte| *byte != 0)
        && keys.s2c.iter().any(|byte| *byte != 0)
}

/// Counts the envelope operations `rbx-rtcio` performs during one connect.
struct StageEnvelope {
    inner: RuppEnvelope,
    wrapped: AtomicU64,
    unwrapped: AtomicU64,
    wraps_after_reply: AtomicU64,
}

impl StageEnvelope {
    fn new(inner: RuppEnvelope) -> Self {
        Self {
            inner,
            wrapped: AtomicU64::new(0),
            unwrapped: AtomicU64::new(0),
            wraps_after_reply: AtomicU64::new(0),
        }
    }

    fn record_into(&self, stages: &mut Vec<RtcioProbeStage>) {
        if self.wrapped.load(Ordering::Relaxed) > 0 {
            stages.push(RtcioProbeStage::RuppSent);
            stages.push(RtcioProbeStage::QuicInitialSent);
        }
        if self.unwrapped.load(Ordering::Relaxed) > 0 {
            stages.push(RtcioProbeStage::Retry);
        }
        if self.wraps_after_reply.load(Ordering::Relaxed) > 0 {
            stages.push(RtcioProbeStage::PostRetryInitialSent);
        }
    }
}

impl EdgeEnvelope for StageEnvelope {
    fn wrap(&self, inner: &[u8], out: &mut Vec<u8>) {
        if self.unwrapped.load(Ordering::Relaxed) > 0 {
            self.wraps_after_reply.fetch_add(1, Ordering::Relaxed);
        }
        self.wrapped.fetch_add(1, Ordering::Relaxed);
        self.inner.wrap(inner, out);
    }

    fn unwrap<'q>(&self, datagram: &'q [u8]) -> Option<&'q [u8]> {
        let payload = self.inner.unwrap(datagram);
        if payload.is_some() {
            self.unwrapped.fetch_add(1, Ordering::Relaxed);
        }
        payload
    }
}

/// Whether the live probe prints quinn's own transport diagnostics.
fn quinn_log_enabled() -> bool {
    matches!(
        std::env::var("RUSTBLOX_RTCIO_QUINN_LOG").ok().as_deref(),
        Some("1" | "true" | "TRUE" | "on")
    )
}

/// A stderr logger for quinn and rbx-rtcio records only.
struct QuinnLogger;

impl log::Log for QuinnLogger {
    fn enabled(&self, _metadata: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        let target = record.target();
        if target.starts_with("quinn")
            || target.starts_with("rustls")
            || target.starts_with("rbx_rtcio")
            || target.starts_with("rbx_net")
        {
            eprintln!("rtcio-log [{} {target}] {}", record.level(), record.args());
        }
    }

    fn flush(&self) {}
}

static QUINN_LOGGER: QuinnLogger = QuinnLogger;
static QUINN_LOGGER_ONCE: Once = Once::new();

fn install_quinn_logger() {
    QUINN_LOGGER_ONCE.call_once(|| {
        let _ = log::set_logger(&QUINN_LOGGER);
        log::set_max_level(log::LevelFilter::Trace);
    });
}

/// The largest number of probe attempts to run (diagnostic override).
fn max_probe_attempts() -> usize {
    std::env::var("RUSTBLOX_RTCIO_MAX_ATTEMPTS")
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|value| *value > 0)
        .unwrap_or(usize::MAX)
}

/// Whether the live probe writes the QUIC bytes for offline analysis.
fn capture_enabled() -> bool {
    matches!(
        std::env::var("RUSTBLOX_RTCIO_CAPTURE").ok().as_deref(),
        Some("1" | "true" | "TRUE" | "on")
    )
}

fn capture_root() -> PathBuf {
    std::env::var_os("RUSTBLOX_RTCIO_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/rtcio-live"))
}

/// A UTC timestamp of the form `YYYYMMDDTHHMMSSZ`.
fn utc_stamp() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    let days = i64::try_from(seconds / 86_400).unwrap_or(0);
    let rest = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}{month:02}{day:02}T{:02}{:02}{:02}Z",
        rest / 3600,
        (rest / 60) % 60,
        rest % 60
    )
}

/// Converts days since the Unix epoch to a civil date.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    // Howard Hinnant's `civil_from_days`.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    (year + i64::from(month <= 2), month as u32, day as u32)
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// The parts of a QUIC long header the offline analysis needs.
struct LongHeader {
    form: &'static str,
    dcid: Vec<u8>,
    scid: Vec<u8>,
    token: Vec<u8>,
}

/// Parses the DCID, SCID and token of a QUIC long-header packet.
fn parse_quic_long(datagram: &[u8]) -> Option<LongHeader> {
    if datagram.len() < 7 || datagram[0] & 0x80 == 0 {
        return None;
    }
    let form = quic_form(datagram[0]);
    let mut offset = 5usize;
    let dcid_len = usize::from(*datagram.get(offset)?);
    offset += 1;
    let dcid = datagram
        .get(offset..offset.checked_add(dcid_len)?)?
        .to_vec();
    offset += dcid_len;
    let scid_len = usize::from(*datagram.get(offset)?);
    offset += 1;
    let scid = datagram
        .get(offset..offset.checked_add(scid_len)?)?
        .to_vec();
    offset += scid_len;
    let token = match form {
        "long/retry" => {
            let end = datagram.len().checked_sub(16)?;
            if offset > end {
                return None;
            }
            datagram[offset..end].to_vec()
        }
        "long/initial" => {
            let (length, used) = quic_varint(datagram.get(offset..)?)?;
            offset += used;
            let length = usize::try_from(length).ok()?;
            datagram
                .get(offset..offset.checked_add(length)?)
                .map(<[u8]>::to_vec)
                .unwrap_or_default()
        }
        _ => Vec::new(),
    };
    Some(LongHeader {
        form,
        dcid,
        scid,
        token,
    })
}

/// Decodes a QUIC variable-length integer (RFC 9000 §16).
fn quic_varint(bytes: &[u8]) -> Option<(u64, usize)> {
    let first = *bytes.first()?;
    let width = 1usize << (first >> 6);
    let mut value = u64::from(first & 0x3f);
    for byte in bytes.get(1..width)? {
        value = (value << 8) | u64::from(*byte);
    }
    Some((value, width))
}

/// One captured datagram, as recorded in `capture.json`.
#[derive(Clone, serde::Serialize)]
struct CaptureDatagram {
    file: String,
    len: usize,
    t_ms: f64,
    form: String,
    dcid: String,
    scid: String,
    token: String,
}

/// A best-effort `/tmp` capture of the QUIC bytes around one probe attempt.
///
/// The directory holds the first client Initial, the Retry and every server
/// Initial with the RUPP prefix stripped, plus `capture.json`. The Retry token
/// is session material; it is written only here, never logged or committed.
struct ProbeCapture {
    dir: PathBuf,
    label: String,
    stamp: String,
    start: Instant,
    client_initials: Vec<CaptureDatagram>,
    retry: Option<CaptureDatagram>,
    server_initials: Vec<CaptureDatagram>,
    inbound: Vec<serde_json::Value>,
}

impl ProbeCapture {
    fn new(label: &str) -> Self {
        let stamp = utc_stamp();
        let safe: String = label
            .chars()
            .map(|character| {
                if character.is_ascii_alphanumeric() || character == '-' {
                    character
                } else {
                    '-'
                }
            })
            .collect();
        let dir = capture_root().join(format!("{stamp}-{safe}"));
        let _ = std::fs::create_dir_all(&dir);
        eprintln!("rtcio-capture dir={}", dir.display());
        Self {
            dir,
            label: label.to_owned(),
            stamp,
            start: Instant::now(),
            client_initials: Vec::new(),
            retry: None,
            server_initials: Vec::new(),
            inbound: Vec::new(),
        }
    }

    fn save(&self, file: &str, inner: &[u8], header: &LongHeader) -> CaptureDatagram {
        let _ = std::fs::write(self.dir.join(file), inner);
        CaptureDatagram {
            file: file.to_owned(),
            len: inner.len(),
            t_ms: self.start.elapsed().as_secs_f64() * 1000.0,
            form: header.form.to_owned(),
            dcid: hex(&header.dcid),
            scid: hex(&header.scid),
            token: hex(&header.token),
        }
    }

    fn record_outbound(&mut self, datagram: &[u8]) {
        const MAX_CLIENT_INITIALS: usize = 8;
        if self.client_initials.len() >= MAX_CLIENT_INITIALS {
            return;
        }
        if let Some(header) = parse_quic_long(datagram)
            && header.form == "long/initial"
        {
            let file = format!("client-initial-{}.bin", self.client_initials.len() + 1);
            let captured = self.save(&file, datagram, &header);
            self.client_initials.push(captured);
        }
    }

    fn record_inbound(&mut self, datagram: &[u8]) {
        let rupp = rupp_prefix_len(datagram);
        let Some(inner) = datagram.get(rupp..) else {
            return;
        };
        let form = inner
            .first()
            .map(|first| quic_form(*first))
            .unwrap_or("empty");
        let mut summary = serde_json::json!({
            "t_ms": self.start.elapsed().as_secs_f64() * 1000.0,
            "len": datagram.len(),
            "rupp": rupp,
            "form": form,
        });
        if form == "long/retry" && self.retry.is_none() {
            if let Some(header) = parse_quic_long(inner) {
                let captured = self.save("retry-1.bin", inner, &header);
                summary["file"] = serde_json::json!(captured.file);
                self.retry = Some(captured);
            }
        } else if form == "long/initial"
            && let Some(header) = parse_quic_long(inner)
        {
            let file = format!("server-initial-{}.bin", self.server_initials.len() + 1);
            let captured = self.save(&file, inner, &header);
            summary["file"] = serde_json::json!(captured.file);
            self.server_initials.push(captured);
        }
        self.inbound.push(summary);
    }

    fn sidecar(&self) -> serde_json::Value {
        serde_json::json!({
            "schema": "rtcio-live-capture-v1",
            "label": self.label,
            "utc": self.stamp,
            "client_initial": self.client_initials.first(),
            "client_initials": &self.client_initials,
            "our_scid": self.client_initials.first().map(|item| item.scid.clone()),
            "pre_retry_dcid": self.client_initials.first().map(|item| item.dcid.clone()),
            "retry": self.retry,
            "retry_scid": self.retry.as_ref().map(|item| item.scid.clone()),
            "retry_token_hex": self.retry.as_ref().map(|item| item.token.clone()),
            "server_initials": self.server_initials,
            "inbound": self.inbound,
        })
    }
}

impl Drop for ProbeCapture {
    fn drop(&mut self) {
        if let Ok(bytes) = serde_json::to_vec_pretty(&self.sidecar()) {
            let _ = std::fs::write(self.dir.join("capture.json"), bytes);
        }
    }
}

/// Whether the live probe prints its datagram trace.
fn trace_enabled() -> bool {
    matches!(
        std::env::var("RUSTBLOX_RTCIO_TRACE").ok().as_deref(),
        Some("1" | "true" | "TRUE" | "on")
    )
}

/// The declared RUPP prefix length, or zero for a bare datagram.
fn rupp_prefix_len(datagram: &[u8]) -> usize {
    if datagram.len() < 4 || datagram[..2] != [0x01, 0x00] {
        return 0;
    }
    let declared = usize::from(u16::from_be_bytes([datagram[2], datagram[3]]));
    if (4..=datagram.len()).contains(&declared) {
        declared
    } else {
        0
    }
}

/// The RUPP TLV1 token kind (`0x01` join, `0x02` server), when present.
fn rupp_token_kind(datagram: &[u8]) -> Option<u8> {
    let declared = rupp_prefix_len(datagram);
    let mut offset = 4usize;
    while offset + 2 <= declared {
        let tag = datagram[offset];
        let length = usize::from(datagram[offset + 1]);
        let start = offset + 2;
        let end = start + length;
        if end > declared {
            return None;
        }
        if tag == 0x01 && length == 0x11 {
            return Some(datagram[start]);
        }
        offset = end;
    }
    None
}

/// The QUIC header form named from its first byte (`rtcio-prefix.md` §2).
fn quic_form(first: u8) -> &'static str {
    // RFC 9000 §17.2: the header-form bit is 0x80; 0x40 is the fixed bit in a
    // long header and the spin bit in a short header.
    if first & 0x80 == 0 {
        return "short/1rtt";
    }
    match (first >> 4) & 0x03 {
        0 => "long/initial",
        1 => "long/0rtt",
        2 => "long/handshake",
        _ => "long/retry",
    }
}

/// Prints one line per datagram: sizes, RUPP token kind and QUIC form only.
///
/// Payload bytes, RUPP tokens and connection IDs never reach the log.
struct TraceEnvelope {
    inner: Arc<StageEnvelope>,
    label: String,
    start: Instant,
    trace: bool,
    capture: Option<Mutex<ProbeCapture>>,
}

impl TraceEnvelope {
    fn new(
        inner: Arc<StageEnvelope>,
        label: String,
        trace: bool,
        capture: Option<Mutex<ProbeCapture>>,
    ) -> Self {
        Self {
            inner,
            label,
            start: Instant::now(),
            trace,
            capture,
        }
    }

    fn emit(&self, direction: &str, datagram: &[u8]) {
        if !self.trace {
            return;
        }
        let rupp = rupp_prefix_len(datagram);
        let first = datagram.get(rupp).copied().unwrap_or(0);
        let kind = rupp_token_kind(datagram)
            .map(|kind| kind.to_string())
            .unwrap_or_else(|| "-".to_owned());
        let millis = self.start.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "rtcio-trace {} t={millis:.1}ms dir={direction} len={} rupp={rupp} \
             token_kind={kind} quic={} first=0x{first:02x}",
            self.label,
            datagram.len(),
            quic_form(first)
        );
    }
}

impl EdgeEnvelope for TraceEnvelope {
    fn wrap(&self, inner: &[u8], out: &mut Vec<u8>) {
        let start = out.len();
        self.inner.wrap(inner, out);
        let framed = &out[start..];
        if let Some(capture) = &self.capture {
            let rupp = rupp_prefix_len(framed);
            capture
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .record_outbound(&framed[rupp..]);
        }
        self.emit("tx", framed);
    }

    fn unwrap<'q>(&self, datagram: &'q [u8]) -> Option<&'q [u8]> {
        if let Some(capture) = &self.capture {
            capture
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .record_inbound(datagram);
        }
        self.emit("rx", datagram);
        self.inner.unwrap(datagram)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rbx_net::roblox::{
        ClientConfig, MemoryTransport, ServerConfig, ServerSession, TicketRequest, TicketVerdict,
        TicketVerifier, VerifiedIdentity,
    };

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
    fn a_transport_close_does_not_hide_the_join_rejection() {
        let mut events = [
            ClientEvent::Rejected {
                rejection: JoinRejection::BadHash,
                kick_message: Some("ticket rejected".into()),
            },
            ClientEvent::Disconnected(DisconnectReason::Remote { reason: Some(257) }),
        ];
        assert!(matches!(
            PendingJoin::join_failure(&mut events),
            Some(LiveError::Rejected {
                rejection: JoinRejection::BadHash,
                kick_message: Some(message),
            }) if message == "ticket rejected"
        ));
        assert!(matches!(
            PendingJoin::join_failure(&mut events[1..]),
            Some(LiveError::Disconnected(DisconnectReason::Remote {
                reason: Some(257)
            }))
        ));
    }

    #[test]
    fn a_local_deadline_close_is_a_timeout_not_a_rejection() {
        let mut events = [
            ClientEvent::Rejected {
                rejection: JoinRejection::Timeout,
                kick_message: None,
            },
            ClientEvent::Disconnected(DisconnectReason::Local {
                reason: Some(JoinRejection::Timeout.reason_code()),
            }),
        ];
        assert!(matches!(
            PendingJoin::join_failure(&mut events),
            Some(LiveError::Timeout)
        ));
    }

    #[test]
    fn a_remote_timeout_code_is_still_a_server_rejection() {
        let mut events = [
            ClientEvent::Rejected {
                rejection: JoinRejection::Timeout,
                kick_message: None,
            },
            ClientEvent::Disconnected(DisconnectReason::Remote {
                reason: Some(JoinRejection::Timeout.reason_code()),
            }),
        ];
        assert!(matches!(
            PendingJoin::join_failure(&mut events),
            Some(LiveError::Rejected {
                rejection: JoinRejection::Timeout,
                kick_message: None,
            })
        ));
    }

    #[test]
    fn a_kick_message_survives_a_local_deadline_close() {
        let mut events = [
            ClientEvent::Rejected {
                rejection: JoinRejection::Timeout,
                kick_message: Some("server says no".into()),
            },
            ClientEvent::Disconnected(DisconnectReason::Local {
                reason: Some(JoinRejection::Timeout.reason_code()),
            }),
        ];
        assert!(matches!(
            PendingJoin::join_failure(&mut events),
            Some(LiveError::Rejected {
                rejection: JoinRejection::Timeout,
                kick_message: Some(message),
            }) if message == "server says no"
        ));
    }

    /// A [`PendingJoin`] over an in-memory transport pair with the caller's
    /// application join budget. A server session stays unpolled until the
    /// caller polls it, so delivery and timers are fully deterministic.
    fn pending_over_memory(
        join_timeout_ms: u64,
        verifier: Box<dyn TicketVerifier>,
    ) -> (PendingJoin, ServerSession) {
        let (client_transport, server_transport) = MemoryTransport::pair(7);
        let session = ClientSession::new(
            Box::new(client_transport),
            MemoryTransport::SERVER,
            0x0123_4567_89AB_CDEF,
            ClientConfig {
                ticket: b"TICKET".to_vec(),
                player_id: 9,
                join_timeout_ms,
                ..ClientConfig::default()
            },
        );
        let server = ServerSession::new(
            Box::new(server_transport),
            0x0FED_CBA9_8765_4321,
            ServerConfig::default(),
            verifier,
        );
        let pending = PendingJoin {
            session,
            place_id: 123,
            player_id: 9,
            payloads: Rc::new(RefCell::new(Vec::new())),
            join_data_end: Rc::new(Cell::new(false)),
            now_ms: 0,
            failed: false,
            player_scripts: None,
            character_scripts: None,
        };
        (pending, server)
    }

    fn accepting_verifier() -> Box<dyn TicketVerifier> {
        Box::new(|request: &TicketRequest<'_>| {
            TicketVerdict::Accepted(VerifiedIdentity {
                player_id: request.player_id,
            })
        })
    }

    fn rejecting_verifier() -> Box<dyn TicketVerifier> {
        Box::new(|_: &TicketRequest<'_>| TicketVerdict::Rejected(JoinRejection::InvalidTicket))
    }

    /// Polls the in-memory pair one millisecond at a time until the client
    /// reports `Connected`. The application join deadline starts that tick.
    fn poll_until_connected(pending: &mut PendingJoin, server: &mut ServerSession) -> u64 {
        for now in 1..=2_000 {
            let _ = server.poll(now).expect("server poll");
            let events = pending.poll(now).expect("client poll");
            if events
                .iter()
                .any(|event| matches!(event, ClientEvent::Connected))
            {
                return now;
            }
        }
        panic!("the client never connected");
    }

    #[test]
    fn the_local_join_deadline_is_a_timeout_not_a_rejection() {
        let (mut pending, mut server) = pending_over_memory(50, accepting_verifier());
        let connected = poll_until_connected(&mut pending, &mut server);
        let error = pending
            .poll(connected + 50)
            .expect_err("the local deadline must end the join");
        assert!(matches!(error, LiveError::Timeout), "{error:?}");
        assert_eq!(error.to_string(), "the live join timed out");
        assert!(matches!(
            pending.poll(connected + 51),
            Err(LiveError::NotJoined)
        ));
    }

    #[test]
    fn a_remote_rejection_keeps_its_kick_text() {
        let (mut pending, mut server) = pending_over_memory(30_000, rejecting_verifier());
        let mut now = 0u64;
        let error = loop {
            now += 1;
            let _ = server.poll(now).expect("server poll");
            match pending.poll(now) {
                Ok(_) => assert!(now < 2_000, "the rejection never arrived"),
                Err(error) => break error,
            }
        };
        assert!(
            matches!(
                &error,
                LiveError::Rejected {
                    rejection: JoinRejection::InvalidTicket,
                    kick_message: Some(message),
                } if message == "join ticket is invalid"
            ),
            "{error:?}"
        );
    }

    #[test]
    fn an_idle_transport_is_a_disconnect_not_a_server_rejection() {
        let (mut pending, mut server) = pending_over_memory(30_000, accepting_verifier());
        let connected = poll_until_connected(&mut pending, &mut server);
        // Stop polling the server. RakNet's idle timer is shorter than the
        // application join deadline and stays a transport observation.
        let error = pending
            .poll(connected + 10_000)
            .expect_err("the idle transport must end the join");
        assert!(
            matches!(error, LiveError::Disconnected(DisconnectReason::Timeout)),
            "{error:?}"
        );
    }

    #[test]
    fn the_join_data_end_tag_accepts_both_byte_orders() {
        assert!(is_end_tag(&[0, 0, 0, 13]));
        assert!(is_end_tag(&[13, 0, 0, 0]));
        assert!(!is_end_tag(&[0, 0, 0, 12]));
        assert!(!is_end_tag(&[]));
    }

    #[test]
    fn the_capture_reads_long_header_cids_and_tokens() {
        let initial = [0xc0, 0, 0, 0, 1, 2, 0xaa, 0xbb, 2, 0xcc, 0xdd, 0x00, 0x00];
        let header = parse_quic_long(&initial).expect("initial");
        assert_eq!(header.form, "long/initial");
        assert_eq!(header.dcid, [0xaa, 0xbb]);
        assert_eq!(header.scid, [0xcc, 0xdd]);
        assert!(header.token.is_empty());

        let mut retry = vec![0xf0, 0, 0, 0, 1, 0, 1, 0xee];
        retry.extend_from_slice(&[0x12, 0x34]);
        retry.extend_from_slice(&[0u8; 16]);
        let header = parse_quic_long(&retry).expect("retry");
        assert_eq!(header.form, "long/retry");
        assert!(header.dcid.is_empty());
        assert_eq!(header.scid, [0xee]);
        assert_eq!(header.token, [0x12, 0x34]);
    }

    #[test]
    fn capture_timestamps_use_the_civil_calendar() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(1), (1970, 1, 2));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
    }

    #[test]
    fn the_trace_classifies_quic_headers_and_rupp_tokens() {
        assert_eq!(quic_form(0xc3), "long/initial");
        assert_eq!(quic_form(0xf0), "long/retry");
        assert_eq!(quic_form(0xe2), "long/handshake");
        assert_eq!(quic_form(0xd0), "long/0rtt");
        assert_eq!(quic_form(0x40), "short/1rtt");
        assert_eq!(quic_form(0x00), "short/1rtt");

        let mut retry = vec![0x01, 0x00, 0x00, 0x17, 0x01, 0x11, 0x02];
        retry.extend_from_slice(&[0x77; 16]);
        retry.push(0xf0);
        assert_eq!(rupp_prefix_len(&retry), 23);
        assert_eq!(rupp_token_kind(&retry), Some(2));
        assert_eq!(rupp_prefix_len(b"bare"), 0);
        assert_eq!(rupp_token_kind(b"bare"), None);
    }

    #[test]
    fn the_probe_separates_retry_from_the_post_retry_initial() {
        let envelope = StageEnvelope::new(RuppEnvelope::new([0x11; 16], [10, 0, 0, 1, 0, 80]));
        let mut out = Vec::new();
        envelope.wrap(b"initial", &mut out);
        let mut stages = Vec::new();
        envelope.record_into(&mut stages);
        assert_eq!(
            stages,
            vec![RtcioProbeStage::RuppSent, RtcioProbeStage::QuicInitialSent]
        );

        // A four-byte RUPP header with no TLVs is a valid reply envelope.
        assert!(envelope.unwrap(&[0x01, 0x00, 0x00, 0x04]).is_some());
        let mut stages = Vec::new();
        envelope.record_into(&mut stages);
        assert_eq!(
            stages,
            vec![
                RtcioProbeStage::RuppSent,
                RtcioProbeStage::QuicInitialSent,
                RtcioProbeStage::Retry
            ]
        );

        envelope.wrap(b"post-retry", &mut Vec::new());
        let mut stages = Vec::new();
        envelope.record_into(&mut stages);
        assert_eq!(
            stages,
            vec![
                RtcioProbeStage::RuppSent,
                RtcioProbeStage::QuicInitialSent,
                RtcioProbeStage::Retry,
                RtcioProbeStage::PostRetryInitialSent
            ]
        );
    }

    #[test]
    fn the_transport_names_round_trip() {
        assert_eq!(TransportChoice::parse("auto"), Some(TransportChoice::Auto));
        assert_eq!(
            TransportChoice::parse("raknet"),
            Some(TransportChoice::RakNet)
        );
        assert_eq!(
            TransportChoice::parse("rtcio"),
            Some(TransportChoice::Rtcio)
        );
        assert_eq!(TransportChoice::parse("quic"), None);
        assert_eq!(TransportChoice::default().as_str(), "auto");
    }

    #[test]
    fn auto_and_rtcio_require_the_netstack_fields() {
        let join = PlaceJoin::default();
        for choice in [TransportChoice::Auto, TransportChoice::Rtcio] {
            assert!(matches!(
                select_rbx_transport(&join, choice),
                Err(LiveError::RbxTransport(RbxTransportJoinError::NotEnabled))
            ));
        }
        assert!(
            select_rbx_transport(&join, TransportChoice::RakNet)
                .expect("raknet")
                .is_none()
        );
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
