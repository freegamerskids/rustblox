//! Teleport policy, manifests, reserved servers and the local handoff.
//!
//! The real service needs Roblox's backend. The local engine has two
//! policies: `deny`, which makes every initiating call raise, and `local`,
//! which routes only places listed in a user-supplied manifest and leaves a
//! pending handoff file for a destination process or a later run.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::ServiceError;
use crate::http::Context;
use crate::json;
use crate::path::percent_encode;
use crate::rng::{DEFAULT_SEED, DeterministicRng, uuid_from_bytes};
use crate::root::{DataRoot, write_atomic};
use crate::value::Value;

/// The host teleport policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TeleportPolicy {
    /// No teleport ever happens.
    #[default]
    Deny,
    /// Local manifest places only.
    Local,
}

/// The supported manifest format.
pub const MANIFEST_FORMAT: u32 = 1;
/// The supported teleport file format.
pub const TELEPORT_FORMAT: u32 = 1;
/// The maximum players in one teleport.
pub const MAX_TELEPORT_PLAYERS: usize = 50;
/// The flood window in milliseconds.
pub const FLOOD_WINDOW_MS: i64 = 60_000;
/// The maximum requests in one flood window.
pub const FLOOD_LIMIT: usize = 10;
/// The liveness threshold for `teleport/servers.json`.
pub const SERVER_LIVE_MS: i64 = 60_000;

/// One place in the local manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaceEntry {
    /// Place file relative to the manifest or data root.
    #[serde(default)]
    pub file: String,
    /// Spawn names; the first is the default.
    #[serde(default)]
    pub spawns: Vec<String>,
}

/// The user-supplied places manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlacesManifest {
    /// Format version.
    pub format: u32,
    /// Universe id.
    pub universe_id: u64,
    /// Start place id.
    pub start_place_id: u64,
    /// Places keyed by decimal place id.
    #[serde(default)]
    pub places: BTreeMap<String, PlaceEntry>,
}

impl PlacesManifest {
    /// Loads and validates a manifest file.
    pub fn load(path: &Path) -> Result<Self, ServiceError> {
        let bytes = std::fs::read(path).map_err(|error| {
            ServiceError::symbolic(
                "TeleportService",
                format!("invalid places manifest: {error}"),
            )
        })?;
        let manifest: Self = serde_json::from_slice(&bytes)
            .map_err(|_| ServiceError::symbolic("TeleportService", "invalid places manifest"))?;
        if manifest.format != MANIFEST_FORMAT {
            return Err(ServiceError::symbolic(
                "TeleportService",
                "invalid places manifest",
            ));
        }
        Ok(manifest)
    }

    /// Looks up a place id.
    pub fn place(&self, place_id: u64) -> Option<&PlaceEntry> {
        self.places.get(&place_id.to_string())
    }
}

/// One optional teleport routing configuration.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TeleportOptions {
    /// Developer-generated private server id.
    pub reserved_server_id: Option<String>,
    /// VIP server id.
    pub vip_server_id: Option<String>,
    /// Access code from `ReserveServerAsync`.
    pub reserved_server_access_code: Option<String>,
    /// Whether to reserve a new server.
    pub should_reserve_server: bool,
    /// An existing server instance.
    pub server_instance_id: Option<String>,
    /// A spawn name.
    pub spawn_name: Option<String>,
    /// Arrival payload.
    pub teleport_data: Option<Value>,
    /// A host object reference for the loading screen.
    pub custom_loading_screen: Option<String>,
    /// Accepted and ignored.
    pub force_public_server: bool,
}

impl TeleportOptions {
    /// The number of mutually exclusive routing fields that are set.
    pub fn routing_fields(&self) -> usize {
        usize::from(self.reserved_server_id.is_some())
            + usize::from(self.vip_server_id.is_some())
            + usize::from(self.reserved_server_access_code.is_some())
            + usize::from(self.should_reserve_server)
            + usize::from(self.server_instance_id.is_some())
    }
}

/// One teleport request.
#[derive(Debug, Clone, PartialEq)]
pub struct TeleportRequest {
    /// Destination place.
    pub place_id: u64,
    /// Player user ids in the requested order.
    pub players: Vec<u64>,
    /// Routing and arrival options.
    pub options: TeleportOptions,
}

/// The result object returned by `TeleportAsync` for a reserved or private
/// destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeleportAsyncResult {
    /// Reserved access code, or an empty string.
    pub reserved_server_access_code: String,
    /// Private server id.
    pub private_server_id: String,
}

/// What the initiating call returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TeleportStart {
    /// No result object.
    None,
    /// A reserved/private server result.
    Reserved(TeleportAsyncResult),
    /// A party id from `TeleportPartyAsync`.
    Party(String),
}

/// The asynchronous `TeleportResult` values used by the local engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TeleportResult {
    /// Generic failure.
    Failure,
    /// Destination place is not in the manifest.
    GameNotFound,
    /// Destination server is full.
    GameFull,
    /// Unknown private server code.
    Unauthorized,
    /// Rate exceeded.
    Flooded,
    /// The player already has a queued teleport.
    IsTeleporting,
}

impl TeleportResult {
    /// The reflected enum value.
    pub fn value(self) -> i32 {
        match self {
            Self::Failure => 1,
            Self::GameNotFound => 2,
            Self::GameFull => 4,
            Self::Unauthorized => 5,
            Self::Flooded => 6,
            Self::IsTeleporting => 7,
        }
    }
}

/// The per-player `TeleportInProgress` information.
#[derive(Debug, Clone, PartialEq)]
pub struct TeleportInfo {
    /// Destination place.
    pub place_id: u64,
    /// Spawn name, if one was requested or the destination has spawns.
    pub spawn_name: Option<String>,
    /// Decoded teleport data.
    pub teleport_data: Option<Value>,
    /// Reserved server id.
    pub reserved_server_id: Option<String>,
    /// VIP server id.
    pub vip_server_id: Option<String>,
    /// Existing server instance id.
    pub server_instance_id: Option<String>,
    /// The pending handoff file's guid.
    pub pending_guid: String,
}

/// One asynchronous teleport event for the host.
#[derive(Debug, Clone, PartialEq)]
pub enum TeleportEvent {
    /// A queued teleport failed before players were removed.
    InitFailed {
        /// Player user id.
        player: u64,
        /// Failure category.
        result: TeleportResult,
        /// Human-readable diagnostic.
        message: String,
        /// Destination place.
        place_id: u64,
        /// The original options, if any.
        options: Option<TeleportOptions>,
    },
    /// A queued teleport is removing the player.
    InProgress {
        /// Player user id.
        player: u64,
        /// Arrival information.
        info: TeleportInfo,
    },
}

/// A reserved server pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReservedServer {
    /// `reserved-` plus 32 lowercase hex characters.
    pub access_code: String,
    /// A version-4 UUID without braces.
    pub private_server_id: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct ReservedFile {
    format: u32,
    code: String,
    place_id: u64,
    private_server_id: String,
    created_ms: i64,
}

/// One live server registry entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerEntry {
    /// `DataModel.JobId` or the host GUID.
    pub job_id: String,
    /// Place id.
    pub place_id: u64,
    /// Universe id.
    pub universe_id: u64,
    /// Player user ids.
    #[serde(default)]
    pub players: Vec<u64>,
    /// Server start time.
    pub started_ms: i64,
    /// Last heartbeat time.
    pub heartbeat_ms: i64,
}

#[derive(Debug, Serialize, Deserialize, Default)]
struct ServersFile {
    format: u32,
    #[serde(default)]
    servers: Vec<ServerEntry>,
}

/// A server found by `GetPlayerPlaceInstanceAsync`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaceInstance {
    /// Whether the player is in the calling server.
    pub same_server: bool,
    /// Place id.
    pub place_id: u64,
    /// Server job id.
    pub job_id: String,
}

/// The pending handoff left for a destination process.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PendingTeleport {
    /// Format version.
    pub format: u32,
    /// Handoff guid.
    pub guid: String,
    /// Destination place.
    pub place_id: u64,
    /// Destination universe.
    pub universe_id: u64,
    /// Spawn name.
    #[serde(default)]
    pub spawn_name: Option<String>,
    /// Reserved access code.
    #[serde(default)]
    pub reserved_server_access_code: Option<String>,
    /// Private server id.
    #[serde(default)]
    pub private_server_id: Option<String>,
    /// VIP server id.
    #[serde(default)]
    pub vip_server_id: Option<String>,
    /// Server instance id.
    #[serde(default)]
    pub server_instance_id: Option<String>,
    /// Canonical JSON of the teleport data.
    #[serde(default)]
    pub data_json: Option<String>,
    /// Source place.
    pub source_place_id: u64,
    /// Source job id.
    pub source_job_id: String,
    /// Players in transfer order.
    pub players: Vec<u64>,
    /// Custom loading screen reference.
    #[serde(default)]
    pub custom_loading_screen: Option<String>,
}

impl PendingTeleport {
    /// Decodes the carried teleport data.
    pub fn data(&self) -> Result<Option<Value>, ServiceError> {
        match &self.data_json {
            Some(text) => json::decode(text.as_bytes())
                .map(Some)
                .map_err(|_| ServiceError::symbolic("TeleportService", "invalid pending teleport")),
            None => Ok(None),
        }
    }
}

#[derive(Debug, Clone)]
struct QueuedTeleport {
    request: TeleportRequest,
    data_json: Option<String>,
    failure: Option<(TeleportResult, &'static str)>,
}

/// The local TeleportService.
#[derive(Debug)]
pub struct TeleportService {
    root: DataRoot,
    policy: TeleportPolicy,
    manifest: Option<PlacesManifest>,
    rng: DeterministicRng,
    source_job_id: String,
    queued: Vec<QueuedTeleport>,
    recent: VecDeque<i64>,
    settings: HashMap<u64, BTreeMap<String, Value>>,
    arrivals: HashMap<u64, (Option<Value>, Option<String>)>,
}

impl TeleportService {
    /// Creates the service with the default seed.
    pub fn new(
        root: impl Into<PathBuf>,
        policy: TeleportPolicy,
        manifest: Option<PlacesManifest>,
    ) -> Self {
        Self::with_seed(root, policy, manifest, DEFAULT_SEED)
    }

    /// Creates the service with an explicit deterministic seed.
    pub fn with_seed(
        root: impl Into<PathBuf>,
        policy: TeleportPolicy,
        manifest: Option<PlacesManifest>,
        seed: u64,
    ) -> Self {
        Self {
            root: DataRoot::new(root),
            policy,
            manifest,
            rng: DeterministicRng::new(seed),
            source_job_id: String::new(),
            queued: Vec::new(),
            recent: VecDeque::new(),
            settings: HashMap::new(),
            arrivals: HashMap::new(),
        }
    }

    /// The data root.
    pub fn root(&self) -> &DataRoot {
        &self.root
    }

    /// The policy.
    pub fn policy(&self) -> TeleportPolicy {
        self.policy
    }

    /// The manifest, if one was supplied.
    pub fn manifest(&self) -> Option<&PlacesManifest> {
        self.manifest.as_ref()
    }

    /// Sets the local `DataModel.JobId` written into pending handoffs.
    pub fn set_source_job_id(&mut self, job_id: impl Into<String>) {
        self.source_job_id = job_id.into();
    }

    fn deny_error() -> ServiceError {
        ServiceError::symbolic(
            "TeleportService",
            "teleports are disabled in the local engine",
        )
    }

    fn check_policy(&self) -> Result<(), ServiceError> {
        if self.policy == TeleportPolicy::Deny {
            Err(Self::deny_error())
        } else {
            Ok(())
        }
    }

    /// Validates a request and queues it.
    pub fn teleport_async(
        &mut self,
        now_ms: i64,
        context: Context,
        mut request: TeleportRequest,
    ) -> Result<TeleportStart, ServiceError> {
        self.check_policy()?;
        if context == Context::Client {
            return Err(ServiceError::symbolic(
                "TeleportAsync",
                "called from Client",
            ));
        }
        self.validate_request(&request)?;
        let data_json = match &request.options.teleport_data {
            Some(value) => Some(json::encode_value_or_null(value).map_err(|_| {
                ServiceError::symbolic("TeleportAsync", "teleport data is not serializable")
            })?),
            None => None,
        };
        if let Some(manifest) = &self.manifest
            && let Some(place) = manifest.place(request.place_id)
            && let Some(spawn) = &request.options.spawn_name
            && !place.spawns.iter().any(|candidate| candidate == spawn)
        {
            return Err(ServiceError::symbolic("TeleportAsync", "invalid spawnName"));
        }
        let mut start = TeleportStart::None;
        if request.options.should_reserve_server {
            let reserved = self.reserve_server_async(now_ms, request.place_id)?;
            request.options.reserved_server_id = Some(reserved.private_server_id.clone());
            request.options.reserved_server_access_code = Some(reserved.access_code.clone());
            start = TeleportStart::Reserved(TeleportAsyncResult {
                reserved_server_access_code: reserved.access_code,
                private_server_id: reserved.private_server_id,
            });
        } else if let Some(id) = request.options.reserved_server_id.clone() {
            start = TeleportStart::Reserved(TeleportAsyncResult {
                reserved_server_access_code: String::new(),
                private_server_id: id,
            });
        } else if let Some(code) = request.options.reserved_server_access_code.clone() {
            if let Some(reserved) = self.lookup_reserved(&code)? {
                request.options.reserved_server_id = Some(reserved.private_server_id.clone());
                start = TeleportStart::Reserved(TeleportAsyncResult {
                    reserved_server_access_code: reserved.access_code,
                    private_server_id: reserved.private_server_id,
                });
            }
        } else if let Some(id) = request.options.vip_server_id.clone() {
            request.options.reserved_server_id = Some(id.clone());
            start = TeleportStart::Reserved(TeleportAsyncResult {
                reserved_server_access_code: String::new(),
                private_server_id: id,
            });
        }
        let already_queued = self.queued.iter().any(|queued| {
            queued
                .request
                .players
                .iter()
                .any(|player| request.players.contains(player))
        });
        self.recent
            .retain(|time| now_ms.saturating_sub(*time) < FLOOD_WINDOW_MS);
        let flooded = self.recent.len() >= FLOOD_LIMIT;
        self.recent.push_back(now_ms);
        let failure = if already_queued {
            Some((
                TeleportResult::IsTeleporting,
                "player is already teleporting",
            ))
        } else if flooded {
            Some((TeleportResult::Flooded, "teleport request rate exceeded"))
        } else {
            None
        };
        self.queued.push(QueuedTeleport {
            request,
            data_json,
            failure,
        });
        Ok(start)
    }

    fn validate_request(&self, request: &TeleportRequest) -> Result<(), ServiceError> {
        if request.players.is_empty() {
            return Err(ServiceError::symbolic(
                "TeleportAsync",
                "players must be a non-empty array of Player instances",
            ));
        }
        if request.players.len() > MAX_TELEPORT_PLAYERS {
            return Err(ServiceError::symbolic(
                "TeleportAsync",
                "no more than 50 players can be teleported at once.",
            ));
        }
        let mut unique = HashSet::new();
        if !request.players.iter().all(|player| unique.insert(*player)) {
            return Err(ServiceError::symbolic(
                "TeleportAsync",
                "players must be a non-empty array of Player instances",
            ));
        }
        if request.options.routing_fields() > 1 {
            return Err(ServiceError::symbolic(
                "TeleportAsync",
                "incompatible teleport options",
            ));
        }
        Ok(())
    }

    /// Runs the after-PostSimulation handoff queue.
    pub fn tick_after_simulation(&mut self, now_ms: i64) -> Vec<TeleportEvent> {
        let queued = std::mem::take(&mut self.queued);
        let manifest = self.manifest.clone();
        let mut events = Vec::new();
        for queued in queued {
            let players = queued.request.players.clone();
            if let Some((result, message)) = queued.failure {
                for player in players {
                    events.push(TeleportEvent::InitFailed {
                        player,
                        result,
                        message: message.to_owned(),
                        place_id: queued.request.place_id,
                        options: event_options(&queued.request.options),
                    });
                }
                continue;
            }
            let Some(manifest) = &manifest else {
                for player in players {
                    events.push(TeleportEvent::InitFailed {
                        player,
                        result: TeleportResult::GameNotFound,
                        message: "destination place is not available locally".to_owned(),
                        place_id: queued.request.place_id,
                        options: event_options(&queued.request.options),
                    });
                }
                continue;
            };
            let Some(place) = manifest.place(queued.request.place_id) else {
                for player in players {
                    events.push(TeleportEvent::InitFailed {
                        player,
                        result: TeleportResult::GameNotFound,
                        message: "destination place is not available locally".to_owned(),
                        place_id: queued.request.place_id,
                        options: event_options(&queued.request.options),
                    });
                }
                continue;
            };
            if let Some(code) = &queued.request.options.reserved_server_access_code {
                match self.lookup_reserved(code) {
                    Ok(Some(_)) => {}
                    Ok(None) => {
                        for player in players {
                            events.push(TeleportEvent::InitFailed {
                                player,
                                result: TeleportResult::Unauthorized,
                                message: "invalid private server code".to_owned(),
                                place_id: queued.request.place_id,
                                options: event_options(&queued.request.options),
                            });
                        }
                        continue;
                    }
                    Err(_) => {
                        for player in players {
                            events.push(TeleportEvent::InitFailed {
                                player,
                                result: TeleportResult::Unauthorized,
                                message: "invalid private server code".to_owned(),
                                place_id: queued.request.place_id,
                                options: event_options(&queued.request.options),
                            });
                        }
                        continue;
                    }
                }
            }
            if let Some(vip) = &queued.request.options.vip_server_id {
                let known = self.private_server_exists(vip).unwrap_or(false);
                if !known {
                    for player in players {
                        events.push(TeleportEvent::InitFailed {
                            player,
                            result: TeleportResult::Unauthorized,
                            message: "invalid private server code".to_owned(),
                            place_id: queued.request.place_id,
                            options: event_options(&queued.request.options),
                        });
                    }
                    continue;
                }
            }
            if let Some(instance) = &queued.request.options.server_instance_id {
                let known = self.server_exists(now_ms, instance).unwrap_or(false);
                if !known {
                    for player in players {
                        events.push(TeleportEvent::InitFailed {
                            player,
                            result: TeleportResult::GameNotFound,
                            message: "destination place is not available locally".to_owned(),
                            place_id: queued.request.place_id,
                            options: event_options(&queued.request.options),
                        });
                    }
                    continue;
                }
            }
            let spawn_name = queued
                .request
                .options
                .spawn_name
                .clone()
                .or_else(|| place.spawns.first().cloned());
            let guid = format!(
                "{:032x}",
                self.rng.next_u64() as u128 | ((self.rng.next_u64() as u128) << 64)
            );
            let pending = PendingTeleport {
                format: TELEPORT_FORMAT,
                guid: guid.clone(),
                place_id: queued.request.place_id,
                universe_id: manifest.universe_id,
                spawn_name: spawn_name.clone(),
                reserved_server_access_code: queued
                    .request
                    .options
                    .reserved_server_access_code
                    .clone(),
                private_server_id: queued.request.options.reserved_server_id.clone(),
                vip_server_id: queued.request.options.vip_server_id.clone(),
                server_instance_id: queued.request.options.server_instance_id.clone(),
                data_json: queued.data_json.clone(),
                source_place_id: manifest.start_place_id,
                source_job_id: self.source_job_id.clone(),
                players: players.clone(),
                custom_loading_screen: queued.request.options.custom_loading_screen.clone(),
            };
            if let Err(error) = self.write_pending(now_ms, &pending) {
                for player in players {
                    events.push(TeleportEvent::InitFailed {
                        player,
                        result: TeleportResult::Failure,
                        message: error.message().to_owned(),
                        place_id: queued.request.place_id,
                        options: event_options(&queued.request.options),
                    });
                }
                continue;
            }
            let info = TeleportInfo {
                place_id: queued.request.place_id,
                spawn_name,
                teleport_data: queued
                    .data_json
                    .as_ref()
                    .and_then(|text| json::decode(text.as_bytes()).ok()),
                reserved_server_id: queued.request.options.reserved_server_id.clone(),
                vip_server_id: queued.request.options.vip_server_id.clone(),
                server_instance_id: queued.request.options.server_instance_id.clone(),
                pending_guid: guid,
            };
            for player in players {
                events.push(TeleportEvent::InProgress {
                    player,
                    info: info.clone(),
                });
            }
        }
        events
    }

    /// `TeleportCancel`: clears queued requests that include any listed
    /// player. Players already removed by a started teleport are unaffected
    /// because they no longer have a queued request.
    pub fn teleport_cancel(&mut self, players: &[u64]) -> usize {
        let before = self.queued.len();
        self.queued.retain(|queued| {
            !queued
                .request
                .players
                .iter()
                .any(|player| players.contains(player))
        });
        before - self.queued.len()
    }

    /// `TeleportPartyAsync`.
    pub fn teleport_party_async(
        &mut self,
        now_ms: i64,
        context: Context,
        request: TeleportRequest,
    ) -> Result<String, ServiceError> {
        self.check_policy()?;
        let party = format!("party-{}", self.rng.hex(16));
        self.teleport_async(now_ms, context, request)?;
        Ok(party)
    }

    /// `ReserveServerAsync`.
    pub fn reserve_server_async(
        &mut self,
        now_ms: i64,
        place_id: u64,
    ) -> Result<ReservedServer, ServiceError> {
        self.check_policy()?;
        let access_code = format!("reserved-{}", self.rng.hex(32));
        let mut bytes = [0u8; 16];
        for chunk in bytes.chunks_mut(8) {
            let word = self.rng.next_u64().to_le_bytes();
            chunk.copy_from_slice(&word[..chunk.len()]);
        }
        let private_server_id = uuid_from_bytes(bytes);
        let file = ReservedFile {
            format: TELEPORT_FORMAT,
            code: access_code.clone(),
            place_id,
            private_server_id: private_server_id.clone(),
            created_ms: now_ms,
        };
        let relative = reserved_relative(&access_code);
        let bytes = serde_json::to_vec(&file).map_err(|_| ServiceError::internal())?;
        write_atomic(&self.root.join(relative), &bytes)
            .map_err(|error| ServiceError::symbolic("InternalServerError", error.to_string()))?;
        Ok(ReservedServer {
            access_code,
            private_server_id,
        })
    }

    fn lookup_reserved(&self, code: &str) -> Result<Option<ReservedServer>, ServiceError> {
        let Some(file) = self
            .root
            .read_json::<ReservedFile>(reserved_relative(code))?
        else {
            return Ok(None);
        };
        if file.format != TELEPORT_FORMAT {
            return Err(ServiceError::symbolic(
                "InternalServerError",
                "the local service backend is corrupted",
            ));
        }
        Ok(Some(ReservedServer {
            access_code: file.code,
            private_server_id: file.private_server_id,
        }))
    }

    fn private_server_exists(&self, id: &str) -> Result<bool, ServiceError> {
        let names = self
            .root
            .list_names("teleport/reserved")
            .map_err(|error| ServiceError::symbolic("InternalServerError", error.to_string()))?;
        for name in names {
            if name.ends_with(".lock") || name.ends_with(".tmp") || !name.ends_with(".json") {
                continue;
            }
            if let Some(file) = self
                .root
                .read_json::<ReservedFile>(format!("teleport/reserved/{name}"))?
                && file.private_server_id == id
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn write_pending(&self, now_ms: i64, pending: &PendingTeleport) -> Result<(), ServiceError> {
        let _ = now_ms;
        let relative = pending_relative(&pending.guid);
        let bytes = serde_json::to_vec(pending).map_err(|_| ServiceError::internal())?;
        write_atomic(&self.root.join(relative), &bytes)
            .map_err(|error| ServiceError::symbolic("InternalServerError", error.to_string()))
    }

    /// Reads and deletes a pending handoff.
    pub fn consume_pending(&self, guid: &str) -> Result<Option<PendingTeleport>, ServiceError> {
        let relative = pending_relative(guid);
        let pending = self.root.read_json::<PendingTeleport>(&relative)?;
        if let Some(pending) = &pending
            && pending.format != TELEPORT_FORMAT
        {
            return Err(ServiceError::symbolic(
                "InternalServerError",
                "the local service backend is corrupted",
            ));
        }
        if pending.is_some() {
            let _ = std::fs::remove_file(self.root.join(&relative));
        }
        Ok(pending)
    }

    /// Records arrival data for a local player.
    pub fn set_arrival(&mut self, player: u64, data: Option<Value>, gui: Option<String>) {
        self.arrivals.insert(player, (data, gui));
    }

    /// `GetLocalPlayerTeleportData`.
    pub fn local_player_teleport_data(&self, player: u64) -> Option<Value> {
        self.arrivals
            .get(&player)
            .and_then(|(data, _)| data.clone())
    }

    /// `GetArrivingTeleportGui`.
    pub fn arriving_teleport_gui(&self, player: u64) -> Option<String> {
        self.arrivals.get(&player).and_then(|(_, gui)| gui.clone())
    }

    /// `SetTeleportSetting`. Client-only.
    pub fn set_teleport_setting(
        &mut self,
        context: Context,
        player: u64,
        key: &str,
        value: Value,
    ) -> Result<(), ServiceError> {
        self.require_client(context)?;
        self.settings
            .entry(player)
            .or_default()
            .insert(key.to_owned(), value);
        Ok(())
    }

    /// `GetTeleportSetting`. Client-only.
    pub fn get_teleport_setting(
        &self,
        context: Context,
        player: u64,
        key: &str,
    ) -> Result<Option<Value>, ServiceError> {
        self.require_client(context)?;
        Ok(self
            .settings
            .get(&player)
            .and_then(|settings| settings.get(key))
            .cloned())
    }

    fn require_client(&self, context: Context) -> Result<(), ServiceError> {
        if context == Context::Client {
            Ok(())
        } else {
            Err(ServiceError::symbolic(
                "TeleportService",
                "teleport settings are client-only.",
            ))
        }
    }

    /// `GetPlayerPlaceInstanceAsync`.
    pub fn get_player_place_instance(
        &self,
        now_ms: i64,
        user_id: u64,
        current_job_id: &str,
    ) -> Result<PlaceInstance, ServiceError> {
        self.check_policy()?;
        let file = self
            .root
            .read_json::<ServersFile>("teleport/servers.json")?
            .unwrap_or_default();
        if file.format != TELEPORT_FORMAT && !file.servers.is_empty() {
            return Err(ServiceError::symbolic(
                "InternalServerError",
                "the local service backend is corrupted",
            ));
        }
        for server in file.servers {
            if now_ms.saturating_sub(server.heartbeat_ms) > SERVER_LIVE_MS {
                continue;
            }
            if server.players.contains(&user_id) {
                return Ok(PlaceInstance {
                    same_server: server.job_id == current_job_id,
                    place_id: server.place_id,
                    job_id: server.job_id,
                });
            }
        }
        Err(ServiceError::symbolic(
            "GetPlayerPlaceInstanceAsync",
            "player is not in a local server",
        ))
    }

    /// Inserts or replaces a live server registry entry.
    pub fn update_server(&self, server: ServerEntry) -> Result<(), ServiceError> {
        let path = self.root.join("teleport/servers.json");
        let lock_target = self.root.join("teleport/servers");
        self.root.with_lock(&lock_target, || {
            let mut file = match self
                .root
                .read_json::<ServersFile>("teleport/servers.json")?
            {
                Some(file) if file.format == TELEPORT_FORMAT => file,
                Some(_) => {
                    return Err(ServiceError::symbolic(
                        "InternalServerError",
                        "the local service backend is corrupted",
                    ));
                }
                None => ServersFile {
                    format: TELEPORT_FORMAT,
                    servers: Vec::new(),
                },
            };
            file.servers.retain(|entry| entry.job_id != server.job_id);
            file.servers.push(server);
            let bytes = serde_json::to_vec(&file).map_err(|_| ServiceError::internal())?;
            write_atomic(&path, &bytes)
                .map_err(|error| ServiceError::symbolic("InternalServerError", error.to_string()))
        })
    }

    /// Removes a server's registry entry.
    pub fn remove_server(&self, job_id: &str) -> Result<(), ServiceError> {
        let path = self.root.join("teleport/servers.json");
        let lock_target = self.root.join("teleport/servers");
        self.root.with_lock(&lock_target, || {
            let Some(mut file) = self
                .root
                .read_json::<ServersFile>("teleport/servers.json")?
            else {
                return Ok(());
            };
            let before = file.servers.len();
            file.servers.retain(|entry| entry.job_id != job_id);
            if file.servers.len() == before {
                return Ok(());
            }
            let bytes = serde_json::to_vec(&file).map_err(|_| ServiceError::internal())?;
            write_atomic(&path, &bytes)
                .map_err(|error| ServiceError::symbolic("InternalServerError", error.to_string()))
        })
    }

    fn server_exists(&self, now_ms: i64, job_id: &str) -> Result<bool, ServiceError> {
        let file = self
            .root
            .read_json::<ServersFile>("teleport/servers.json")?
            .unwrap_or_default();
        Ok(file.servers.iter().any(|server| {
            server.job_id == job_id && now_ms.saturating_sub(server.heartbeat_ms) <= SERVER_LIVE_MS
        }))
    }

    /// The pending handoff file path for a guid.
    pub fn pending_path(&self, guid: &str) -> PathBuf {
        self.root.join(pending_relative(guid))
    }
}

fn event_options(options: &TeleportOptions) -> Option<TeleportOptions> {
    if *options == TeleportOptions::default() {
        None
    } else {
        Some(options.clone())
    }
}

fn reserved_relative(code: &str) -> String {
    format!("teleport/reserved/{}.json", percent_encode(code))
}

fn pending_relative(guid: &str) -> String {
    format!("teleport/pending/{}.json", percent_encode(guid))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::value::{Table, TableKey};

    const T0: i64 = 1_735_689_600_000;
    static NEXT_ROOT: AtomicU64 = AtomicU64::new(1);

    fn temp_root() -> PathBuf {
        let id = NEXT_ROOT.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("rbx-services-teleport-{}-{id}", std::process::id()));
        std::fs::create_dir_all(&path).expect("temp root");
        path
    }

    fn manifest() -> PlacesManifest {
        let mut places = BTreeMap::new();
        places.insert(
            "1".to_owned(),
            PlaceEntry {
                file: "places/start.rbxl".to_owned(),
                spawns: vec!["SpawnLocation".to_owned()],
            },
        );
        places.insert(
            "2".to_owned(),
            PlaceEntry {
                file: "places/lobby.rbxl".to_owned(),
                spawns: vec!["SpawnLocation".to_owned(), "VIP".to_owned()],
            },
        );
        PlacesManifest {
            format: MANIFEST_FORMAT,
            universe_id: 1,
            start_place_id: 1,
            places,
        }
    }

    fn request(place_id: u64, players: Vec<u64>) -> TeleportRequest {
        TeleportRequest {
            place_id,
            players,
            options: TeleportOptions::default(),
        }
    }

    fn data_table() -> Value {
        Value::Table(Table::from_entries([(
            TableKey::str("x"),
            Value::Number(1.0),
        )]))
    }

    #[test]
    fn deny_policy_blocks_initiation_but_not_settings() {
        let root = temp_root();
        let mut service = TeleportService::new(&root, TeleportPolicy::Deny, None);
        assert_eq!(
            service
                .teleport_async(T0, Context::Server, request(2, vec![123]))
                .expect_err("deny")
                .to_string(),
            "TeleportService: teleports are disabled in the local engine"
        );
        assert_eq!(
            service
                .reserve_server_async(T0, 2)
                .expect_err("deny")
                .to_string(),
            "TeleportService: teleports are disabled in the local engine"
        );
        assert_eq!(
            service
                .get_player_place_instance(T0, 123, "job")
                .expect_err("deny")
                .to_string(),
            "TeleportService: teleports are disabled in the local engine"
        );
        service
            .set_teleport_setting(Context::Client, 123, "k", Value::Number(1.0))
            .expect("setting");
        assert_eq!(
            service
                .get_teleport_setting(Context::Client, 123, "k")
                .expect("setting"),
            Some(Value::Number(1.0))
        );
        assert_eq!(
            service
                .get_teleport_setting(Context::Server, 123, "k")
                .expect_err("server")
                .to_string(),
            "TeleportService: teleport settings are client-only."
        );
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn local_policy_preflight_and_pending_handoff() {
        let root = temp_root();
        let mut service = TeleportService::new(&root, TeleportPolicy::Local, Some(manifest()));
        assert_eq!(
            service
                .teleport_async(T0, Context::Client, request(2, vec![123]))
                .expect_err("client")
                .to_string(),
            "TeleportAsync: called from Client"
        );
        assert_eq!(
            service
                .teleport_async(T0, Context::Server, request(2, Vec::new()))
                .expect_err("players")
                .to_string(),
            "TeleportAsync: players must be a non-empty array of Player instances"
        );
        assert_eq!(
            service
                .teleport_async(T0, Context::Server, request(2, (0..51).collect()))
                .expect_err("too many")
                .to_string(),
            "TeleportAsync: no more than 50 players can be teleported at once."
        );
        let options = TeleportOptions {
            reserved_server_id: Some("private".to_owned()),
            vip_server_id: Some("vip".to_owned()),
            ..TeleportOptions::default()
        };
        assert_eq!(
            service
                .teleport_async(
                    T0,
                    Context::Server,
                    TeleportRequest {
                        place_id: 2,
                        players: vec![123],
                        options,
                    }
                )
                .expect_err("routing")
                .to_string(),
            "TeleportAsync: incompatible teleport options"
        );

        // Unknown places fail asynchronously, not in preflight.
        assert_eq!(
            service
                .teleport_async(T0, Context::Server, request(999, vec![123]))
                .expect("queued"),
            TeleportStart::None
        );
        let events = service.tick_after_simulation(T0 + 100);
        assert_eq!(events.len(), 1);
        match &events[0] {
            TeleportEvent::InitFailed {
                player,
                result,
                message,
                place_id,
                ..
            } => {
                assert_eq!(*player, 123);
                assert_eq!(*result, TeleportResult::GameNotFound);
                assert_eq!(*place_id, 999);
                assert_eq!(message, "destination place is not available locally");
            }
            other => panic!("unexpected event {other:?}"),
        }

        // A successful handoff carries the serialised teleport data.
        let options = TeleportOptions {
            teleport_data: Some(data_table()),
            spawn_name: Some("VIP".to_owned()),
            ..TeleportOptions::default()
        };
        service
            .teleport_async(
                T0 + 200,
                Context::Server,
                TeleportRequest {
                    place_id: 2,
                    players: vec![123],
                    options,
                },
            )
            .expect("queue");
        let events = service.tick_after_simulation(T0 + 300);
        assert_eq!(events.len(), 1);
        let TeleportEvent::InProgress { player, info } = &events[0] else {
            panic!("expected in progress");
        };
        assert_eq!(*player, 123);
        assert_eq!(info.place_id, 2);
        assert_eq!(info.spawn_name.as_deref(), Some("VIP"));
        assert_eq!(
            info.teleport_data
                .as_ref()
                .and_then(Value::as_table)
                .and_then(|t| t.get_str("x")),
            Some(&Value::Number(1.0))
        );
        assert!(service.pending_path(&info.pending_guid).exists());
        let pending = service
            .consume_pending(&info.pending_guid)
            .expect("pending")
            .expect("exists");
        assert_eq!(pending.players, vec![123]);
        assert_eq!(
            pending.data().expect("data").and_then(|value| value
                .as_table()
                .and_then(|table| table.get_str("x").cloned())),
            Some(Value::Number(1.0))
        );
        assert!(!service.pending_path(&info.pending_guid).exists());
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn reserved_servers_and_instances() {
        let root = temp_root();
        let mut service = TeleportService::new(&root, TeleportPolicy::Local, Some(manifest()));
        let reserved = service.reserve_server_async(T0, 2).expect("reserve");
        assert!(reserved.access_code.starts_with("reserved-"));
        assert_eq!(reserved.access_code.len(), 41);
        assert_eq!(reserved.private_server_id.len(), 36);

        let options = TeleportOptions {
            reserved_server_id: Some(reserved.private_server_id.clone()),
            ..TeleportOptions::default()
        };
        let start = service
            .teleport_async(
                T0,
                Context::Server,
                TeleportRequest {
                    place_id: 2,
                    players: vec![123],
                    options: options.clone(),
                },
            )
            .expect("teleport");
        assert_eq!(
            start,
            TeleportStart::Reserved(TeleportAsyncResult {
                reserved_server_access_code: String::new(),
                private_server_id: reserved.private_server_id.clone(),
            })
        );
        let events = service.tick_after_simulation(T0 + 100);
        assert!(matches!(events[0], TeleportEvent::InProgress { .. }));

        let options = TeleportOptions {
            reserved_server_access_code: Some(reserved.access_code.clone()),
            ..TeleportOptions::default()
        };
        let start = service
            .teleport_async(
                T0 + 200,
                Context::Server,
                TeleportRequest {
                    place_id: 2,
                    players: vec![123],
                    options,
                },
            )
            .expect("teleport");
        assert_eq!(
            start,
            TeleportStart::Reserved(TeleportAsyncResult {
                reserved_server_access_code: reserved.access_code.clone(),
                private_server_id: reserved.private_server_id.clone(),
            })
        );
        let _ = service.tick_after_simulation(T0 + 300);

        service
            .update_server(ServerEntry {
                job_id: "job1".to_owned(),
                place_id: 2,
                universe_id: 1,
                players: vec![123],
                started_ms: T0,
                heartbeat_ms: T0,
            })
            .expect("server");
        let instance = service
            .get_player_place_instance(T0 + 100, 123, "job1")
            .expect("instance");
        assert!(instance.same_server);
        assert_eq!(instance.place_id, 2);
        let instance = service
            .get_player_place_instance(T0 + 100, 123, "job2")
            .expect("instance");
        assert!(!instance.same_server);
        assert_eq!(
            service
                .get_player_place_instance(T0 + 100, 999, "job1")
                .expect_err("missing")
                .to_string(),
            "GetPlayerPlaceInstanceAsync: player is not in a local server"
        );
        assert!(
            service
                .get_player_place_instance(T0 + SERVER_LIVE_MS + 1, 123, "job1")
                .is_err()
        );
        assert!(
            service
                .private_server_exists(&reserved.private_server_id)
                .expect("exists")
        );
        service.remove_server("job1").expect("remove");
        assert!(
            service
                .get_player_place_instance(T0 + 100, 123, "job1")
                .is_err()
        );
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn cancel_clears_queued_requests() {
        let root = temp_root();
        let mut service = TeleportService::new(&root, TeleportPolicy::Local, Some(manifest()));
        service
            .teleport_async(T0, Context::Server, request(2, vec![123]))
            .expect("queue");
        assert_eq!(service.teleport_cancel(&[123]), 1);
        assert!(service.tick_after_simulation(T0 + 100).is_empty());
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn flood_and_already_teleporting_failures() {
        let root = temp_root();
        let mut service = TeleportService::new(&root, TeleportPolicy::Local, Some(manifest()));
        for player in 0..10 {
            service
                .teleport_async(T0, Context::Server, request(2, vec![player]))
                .expect("queue");
        }
        service
            .teleport_async(T0, Context::Server, request(2, vec![10]))
            .expect("queue");
        let events = service.tick_after_simulation(T0 + 100);
        let failures: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                TeleportEvent::InitFailed { result, .. } => Some(*result),
                _ => None,
            })
            .collect();
        assert_eq!(failures, vec![TeleportResult::Flooded]);

        let mut service = TeleportService::new(&root, TeleportPolicy::Local, Some(manifest()));
        service
            .teleport_async(T0, Context::Server, request(2, vec![123]))
            .expect("first");
        service
            .teleport_async(T0, Context::Server, request(2, vec![123]))
            .expect("second");
        let events = service.tick_after_simulation(T0 + 100);
        let failures: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                TeleportEvent::InitFailed { result, .. } => Some(*result),
                _ => None,
            })
            .collect();
        assert_eq!(failures, vec![TeleportResult::IsTeleporting]);
        std::fs::remove_dir_all(root).expect("cleanup");
    }
}
