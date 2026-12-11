//! Server data-service wiring: the local backends from `rbx-services` behind
//! the provider traits of `rbx-script`.
//!
//! One [`ServicesHost`] owns the deterministic service clock, the file-backed
//! backends and the provider bridges. `Engine::with_services` installs it on
//! the script context; the frame hooks then advance the clock, service the
//! DataStore queues, deliver messages and resolve marketplace prompts.
//!
//! The host never opens a network connection. A real HTTP transport may be
//! installed only by a host that also set `http_allow`; the default leaves the
//! HTTP service gated.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use rbx_script::{
    DataStoreProvider, HttpProvider, HttpResponseView, KeyInfo, MarketplaceProvider,
    MemoryHashMapUpdate, MemoryQueueRead, MemoryRangeBound, MemorySortKey, MemorySortedEntry,
    MemorySortedUpdate, MemoryStoreProvider, MemoryUpdateDecision, MessageDelivery,
    MessagingProvider, PromptEventKind, ServiceCallResult, ServiceCharge, ServiceError,
    ServiceEvent, ServicePages, ServiceRuntime, ServiceTable, ServiceTicket, ServiceUpdateDecision,
    ServiceUpdateOutcome, ServiceValue, TeleportAsyncOutcome, TeleportProvider,
};
use rbx_services::datastore::Pages;
use rbx_services::datastore::budget::QueueTicket;
use rbx_services::datastore::file::{MetadataValue, validate_metadata, validate_user_ids};
use rbx_services::datastore::{
    Charge, DataStore, DataStoreGetOptions, DataStoreService, DataStoreSetOptions,
    KeyInfo as BackendKeyInfo, OrderedDataStore, UpdateDecision, UpdateOutcome, UpdateOutput,
};
use rbx_services::http::{Context, HeaderValue, HttpHeader, HttpTransport};
use rbx_services::marketplace::{
    InfoType, MarketplaceCatalog, MarketplaceEvent, MarketplacePolicy, MarketplaceService,
};
use rbx_services::memorystore::{
    HashMapUpdate, MemoryStoreHashMap, MemoryStoreQueue, MemoryStoreService, MemoryStoreSortedMap,
    MemoryUpdateDecision as BackendMemoryDecision, QueueRead, RangeBound, SortDirection, SortKey,
    SortedMapUpdate,
};
use rbx_services::messaging::{MessagingService, SubscriptionId};
use rbx_services::teleport::{
    PlacesManifest, TeleportEvent, TeleportOptions, TeleportPolicy, TeleportRequest,
    TeleportService, TeleportStart,
};
use rbx_services::value::{Table as BackendTable, TableKey, Value as BackendValue};
use rbx_services::{BudgetPolicy, ServiceError as BackendError};

/// Counts hosts created in this process so two engines sharing one data root
/// receive different messaging server identities.
static HOST_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Host configuration for the local service backends.
#[derive(Debug, Clone)]
pub struct ServicesConfig {
    /// Root of all persistent service state.
    pub data_dir: PathBuf,
    /// Deterministic test mode: fixed clock default and seeded randomness.
    pub test_mode: bool,
    /// Deterministic RNG seed.
    pub seed: u64,
    /// Service-time origin; defaults to the test epoch or the system clock.
    pub clock_epoch_ms: Option<i64>,
    /// Request-budget policy.
    pub budget_policy: BudgetPolicy,
    /// Whether memory-store request and memory quotas are enforced.
    pub memorystore_quota: bool,
    /// Whether the host permits real sockets.
    pub http_allow: bool,
    /// Initial `HttpService.HttpEnabled`.
    pub http_enabled: bool,
    /// Teleport offline policy.
    pub teleport_policy: TeleportPolicy,
    /// Marketplace offline policy.
    pub marketplace_policy: MarketplacePolicy,
    /// Local place catalogue for teleports.
    pub places_manifest: Option<PathBuf>,
    /// Local product catalogue.
    pub marketplace_catalog: Option<PathBuf>,
    /// `BindToClose` wait budget in seconds.
    pub shutdown_timeout_secs: f64,
    /// Local universe place id used in receipt records.
    pub place_id: u64,
}

impl Default for ServicesConfig {
    fn default() -> Self {
        Self {
            data_dir: PathBuf::from("./rbx-data"),
            test_mode: false,
            seed: 0x7275_7374_626c_6f78,
            clock_epoch_ms: None,
            budget_policy: BudgetPolicy::Enforce,
            memorystore_quota: false,
            http_allow: false,
            http_enabled: false,
            teleport_policy: TeleportPolicy::Deny,
            marketplace_policy: MarketplacePolicy::Deny,
            places_manifest: None,
            marketplace_catalog: None,
            shutdown_timeout_secs: 30.0,
            place_id: 1,
        }
    }
}

impl ServicesConfig {
    /// Loads the optional manifests and creates the backends.
    pub fn build(&self) -> Result<ServicesHost, BackendError> {
        ServicesHost::new(self.clone())
    }
}

/// The provider core shared by every bridge.
/// A standard-store cache identity.
type StoreKey = (String, String, bool);
/// One standard-store handle.
type StoreHandle = Rc<RefCell<DataStore>>;

struct Core {
    config: ServicesConfig,
    clock: RefCell<rbx_services::clock::ServiceClock>,
    datastore: DataStoreService,
    stores: RefCell<BTreeMap<StoreKey, StoreHandle>>,
    ordered: RefCell<BTreeMap<(String, String), OrderedDataStore>>,
    memory: MemoryStoreService,
    queues: RefCell<BTreeMap<(String, i64), MemoryStoreQueue>>,
    sorted: RefCell<BTreeMap<String, MemoryStoreSortedMap>>,
    hash_maps: RefCell<BTreeMap<String, MemoryStoreHashMap>>,
    messaging: MessagingService,
    http: RefCell<rbx_services::http::HttpService>,
    teleport: RefCell<TeleportService>,
    marketplace: RefCell<MarketplaceService>,
    message_subscriptions: RefCell<BTreeMap<u64, SubscriptionId>>,
    server_id: String,
}

/// The installed local service backends.
#[derive(Clone)]
pub struct ServicesHost {
    core: Rc<Core>,
    runtime: Rc<RuntimeBridge>,
}

struct RuntimeBridge {
    core: Rc<Core>,
}

/// The DataStore bridge exposed to the script host.
struct DatastoreBridge {
    core: Rc<Core>,
}

/// The MemoryStore bridge.
struct MemoryBridge {
    core: Rc<Core>,
}

/// The Messaging bridge.
struct MessagingBridge {
    core: Rc<Core>,
}

/// The HTTP bridge.
struct HttpBridge {
    core: Rc<Core>,
}

/// The Teleport bridge.
struct TeleportBridge {
    core: Rc<Core>,
}

/// The Marketplace bridge.
struct MarketplaceBridge {
    core: Rc<Core>,
}

impl std::fmt::Debug for ServicesHost {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ServicesHost")
            .field("data_dir", &self.core.config.data_dir)
            .field("server_id", &self.core.server_id)
            .finish_non_exhaustive()
    }
}

impl ServicesHost {
    /// Builds every backend from the configuration.
    pub fn new(config: ServicesConfig) -> Result<Self, BackendError> {
        let epoch = config.clock_epoch_ms.unwrap_or_else(|| {
            if config.test_mode {
                rbx_services::clock::TEST_EPOCH_MS
            } else {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|duration| duration.as_millis() as i64)
                    .unwrap_or(rbx_services::clock::TEST_EPOCH_MS)
            }
        });
        let clock = rbx_services::clock::ServiceClock::new(epoch);
        let now = clock.now_ms();
        let data_dir = config.data_dir.clone();
        let datastore =
            DataStoreService::with_config(data_dir.clone(), now, config.budget_policy, 0);
        let memory = MemoryStoreService::new(data_dir.clone());
        let sequence = HOST_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let server_id = server_id(config.seed, sequence, config.test_mode);
        let messaging = MessagingService::new(data_dir.clone(), server_id.clone(), now);
        let mut http = rbx_services::http::HttpService::with_seed(
            config.http_enabled,
            config.http_allow,
            config.seed,
            now,
        );
        // A real transport is installed only behind the explicit host flag.
        // Tests replace it with a fake; nothing reads a socket otherwise.
        if config.http_allow {
            http.set_transport(Some(Box::new(RealHttpTransport)));
        } else {
            http.set_transport(None);
        }
        let manifest = match &config.places_manifest {
            Some(path) => Some(PlacesManifest::load(path)?),
            None => None,
        };
        let teleport = TeleportService::with_seed(
            data_dir.clone(),
            config.teleport_policy,
            manifest,
            config.seed,
        );
        let catalog = match &config.marketplace_catalog {
            Some(path) => Some(MarketplaceCatalog::load(path)?),
            None => None,
        };
        let marketplace = MarketplaceService::new(data_dir, config.marketplace_policy, catalog);
        let core = Rc::new(Core {
            config,
            clock: RefCell::new(clock),
            datastore,
            stores: RefCell::new(BTreeMap::new()),
            ordered: RefCell::new(BTreeMap::new()),
            memory,
            queues: RefCell::new(BTreeMap::new()),
            sorted: RefCell::new(BTreeMap::new()),
            hash_maps: RefCell::new(BTreeMap::new()),
            messaging,
            http: RefCell::new(http),
            teleport: RefCell::new(teleport),
            marketplace: RefCell::new(marketplace),
            message_subscriptions: RefCell::new(BTreeMap::new()),
            server_id,
        });
        Ok(Self {
            runtime: Rc::new(RuntimeBridge {
                core: Rc::clone(&core),
            }),
            core,
        })
    }

    /// The data root.
    pub fn data_dir(&self) -> &PathBuf {
        &self.core.config.data_dir
    }

    /// The configuration snapshot.
    pub fn config(&self) -> &ServicesConfig {
        &self.core.config
    }

    /// Installs a fake or real HTTP transport.
    pub fn set_http_transport(&self, transport: Option<Box<dyn HttpTransport>>) {
        self.core.http.borrow_mut().set_transport(transport);
    }

    /// Host-only `HttpEnabled` write.
    pub fn set_http_enabled(&self, enabled: bool) {
        self.core.http.borrow_mut().set_http_enabled(enabled);
    }

    /// The script-visible `HttpEnabled` value.
    pub fn http_enabled(&self) -> bool {
        self.core.http.borrow().http_enabled()
    }

    /// Test hook: force compare-and-set conflicts for a DataStore key.
    pub fn force_datastore_conflicts(&self, key: &str, count: u32) {
        self.core.datastore.force_datastore_conflicts(key, count);
    }

    /// Test hook: force compare-and-set conflicts for a memory-store item.
    pub fn force_memorystore_conflicts(&self, structure: &str, key: &str, count: u32) {
        self.core
            .memory
            .force_memorystore_conflicts(structure, key, count);
    }

    /// Changes the player count used by rate formulas.
    pub fn set_player_count(&self, players: u64) {
        let now = self.now_ms();
        self.core.datastore.set_player_count(players, now);
        self.core.messaging.set_player_count(players, now);
    }

    /// The service clock time in milliseconds.
    pub fn now_ms(&self) -> i64 {
        self.core.clock.borrow().now_ms()
    }

    /// The messaging server identity.
    pub fn server_id(&self) -> &str {
        &self.core.server_id
    }

    /// The runtime handle to install on a script context.
    pub fn runtime(&self) -> Rc<dyn ServiceRuntime> {
        self.runtime.clone()
    }
}

/// Deletes rustblox-owned state under a data root.
///
/// The user-supplied marketplace catalogue, places manifest and secrets file
/// are never touched. Unknown files are left alone.
pub fn reset_data_root(root: &std::path::Path) -> std::io::Result<()> {
    for relative in ["datastores", "memorystore", "messaging", "teleport"] {
        let path = root.join(relative);
        match std::fs::remove_dir_all(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    let receipts = root.join("marketplace").join("receipts.json");
    match std::fs::remove_file(&receipts) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    Ok(())
}

fn server_id(seed: u64, sequence: u64, test_mode: bool) -> String {
    let salt = if test_mode {
        0
    } else {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos() as u64)
            .unwrap_or(0)
    };
    let mixed = seed
        .wrapping_mul(0x9e37_79b9_7f4a_7c15)
        .wrapping_add(sequence.wrapping_mul(0xbf58_476d_1ce4_e5b9))
        ^ salt;
    format!("{mixed:016x}")
}

fn service_error(error: BackendError) -> ServiceError {
    ServiceError::new(error.to_string())
}

/// Converts a script-side value into the backend value model.
fn to_backend(value: &ServiceValue) -> BackendValue {
    match value {
        ServiceValue::Null => BackendValue::Null,
        ServiceValue::Bool(value) => BackendValue::Bool(*value),
        ServiceValue::Number(value) => BackendValue::Number(*value),
        ServiceValue::String(bytes) => BackendValue::String(bytes.clone()),
        ServiceValue::Buffer(bytes) => BackendValue::Buffer(bytes.clone()),
        ServiceValue::Table(table) => BackendValue::Table(to_backend_table(table)),
        ServiceValue::Cyclic => BackendValue::Cyclic,
        ServiceValue::Unsupported(kind) => BackendValue::Unsupported(backend_unsupported(*kind)),
    }
}

fn backend_unsupported(kind: rbx_script::ServiceUnsupported) -> rbx_services::UnsupportedType {
    use rbx_script::ServiceUnsupported;
    match kind {
        ServiceUnsupported::Function => rbx_services::UnsupportedType::Function,
        ServiceUnsupported::Thread => rbx_services::UnsupportedType::Thread,
        ServiceUnsupported::Userdata => rbx_services::UnsupportedType::Userdata,
        ServiceUnsupported::Instance => rbx_services::UnsupportedType::Instance,
        ServiceUnsupported::EnumItem => rbx_services::UnsupportedType::EnumItem,
        ServiceUnsupported::Signal => rbx_services::UnsupportedType::Signal,
        ServiceUnsupported::Connection => rbx_services::UnsupportedType::Connection,
        ServiceUnsupported::Secret => rbx_services::UnsupportedType::Secret,
    }
}

fn to_backend_table(table: &ServiceTable) -> BackendTable {
    let mut converted = BackendTable::new();
    for (key, value) in table.entries() {
        let key = match key {
            rbx_script::ServiceKey::Number(number) => TableKey::number(*number),
            rbx_script::ServiceKey::String(bytes) => TableKey::string(bytes.clone()),
            rbx_script::ServiceKey::Unsupported => TableKey::Unsupported,
        };
        converted.insert(key, to_backend(value));
    }
    converted
}

/// Converts a backend value into the script-side value model.
fn from_backend(value: &BackendValue) -> ServiceValue {
    match value {
        BackendValue::Null => ServiceValue::Null,
        BackendValue::Bool(value) => ServiceValue::Bool(*value),
        BackendValue::Number(value) => ServiceValue::Number(*value),
        BackendValue::String(bytes) => ServiceValue::String(bytes.clone()),
        BackendValue::Buffer(bytes) => ServiceValue::Buffer(bytes.clone()),
        BackendValue::Table(table) => ServiceValue::Table(from_backend_table(table)),
        BackendValue::Cyclic => ServiceValue::Cyclic,
        BackendValue::Unsupported(kind) => {
            ServiceValue::Unsupported(from_backend_unsupported(*kind))
        }
    }
}

fn from_backend_unsupported(kind: rbx_services::UnsupportedType) -> rbx_script::ServiceUnsupported {
    use rbx_script::ServiceUnsupported;
    match kind {
        rbx_services::UnsupportedType::Function => ServiceUnsupported::Function,
        rbx_services::UnsupportedType::Thread => ServiceUnsupported::Thread,
        rbx_services::UnsupportedType::Userdata => ServiceUnsupported::Userdata,
        rbx_services::UnsupportedType::Instance => ServiceUnsupported::Instance,
        rbx_services::UnsupportedType::EnumItem => ServiceUnsupported::EnumItem,
        rbx_services::UnsupportedType::Signal => ServiceUnsupported::Signal,
        rbx_services::UnsupportedType::Connection => ServiceUnsupported::Connection,
        rbx_services::UnsupportedType::Secret => ServiceUnsupported::Secret,
    }
}

fn from_backend_table(table: &BackendTable) -> ServiceTable {
    let mut converted = ServiceTable::new();
    for (key, value) in table.entries() {
        let key = match key {
            TableKey::Number(number) => rbx_script::ServiceKey::number(*number),
            TableKey::String(bytes) => rbx_script::ServiceKey::string(bytes.clone()),
            TableKey::Unsupported => rbx_script::ServiceKey::Unsupported,
        };
        converted.insert(key, from_backend(value));
    }
    converted
}

/// Converts user metadata into the backend map, applying the documented
/// validation and error text.
fn metadata_map(table: &ServiceTable) -> Result<BTreeMap<String, MetadataValue>, ServiceError> {
    let mut converted = BTreeMap::new();
    for (key, value) in table.entries() {
        let rbx_script::ServiceKey::String(bytes) = key else {
            return Err(ServiceError::new(
                "513: Attribute metadata format is invalid.",
            ));
        };
        let Ok(key) = std::str::from_utf8(bytes) else {
            return Err(ServiceError::new(
                "513: Attribute metadata format is invalid.",
            ));
        };
        let value = match value {
            ServiceValue::Bool(value) => MetadataValue::Bool(*value),
            ServiceValue::Number(value) if value.is_finite() => MetadataValue::Number(*value),
            ServiceValue::String(bytes) => {
                let Ok(text) = std::str::from_utf8(bytes) else {
                    return Err(ServiceError::new(
                        "513: Attribute metadata format is invalid.",
                    ));
                };
                MetadataValue::String(text.to_owned())
            }
            _ => {
                return Err(ServiceError::new(
                    "513: Attribute metadata format is invalid.",
                ));
            }
        };
        converted.insert(key.to_owned(), value);
    }
    validate_metadata(&converted).map_err(service_error)?;
    Ok(converted)
}

fn metadata_table(metadata: &BTreeMap<String, MetadataValue>) -> ServiceTable {
    let mut table = ServiceTable::new();
    for (key, value) in metadata {
        let value = match value {
            MetadataValue::Bool(value) => ServiceValue::Bool(*value),
            MetadataValue::Number(value) => ServiceValue::Number(*value),
            MetadataValue::String(value) => ServiceValue::str(value),
        };
        table.insert_str(key, value);
    }
    table
}

fn info_from_backend(info: &BackendKeyInfo) -> KeyInfo {
    KeyInfo {
        version: info.version.clone(),
        created_ms: info.created_ms,
        updated_ms: info.updated_ms,
        user_ids: info.user_ids.clone(),
        metadata: metadata_table(&info.metadata),
    }
}

fn backend_charge(charge: ServiceCharge) -> Charge {
    match charge {
        ServiceCharge::Automatic => Charge::Automatic,
        ServiceCharge::Paid => Charge::Paid,
    }
}

fn service_ticket(ticket: QueueTicket) -> ServiceTicket {
    ServiceTicket::new(move || ticket.is_complete())
}

fn data_store_options(metadata: &ServiceTable) -> Result<DataStoreSetOptions, ServiceError> {
    let mut options = DataStoreSetOptions::new();
    options
        .set_metadata(metadata_map(metadata)?)
        .map_err(service_error)?;
    Ok(options)
}

fn pages_to_service<T>(
    mut pages: Pages<T>,
    mut convert: impl FnMut(&T) -> ServiceValue,
) -> ServicePages {
    let mut output = ServicePages::default();
    loop {
        output
            .pages
            .push(pages.current_page().iter().map(&mut convert).collect());
        output.cursors.push(pages.cursor().to_owned());
        if pages.is_finished() {
            break;
        }
        if pages.advance_to_next_page().is_err() {
            break;
        }
    }
    output
}

impl Core {
    fn store(&self, name: &str, scope: &str, all_scopes: bool) -> Option<Rc<RefCell<DataStore>>> {
        self.stores
            .borrow()
            .get(&(name.to_owned(), scope.to_owned(), all_scopes))
            .cloned()
    }

    fn ordered_store(&self, name: &str, scope: &str) -> Option<OrderedDataStore> {
        self.ordered
            .borrow()
            .get(&(name.to_owned(), scope.to_owned()))
            .cloned()
    }

    fn queue(&self, name: &str, visibility_ms: i64) -> Option<MemoryStoreQueue> {
        self.queues
            .borrow()
            .get(&(name.to_owned(), visibility_ms))
            .cloned()
    }

    fn sorted_map(&self, name: &str) -> Option<MemoryStoreSortedMap> {
        self.sorted.borrow().get(name).cloned()
    }

    fn hash_map(&self, name: &str) -> Option<MemoryStoreHashMap> {
        self.hash_maps.borrow().get(name).cloned()
    }
}

impl ServiceRuntime for RuntimeBridge {
    fn now_ms(&self) -> i64 {
        self.core.clock.borrow().now_ms()
    }

    fn set_elapsed_ms(&self, elapsed_ms: i64) {
        {
            let mut clock = self.core.clock.borrow_mut();
            clock.set_simulated_ms(elapsed_ms);
        }
        self.core.datastore.service_queues(self.now_ms());
    }

    fn shutdown_timeout_ms(&self) -> i64 {
        (self.core.config.shutdown_timeout_secs.max(0.0) * 1000.0).round() as i64
    }

    fn data_store(&self) -> Option<Rc<dyn DataStoreProvider>> {
        Some(Rc::new(DatastoreBridge {
            core: Rc::clone(&self.core),
        }))
    }

    fn memory_store(&self) -> Option<Rc<dyn MemoryStoreProvider>> {
        Some(Rc::new(MemoryBridge {
            core: Rc::clone(&self.core),
        }))
    }

    fn messaging(&self) -> Option<Rc<dyn MessagingProvider>> {
        Some(Rc::new(MessagingBridge {
            core: Rc::clone(&self.core),
        }))
    }

    fn http(&self) -> Option<Rc<dyn HttpProvider>> {
        Some(Rc::new(HttpBridge {
            core: Rc::clone(&self.core),
        }))
    }

    fn teleport(&self) -> Option<Rc<dyn TeleportProvider>> {
        Some(Rc::new(TeleportBridge {
            core: Rc::clone(&self.core),
        }))
    }

    fn marketplace(&self) -> Option<Rc<dyn MarketplaceProvider>> {
        Some(Rc::new(MarketplaceBridge {
            core: Rc::clone(&self.core),
        }))
    }
}

/// Converts a host error back into a backend error, preserving its prefix.
fn to_backend_error(error: ServiceError) -> BackendError {
    let text = error.to_string();
    match text.split_once(": ") {
        Some((prefix, message)) => match prefix.parse::<u16>() {
            Ok(code) => BackendError::numeric(code, message),
            Err(_) => BackendError::symbolic(prefix, message),
        },
        // A bare message is an error raised by a Luau transform callback; it
        // must reach the script unchanged rather than gaining a prefix.
        None => BackendError::symbolic("__Callback", text),
    }
}

/// Unwraps a callback error from a DataStore update.
fn update_error(error: BackendError) -> ServiceError {
    if error.symbol() == Some("__Callback") {
        ServiceError::new(error.message())
    } else {
        service_error(error)
    }
}

impl DataStoreProvider for DatastoreBridge {
    fn open_store(&self, name: &str, scope: &str, all_scopes: bool) -> Result<(), ServiceError> {
        let key = (name.to_owned(), scope.to_owned(), all_scopes);
        if self.core.stores.borrow().contains_key(&key) {
            return Ok(());
        }
        let store = self
            .core
            .datastore
            .get_data_store(
                name,
                scope,
                rbx_services::datastore::DataStoreOptions { all_scopes },
            )
            .map_err(service_error)?;
        self.core
            .stores
            .borrow_mut()
            .insert(key, Rc::new(RefCell::new(store)));
        Ok(())
    }

    fn open_ordered_store(&self, name: &str, scope: &str) -> Result<(), ServiceError> {
        let key = (name.to_owned(), scope.to_owned());
        if self.core.ordered.borrow().contains_key(&key) {
            return Ok(());
        }
        let store = self
            .core
            .datastore
            .get_ordered_data_store(name, scope)
            .map_err(service_error)?;
        self.core.ordered.borrow_mut().insert(key, store);
        Ok(())
    }

    fn get(
        &self,
        ordered: bool,
        name: &str,
        scope: &str,
        all_scopes: bool,
        key: &str,
        use_cache: bool,
        charge: ServiceCharge,
        now_ms: i64,
    ) -> Result<ServiceCallResult<Option<(ServiceValue, Option<KeyInfo>)>>, ServiceError> {
        if ordered {
            let store = self
                .core
                .ordered_store(name, scope)
                .ok_or_else(missing_store)?;
            let result = store
                .get_async(now_ms, key, backend_charge(charge))
                .map_err(service_error)?;
            return Ok(match result {
                rbx_services::CallResult::Ready(value) => ServiceCallResult::Ready(
                    value.map(|value| (ServiceValue::Number(value as f64), None)),
                ),
                rbx_services::CallResult::Queued(ticket) => {
                    ServiceCallResult::Queued(service_ticket(ticket))
                }
            });
        }
        let store = self
            .core
            .store(name, scope, all_scopes)
            .ok_or_else(missing_store)?;
        let mut store = store_mut(&store)?;
        let result = store
            .get_async(
                now_ms,
                key,
                DataStoreGetOptions { use_cache },
                backend_charge(charge),
            )
            .map_err(service_error)?;
        Ok(match result {
            rbx_services::CallResult::Ready(value) => ServiceCallResult::Ready(
                value.map(|(value, info)| (from_backend(&value), Some(info_from_backend(&info)))),
            ),
            rbx_services::CallResult::Queued(ticket) => {
                ServiceCallResult::Queued(service_ticket(ticket))
            }
        })
    }

    fn set(
        &self,
        ordered: bool,
        name: &str,
        scope: &str,
        all_scopes: bool,
        key: &str,
        value: &ServiceValue,
        user_ids: &[u64],
        metadata: &ServiceTable,
        charge: ServiceCharge,
        now_ms: i64,
    ) -> Result<ServiceCallResult<Option<String>>, ServiceError> {
        if ordered {
            let store = self
                .core
                .ordered_store(name, scope)
                .ok_or_else(missing_store)?;
            let Some(number) = value_number(value) else {
                return Err(ServiceError::new(format!(
                    "104: Can't store {} in OrderedDataStore.",
                    value.type_name()
                )));
            };
            let result = store
                .set_async(now_ms, key, number, backend_charge(charge))
                .map_err(service_error)?;
            return Ok(match result {
                rbx_services::CallResult::Ready(_) => ServiceCallResult::Ready(None),
                rbx_services::CallResult::Queued(ticket) => {
                    ServiceCallResult::Queued(service_ticket(ticket))
                }
            });
        }
        let store = self
            .core
            .store(name, scope, all_scopes)
            .ok_or_else(missing_store)?;
        let options = data_store_options(metadata)?;
        let backend_value = to_backend(value);
        let mut store = store_mut(&store)?;
        let result = store
            .set_async(
                now_ms,
                key,
                &backend_value,
                user_ids,
                &options,
                backend_charge(charge),
            )
            .map_err(service_error)?;
        Ok(match result {
            rbx_services::CallResult::Ready(version) => ServiceCallResult::Ready(Some(version)),
            rbx_services::CallResult::Queued(ticket) => {
                ServiceCallResult::Queued(service_ticket(ticket))
            }
        })
    }

    fn increment(
        &self,
        ordered: bool,
        name: &str,
        scope: &str,
        all_scopes: bool,
        key: &str,
        delta: f64,
        user_ids: &[u64],
        metadata: &ServiceTable,
        charge: ServiceCharge,
        now_ms: i64,
    ) -> Result<ServiceCallResult<f64>, ServiceError> {
        if ordered {
            let store = self
                .core
                .ordered_store(name, scope)
                .ok_or_else(missing_store)?;
            let result = store
                .increment_async(now_ms, key, delta, backend_charge(charge))
                .map_err(service_error)?;
            return Ok(match result {
                rbx_services::CallResult::Ready(value) => ServiceCallResult::Ready(value as f64),
                rbx_services::CallResult::Queued(ticket) => {
                    ServiceCallResult::Queued(service_ticket(ticket))
                }
            });
        }
        let store = self
            .core
            .store(name, scope, all_scopes)
            .ok_or_else(missing_store)?;
        let options = data_store_options(metadata)?;
        let mut store = store_mut(&store)?;
        let result = store
            .increment_async(
                now_ms,
                key,
                delta,
                user_ids,
                &options,
                backend_charge(charge),
            )
            .map_err(service_error)?;
        Ok(match result {
            rbx_services::CallResult::Ready(value) => ServiceCallResult::Ready(value),
            rbx_services::CallResult::Queued(ticket) => {
                ServiceCallResult::Queued(service_ticket(ticket))
            }
        })
    }

    fn remove(
        &self,
        ordered: bool,
        name: &str,
        scope: &str,
        all_scopes: bool,
        key: &str,
        charge: ServiceCharge,
        now_ms: i64,
    ) -> Result<ServiceCallResult<Option<(ServiceValue, Option<KeyInfo>)>>, ServiceError> {
        if ordered {
            let store = self
                .core
                .ordered_store(name, scope)
                .ok_or_else(missing_store)?;
            let result = store
                .remove_async(now_ms, key, backend_charge(charge))
                .map_err(service_error)?;
            return Ok(match result {
                rbx_services::CallResult::Ready(value) => ServiceCallResult::Ready(
                    value.map(|value| (ServiceValue::Number(value as f64), None)),
                ),
                rbx_services::CallResult::Queued(ticket) => {
                    ServiceCallResult::Queued(service_ticket(ticket))
                }
            });
        }
        let store = self
            .core
            .store(name, scope, all_scopes)
            .ok_or_else(missing_store)?;
        let mut store = store_mut(&store)?;
        let result = store
            .remove_async(now_ms, key, backend_charge(charge))
            .map_err(service_error)?;
        Ok(match result {
            rbx_services::CallResult::Ready(value) => {
                ServiceCallResult::Ready(value.map(|removed| {
                    (
                        from_backend(&removed.value),
                        removed.info.as_ref().map(info_from_backend),
                    )
                }))
            }
            rbx_services::CallResult::Queued(ticket) => {
                ServiceCallResult::Queued(service_ticket(ticket))
            }
        })
    }

    fn update(
        &self,
        ordered: bool,
        name: &str,
        scope: &str,
        all_scopes: bool,
        key: &str,
        transform: &mut rbx_script::DataStoreTransform,
        charge: ServiceCharge,
        now_ms: i64,
    ) -> Result<ServiceCallResult<ServiceUpdateOutcome>, ServiceError> {
        if ordered {
            let store = self
                .core
                .ordered_store(name, scope)
                .ok_or_else(missing_store)?;
            let mut adapter = |current: Option<i64>| -> Result<Option<i64>, BackendError> {
                let current = current.map(|value| ServiceValue::Number(value as f64));
                match transform(current.as_ref(), None) {
                    Ok(ServiceUpdateDecision::Cancel) => Ok(None),
                    Ok(ServiceUpdateDecision::Write { value, .. }) => {
                        let Some(number) = value_number(&value) else {
                            return Err(BackendError::numeric(
                                104,
                                format!("Can't store {} in OrderedDataStore.", value.type_name()),
                            ));
                        };
                        Ok(Some(number as i64))
                    }
                    Err(error) => Err(to_backend_error(error)),
                }
            };
            let result = store
                .update_async(now_ms, key, &mut adapter, backend_charge(charge))
                .map_err(update_error)?;
            return Ok(match result {
                rbx_services::CallResult::Ready(outcome) => {
                    ServiceCallResult::Ready(match outcome {
                        rbx_services::datastore::OrderedUpdateOutcome::Written { value } => {
                            ServiceUpdateOutcome::Written {
                                value: ServiceValue::Number(value as f64),
                                info: None,
                            }
                        }
                        rbx_services::datastore::OrderedUpdateOutcome::Cancelled => {
                            ServiceUpdateOutcome::Cancelled { info: None }
                        }
                    })
                }
                rbx_services::CallResult::Queued(ticket) => {
                    ServiceCallResult::Queued(service_ticket(ticket))
                }
            });
        }
        let store = self
            .core
            .store(name, scope, all_scopes)
            .ok_or_else(missing_store)?;
        let mut adapter = |current: Option<&BackendValue>,
                           info: Option<&BackendKeyInfo>|
         -> Result<UpdateDecision, BackendError> {
            let current_value = current.map(from_backend);
            let info_value = info.map(info_from_backend);
            match transform(current_value.as_ref(), info_value.as_ref()) {
                Ok(ServiceUpdateDecision::Cancel) => Ok(UpdateDecision::Cancel),
                Ok(ServiceUpdateDecision::Write {
                    value,
                    user_ids,
                    metadata,
                }) => {
                    let metadata = metadata_map(&metadata).map_err(to_backend_error)?;
                    Ok(UpdateDecision::Write(UpdateOutput {
                        value: to_backend(&value),
                        user_ids,
                        metadata,
                    }))
                }
                Err(error) => Err(to_backend_error(error)),
            }
        };
        let mut store = store_mut(&store)?;
        let result = store
            .update_async(now_ms, key, &mut adapter, backend_charge(charge))
            .map_err(update_error)?;
        Ok(match result {
            rbx_services::CallResult::Ready(outcome) => ServiceCallResult::Ready(match outcome {
                UpdateOutcome::Written { value, info } => ServiceUpdateOutcome::Written {
                    value: from_backend(&value),
                    info: Some(info_from_backend(&info)),
                },
                UpdateOutcome::Cancelled { info } => ServiceUpdateOutcome::Cancelled {
                    info: info.as_ref().map(info_from_backend),
                },
            }),
            rbx_services::CallResult::Queued(ticket) => {
                ServiceCallResult::Queued(service_ticket(ticket))
            }
        })
    }

    fn get_version(
        &self,
        name: &str,
        scope: &str,
        all_scopes: bool,
        key: &str,
        version: &str,
        charge: ServiceCharge,
        now_ms: i64,
    ) -> Result<ServiceCallResult<Option<(ServiceValue, Option<KeyInfo>)>>, ServiceError> {
        let store = self
            .core
            .store(name, scope, all_scopes)
            .ok_or_else(missing_store)?;
        let result = store
            .borrow()
            .get_version_async(now_ms, key, version, backend_charge(charge))
            .map_err(service_error)?;
        Ok(match result {
            rbx_services::CallResult::Ready(value) => ServiceCallResult::Ready(
                value.map(|(value, info)| (from_backend(&value), Some(info_from_backend(&info)))),
            ),
            rbx_services::CallResult::Queued(ticket) => {
                ServiceCallResult::Queued(service_ticket(ticket))
            }
        })
    }

    fn get_version_at_time(
        &self,
        name: &str,
        scope: &str,
        all_scopes: bool,
        key: &str,
        timestamp: i64,
        charge: ServiceCharge,
        now_ms: i64,
    ) -> Result<ServiceCallResult<Option<(ServiceValue, Option<KeyInfo>)>>, ServiceError> {
        let store = self
            .core
            .store(name, scope, all_scopes)
            .ok_or_else(missing_store)?;
        let result = store
            .borrow()
            .get_version_at_time_async(now_ms, key, timestamp, backend_charge(charge))
            .map_err(service_error)?;
        Ok(match result {
            rbx_services::CallResult::Ready(value) => ServiceCallResult::Ready(
                value.map(|(value, info)| (from_backend(&value), Some(info_from_backend(&info)))),
            ),
            rbx_services::CallResult::Queued(ticket) => {
                ServiceCallResult::Queued(service_ticket(ticket))
            }
        })
    }

    fn remove_version(
        &self,
        name: &str,
        scope: &str,
        all_scopes: bool,
        key: &str,
        version: &str,
        charge: ServiceCharge,
        now_ms: i64,
    ) -> Result<ServiceCallResult<()>, ServiceError> {
        let store = self
            .core
            .store(name, scope, all_scopes)
            .ok_or_else(missing_store)?;
        let result = store
            .borrow()
            .remove_version_async(now_ms, key, version, backend_charge(charge))
            .map_err(service_error)?;
        Ok(match result {
            rbx_services::CallResult::Ready(()) => ServiceCallResult::Ready(()),
            rbx_services::CallResult::Queued(ticket) => {
                ServiceCallResult::Queued(service_ticket(ticket))
            }
        })
    }

    fn list_keys(
        &self,
        name: &str,
        scope: &str,
        all_scopes: bool,
        prefix: &str,
        page_size: u32,
        cursor: Option<&str>,
        exclude_deleted: bool,
        charge: ServiceCharge,
        now_ms: i64,
    ) -> Result<ServiceCallResult<ServicePages>, ServiceError> {
        let store = self
            .core
            .store(name, scope, all_scopes)
            .ok_or_else(missing_store)?;
        let result = store
            .borrow()
            .list_keys_async(
                now_ms,
                prefix,
                page_size,
                cursor,
                exclude_deleted,
                backend_charge(charge),
            )
            .map_err(service_error)?;
        Ok(match result {
            rbx_services::CallResult::Ready(pages) => {
                ServiceCallResult::Ready(pages_to_service(pages, |key| ServiceValue::str(key)))
            }
            rbx_services::CallResult::Queued(ticket) => {
                ServiceCallResult::Queued(service_ticket(ticket))
            }
        })
    }

    fn list_versions(
        &self,
        name: &str,
        scope: &str,
        all_scopes: bool,
        key: &str,
        ascending: bool,
        min_date: Option<i64>,
        max_date: Option<i64>,
        page_size: u32,
        charge: ServiceCharge,
        now_ms: i64,
    ) -> Result<ServiceCallResult<ServicePages>, ServiceError> {
        let store = self
            .core
            .store(name, scope, all_scopes)
            .ok_or_else(missing_store)?;
        let result = store
            .borrow()
            .list_versions_async(
                now_ms,
                key,
                ascending,
                min_date,
                max_date,
                page_size,
                backend_charge(charge),
            )
            .map_err(service_error)?;
        Ok(match result {
            rbx_services::CallResult::Ready(pages) => {
                ServiceCallResult::Ready(pages_to_service(pages, |version| {
                    let mut table = ServiceTable::new();
                    table.insert_str("Version", ServiceValue::str(&version.version));
                    table.insert_str(
                        "CreatedTime",
                        ServiceValue::Number(version.created_ms as f64),
                    );
                    table.insert_str("IsDeleted", ServiceValue::Bool(version.is_deleted));
                    ServiceValue::Table(table)
                }))
            }
            rbx_services::CallResult::Queued(ticket) => {
                ServiceCallResult::Queued(service_ticket(ticket))
            }
        })
    }

    fn list_stores(
        &self,
        prefix: &str,
        page_size: u32,
        cursor: Option<&str>,
        charge: ServiceCharge,
        now_ms: i64,
    ) -> Result<ServiceCallResult<ServicePages>, ServiceError> {
        let result = self
            .core
            .datastore
            .list_data_stores(now_ms, prefix, page_size, cursor, backend_charge(charge))
            .map_err(service_error)?;
        Ok(match result {
            rbx_services::CallResult::Ready(pages) => {
                ServiceCallResult::Ready(pages_to_service(pages, |store| {
                    let mut table = ServiceTable::new();
                    table.insert_str("DataStoreName", ServiceValue::str(&store.name));
                    table.insert_str("CreatedTime", ServiceValue::Number(store.created_ms as f64));
                    table.insert_str("UpdatedTime", ServiceValue::Number(store.updated_ms as f64));
                    ServiceValue::Table(table)
                }))
            }
            rbx_services::CallResult::Queued(ticket) => {
                ServiceCallResult::Queued(service_ticket(ticket))
            }
        })
    }

    fn get_sorted(
        &self,
        name: &str,
        scope: &str,
        ascending: bool,
        page_size: u32,
        min_value: Option<f64>,
        max_value: Option<f64>,
        charge: ServiceCharge,
        now_ms: i64,
    ) -> Result<ServiceCallResult<ServicePages>, ServiceError> {
        let store = self
            .core
            .ordered_store(name, scope)
            .ok_or_else(missing_store)?;
        let result = store
            .get_sorted_async(
                now_ms,
                ascending,
                page_size,
                min_value,
                max_value,
                backend_charge(charge),
            )
            .map_err(service_error)?;
        Ok(match result {
            rbx_services::CallResult::Ready(pages) => {
                ServiceCallResult::Ready(pages_to_service(pages, |entry| {
                    let mut table = ServiceTable::new();
                    table.insert_str("key", ServiceValue::str(&entry.key));
                    table.insert_str("value", ServiceValue::Number(entry.value as f64));
                    ServiceValue::Table(table)
                }))
            }
            rbx_services::CallResult::Queued(ticket) => {
                ServiceCallResult::Queued(service_ticket(ticket))
            }
        })
    }

    fn batch_get(
        &self,
        name: &str,
        scope: &str,
        keys: &[String],
        charge: ServiceCharge,
        now_ms: i64,
    ) -> Result<ServiceCallResult<ServiceTable>, ServiceError> {
        let store = self
            .core
            .ordered_store(name, scope)
            .ok_or_else(missing_store)?;
        let result = store
            .batch_get_async(now_ms, keys, backend_charge(charge))
            .map_err(service_error)?;
        Ok(match result {
            rbx_services::CallResult::Ready(values) => {
                let mut table = ServiceTable::new();
                for (key, value) in values {
                    let mut entry = ServiceTable::new();
                    entry.insert_str("value", ServiceValue::Number(value as f64));
                    table.insert_str(&key, ServiceValue::Table(entry));
                }
                ServiceCallResult::Ready(table)
            }
            rbx_services::CallResult::Queued(ticket) => {
                ServiceCallResult::Queued(service_ticket(ticket))
            }
        })
    }

    fn request_budget(&self, name: &str, ordered: bool, now_ms: i64) -> Option<u64> {
        self.core.datastore.budget_for_name(now_ms, name, ordered)
    }

    fn set_rate_limit(
        &self,
        name: &str,
        base: u64,
        per_player: u64,
        now_ms: i64,
    ) -> Result<(), ServiceError> {
        self.core
            .datastore
            .set_rate_limit(now_ms, name, base, per_player)
            .map_err(service_error)
    }

    fn validate_metadata(&self, metadata: &ServiceTable) -> Result<(), ServiceError> {
        metadata_map(metadata)?;
        Ok(())
    }

    fn validate_user_ids(&self, user_ids: &[u64]) -> Result<(), ServiceError> {
        validate_user_ids(user_ids).map_err(service_error)
    }
}

/// Borrows a standard-store handle without panicking on a re-entrant call.
fn store_mut(
    store: &Rc<RefCell<DataStore>>,
) -> Result<std::cell::RefMut<'_, DataStore>, ServiceError> {
    store
        .try_borrow_mut()
        .map_err(|_| ServiceError::new("InternalServerError: the data store is already in use."))
}

fn missing_store() -> ServiceError {
    ServiceError::new("InternalServerError: An internal server error occurred.")
}

fn value_number(value: &ServiceValue) -> Option<f64> {
    match value {
        ServiceValue::Number(value) if value.is_finite() => Some(*value),
        _ => None,
    }
}

fn backend_sort_key(key: &Option<MemorySortKey>) -> Option<SortKey> {
    match key {
        Some(MemorySortKey::Number(value)) => Some(SortKey::Number(*value)),
        Some(MemorySortKey::String(value)) => Some(SortKey::String(value.clone())),
        None => None,
    }
}

fn from_backend_sort_key(key: Option<&SortKey>) -> Option<MemorySortKey> {
    match key {
        Some(SortKey::Number(value)) => Some(MemorySortKey::Number(*value)),
        Some(SortKey::String(value)) => Some(MemorySortKey::String(value.clone())),
        None => None,
    }
}

fn backend_bound(bound: &MemoryRangeBound) -> RangeBound {
    RangeBound {
        key: bound.key.clone(),
        sort_key: backend_sort_key(&bound.sort_key),
    }
}

impl MemoryStoreProvider for MemoryBridge {
    fn open_queue(
        &self,
        name: &str,
        invisibility_timeout: Option<f64>,
    ) -> Result<i64, ServiceError> {
        let queue = self
            .core
            .memory
            .get_queue(name, invisibility_timeout)
            .map_err(service_error)?;
        let visibility = queue.invisibility_ms();
        self.core
            .queues
            .borrow_mut()
            .entry((name.to_owned(), visibility))
            .or_insert(queue);
        Ok(visibility)
    }

    fn open_sorted_map(&self, name: &str) -> Result<(), ServiceError> {
        if self.core.sorted.borrow().contains_key(name) {
            return Ok(());
        }
        let map = self
            .core
            .memory
            .get_sorted_map(name)
            .map_err(service_error)?;
        self.core.sorted.borrow_mut().insert(name.to_owned(), map);
        Ok(())
    }

    fn open_hash_map(&self, name: &str) -> Result<(), ServiceError> {
        if self.core.hash_maps.borrow().contains_key(name) {
            return Ok(());
        }
        let map = self.core.memory.get_hash_map(name).map_err(service_error)?;
        self.core
            .hash_maps
            .borrow_mut()
            .insert(name.to_owned(), map);
        Ok(())
    }

    fn queue_add(
        &self,
        name: &str,
        visibility_ms: i64,
        value: &ServiceValue,
        expiration: Option<i64>,
        priority: Option<f64>,
        now_ms: i64,
    ) -> Result<(), ServiceError> {
        let queue = self
            .core
            .queue(name, visibility_ms)
            .ok_or_else(missing_store)?;
        queue
            .add_async(now_ms, &to_backend(value), expiration, priority)
            .map_err(service_error)
    }

    fn queue_read(
        &self,
        name: &str,
        visibility_ms: i64,
        count: i64,
        all_or_nothing: bool,
        wait_timeout: f64,
        deadline_ms: Option<i64>,
        now_ms: i64,
    ) -> Result<MemoryQueueRead, ServiceError> {
        let queue = self
            .core
            .queue(name, visibility_ms)
            .ok_or_else(missing_store)?;
        let read: QueueRead = if deadline_ms.is_some() {
            queue
                .read_continue(now_ms, count, all_or_nothing, deadline_ms)
                .map_err(service_error)?
        } else {
            queue
                .read_async(now_ms, count, all_or_nothing, wait_timeout)
                .map_err(service_error)?
        };
        Ok(MemoryQueueRead {
            values: read.values.iter().map(from_backend).collect(),
            id: read.id,
            next_poll_ms: read.next_poll_ms,
            deadline_ms: read.deadline_ms,
        })
    }

    fn queue_remove(
        &self,
        name: &str,
        visibility_ms: i64,
        id: &str,
        now_ms: i64,
    ) -> Result<(), ServiceError> {
        let queue = self
            .core
            .queue(name, visibility_ms)
            .ok_or_else(missing_store)?;
        queue.remove_async(now_ms, id).map_err(service_error)
    }

    fn queue_size(
        &self,
        name: &str,
        visibility_ms: i64,
        exclude_invisible: bool,
        now_ms: i64,
    ) -> Result<usize, ServiceError> {
        let queue = self
            .core
            .queue(name, visibility_ms)
            .ok_or_else(missing_store)?;
        queue
            .get_size_async(now_ms, exclude_invisible)
            .map_err(service_error)
    }

    fn sorted_set(
        &self,
        name: &str,
        key: &str,
        value: &ServiceValue,
        expiration: Option<i64>,
        sort_key: Option<MemorySortKey>,
        now_ms: i64,
    ) -> Result<bool, ServiceError> {
        let map = self.core.sorted_map(name).ok_or_else(missing_store)?;
        map.set_async(
            now_ms,
            key,
            &to_backend(value),
            expiration,
            backend_sort_key(&sort_key),
        )
        .map_err(service_error)
    }

    fn sorted_get(
        &self,
        name: &str,
        key: &str,
        now_ms: i64,
    ) -> Result<Option<(ServiceValue, Option<MemorySortKey>)>, ServiceError> {
        let map = self.core.sorted_map(name).ok_or_else(missing_store)?;
        let value = map.get_async(now_ms, key).map_err(service_error)?;
        Ok(value.map(|(value, sort_key)| {
            (
                from_backend(&value),
                from_backend_sort_key(sort_key.as_ref()),
            )
        }))
    }

    fn sorted_range(
        &self,
        name: &str,
        ascending: bool,
        count: usize,
        lower: Option<MemoryRangeBound>,
        upper: Option<MemoryRangeBound>,
        now_ms: i64,
    ) -> Result<Vec<MemorySortedEntry>, ServiceError> {
        let map = self.core.sorted_map(name).ok_or_else(missing_store)?;
        let direction = if ascending {
            SortDirection::Ascending
        } else {
            SortDirection::Descending
        };
        let entries = map
            .get_range_async(
                now_ms,
                direction,
                count,
                lower.as_ref().map(backend_bound),
                upper.as_ref().map(backend_bound),
            )
            .map_err(service_error)?;
        Ok(entries
            .into_iter()
            .map(|entry| MemorySortedEntry {
                key: entry.key,
                value: from_backend(&entry.value),
                sort_key: from_backend_sort_key(entry.sort_key.as_ref()),
            })
            .collect())
    }

    fn sorted_update(
        &self,
        name: &str,
        key: &str,
        expiration: Option<i64>,
        transform: &mut rbx_script::SortedTransform,
        now_ms: i64,
    ) -> Result<MemorySortedUpdate, ServiceError> {
        let map = self.core.sorted_map(name).ok_or_else(missing_store)?;
        let mut adapter = |current: Option<&BackendValue>,
                           sort_key: Option<&SortKey>|
         -> Result<BackendMemoryDecision, BackendError> {
            let current = current.map(from_backend);
            let sort_key = from_backend_sort_key(sort_key);
            match transform(current.as_ref(), sort_key.as_ref()) {
                Ok(MemoryUpdateDecision::Cancel) => Ok(BackendMemoryDecision::Cancel),
                Ok(MemoryUpdateDecision::Write { value, sort_key }) => {
                    Ok(BackendMemoryDecision::Write {
                        value: to_backend(&value),
                        sort_key: backend_sort_key(&sort_key),
                    })
                }
                Err(error) => Err(to_backend_error(error)),
            }
        };
        let result = map
            .update_async(now_ms, key, expiration, &mut adapter)
            .map_err(service_error)?;
        Ok(match result {
            SortedMapUpdate::Written { value, sort_key } => MemorySortedUpdate::Written {
                value: from_backend(&value),
                sort_key: from_backend_sort_key(sort_key.as_ref()),
            },
            SortedMapUpdate::Cancelled => MemorySortedUpdate::Cancelled,
        })
    }

    fn sorted_remove(&self, name: &str, key: &str, now_ms: i64) -> Result<(), ServiceError> {
        let map = self.core.sorted_map(name).ok_or_else(missing_store)?;
        map.remove_async(now_ms, key).map_err(service_error)
    }

    fn sorted_size(&self, name: &str, now_ms: i64) -> Result<usize, ServiceError> {
        let map = self.core.sorted_map(name).ok_or_else(missing_store)?;
        map.get_size_async(now_ms).map_err(service_error)
    }

    fn hash_set(
        &self,
        name: &str,
        key: &str,
        value: &ServiceValue,
        expiration: i64,
        now_ms: i64,
    ) -> Result<bool, ServiceError> {
        let map = self.core.hash_map(name).ok_or_else(missing_store)?;
        map.set_async(now_ms, key, &to_backend(value), expiration)
            .map_err(service_error)
    }

    fn hash_get(
        &self,
        name: &str,
        key: &str,
        now_ms: i64,
    ) -> Result<Option<ServiceValue>, ServiceError> {
        let map = self.core.hash_map(name).ok_or_else(missing_store)?;
        Ok(map
            .get_async(now_ms, key)
            .map_err(service_error)?
            .as_ref()
            .map(from_backend))
    }

    fn hash_update(
        &self,
        name: &str,
        key: &str,
        expiration: i64,
        transform: &mut rbx_script::HashTransform,
        now_ms: i64,
    ) -> Result<MemoryHashMapUpdate, ServiceError> {
        let map = self.core.hash_map(name).ok_or_else(missing_store)?;
        let mut adapter =
            |current: Option<&BackendValue>| -> Result<BackendMemoryDecision, BackendError> {
                let current = current.map(from_backend);
                match transform(current.as_ref()) {
                    Ok(MemoryUpdateDecision::Cancel) => Ok(BackendMemoryDecision::Cancel),
                    Ok(MemoryUpdateDecision::Write { value, .. }) => {
                        Ok(BackendMemoryDecision::Write {
                            value: to_backend(&value),
                            sort_key: None,
                        })
                    }
                    Err(error) => Err(to_backend_error(error)),
                }
            };
        let result = map
            .update_async(now_ms, key, expiration, &mut adapter)
            .map_err(service_error)?;
        Ok(match result {
            HashMapUpdate::Written(value) => MemoryHashMapUpdate::Written(from_backend(&value)),
            HashMapUpdate::Cancelled => MemoryHashMapUpdate::Cancelled,
        })
    }

    fn hash_remove(&self, name: &str, key: &str, now_ms: i64) -> Result<(), ServiceError> {
        let map = self.core.hash_map(name).ok_or_else(missing_store)?;
        map.remove_async(now_ms, key).map_err(service_error)
    }

    fn hash_list(
        &self,
        name: &str,
        count: usize,
        now_ms: i64,
    ) -> Result<ServicePages, ServiceError> {
        let map = self.core.hash_map(name).ok_or_else(missing_store)?;
        let pages = map.list_items_async(now_ms, count).map_err(service_error)?;
        Ok(pages_to_service(pages, |(key, value)| {
            let mut table = ServiceTable::new();
            table.insert_str("key", ServiceValue::str(key));
            table.insert_str("value", from_backend(value));
            ServiceValue::Table(table)
        }))
    }
}

impl MessagingProvider for MessagingBridge {
    fn publish(
        &self,
        topic: &str,
        message: &ServiceValue,
        now_ms: i64,
    ) -> Result<(), ServiceError> {
        self.core
            .messaging
            .publish_async(now_ms, topic, &to_backend(message))
            .map_err(service_error)
    }

    fn subscribe(&self, topic: &str, now_ms: i64) -> Result<u64, ServiceError> {
        let id = self
            .core
            .messaging
            .subscribe(now_ms, topic)
            .map_err(service_error)?;
        self.core
            .message_subscriptions
            .borrow_mut()
            .insert(id.get(), id);
        Ok(id.get())
    }

    fn disconnect(&self, subscription: u64) {
        if let Some(id) = self
            .core
            .message_subscriptions
            .borrow_mut()
            .remove(&subscription)
        {
            self.core.messaging.disconnect(id);
        }
    }

    fn deliver(&self, now_ms: i64) -> Vec<MessageDelivery> {
        self.core
            .messaging
            .deliver(now_ms)
            .into_iter()
            .map(|delivery| MessageDelivery {
                subscription: delivery.subscription.get(),
                data: from_backend(&delivery.data),
                sent_seconds: delivery.sent_seconds,
            })
            .collect()
    }

    fn active_subscriptions(&self) -> usize {
        self.core.messaging.active_subscriptions()
    }

    fn persist_cursors(&self) -> Result<(), ServiceError> {
        self.core.messaging.persist_cursors().map_err(service_error)
    }
}

fn backend_headers(headers: &ServiceTable) -> Result<Vec<HttpHeader>, ServiceError> {
    let mut converted = Vec::new();
    for (key, value) in headers.entries() {
        let rbx_script::ServiceKey::String(name) = key else {
            continue;
        };
        let Ok(name) = std::str::from_utf8(name) else {
            continue;
        };
        let ServiceValue::String(values) = value else {
            continue;
        };
        let Ok(value) = std::str::from_utf8(values) else {
            continue;
        };
        converted.push(HttpHeader {
            name: name.to_ascii_lowercase(),
            value: HeaderValue::Text(value.to_owned()),
        });
    }
    Ok(converted)
}

impl HttpProvider for HttpBridge {
    fn http_enabled(&self) -> bool {
        self.core.http.borrow().http_enabled()
    }

    fn set_http_enabled(&self, enabled: bool) {
        self.core.http.borrow_mut().set_http_enabled(enabled);
    }

    fn json_encode(&self, value: &ServiceValue) -> Result<String, ServiceError> {
        self.core
            .http
            .borrow()
            .json_encode(&to_backend(value))
            .map_err(service_error)
    }

    fn json_decode(&self, input: &[u8]) -> Result<ServiceValue, ServiceError> {
        self.core
            .http
            .borrow()
            .json_decode(input)
            .map(|value| from_backend(&value))
            .map_err(service_error)
    }

    fn generate_guid(&self, wrap_in_curly_braces: bool) -> String {
        self.core
            .http
            .borrow_mut()
            .generate_guid(wrap_in_curly_braces)
    }

    fn url_encode(&self, input: &[u8]) -> String {
        self.core.http.borrow().url_encode_bytes(input)
    }

    fn check_network(&self, client: bool) -> Result<(), ServiceError> {
        let context = if client {
            Context::Client
        } else {
            Context::Server
        };
        self.core
            .http
            .borrow()
            .check_network_gates(context)
            .map_err(service_error)
    }

    fn request(
        &self,
        client: bool,
        options: &ServiceTable,
        now_ms: i64,
    ) -> Result<HttpResponseView, ServiceError> {
        let context = if client {
            Context::Client
        } else {
            Context::Server
        };
        let options = BackendValue::Table(to_backend_table(options));
        let response = self
            .core
            .http
            .borrow_mut()
            .request_async(now_ms, context, &options)
            .map_err(service_error)?;
        Ok(HttpResponseView {
            success: response.success,
            status: response.status,
            status_message: response.status_message,
            headers: response.headers,
            body: response.body,
        })
    }

    fn get(
        &self,
        client: bool,
        url: &str,
        headers: &ServiceTable,
        now_ms: i64,
    ) -> Result<Vec<u8>, ServiceError> {
        let context = if client {
            Context::Client
        } else {
            Context::Server
        };
        let headers = backend_headers(headers)?;
        self.core
            .http
            .borrow_mut()
            .get_async(now_ms, context, url, headers)
            .map_err(service_error)
    }

    fn post(
        &self,
        client: bool,
        url: &str,
        data: &[u8],
        content_type: &str,
        compress: bool,
        headers: &ServiceTable,
        now_ms: i64,
    ) -> Result<Vec<u8>, ServiceError> {
        let context = if client {
            Context::Client
        } else {
            Context::Server
        };
        let headers = backend_headers(headers)?;
        self.core
            .http
            .borrow_mut()
            .post_async(now_ms, context, url, data, content_type, compress, headers)
            .map_err(service_error)
    }
}

fn option_string(options: &ServiceTable, key: &str) -> Option<String> {
    match options.get_str(key) {
        Some(ServiceValue::String(bytes)) => String::from_utf8(bytes.clone()).ok(),
        _ => None,
    }
}

fn option_bool(options: &ServiceTable, key: &str) -> bool {
    matches!(options.get_str(key), Some(ServiceValue::Bool(true)))
}

impl TeleportProvider for TeleportBridge {
    fn disabled(&self) -> bool {
        self.core.teleport.borrow().policy() == TeleportPolicy::Deny
    }

    fn teleport_async(
        &self,
        place_id: i64,
        players: &[u64],
        options: &ServiceTable,
        now_ms: i64,
    ) -> Result<TeleportAsyncOutcome, ServiceError> {
        if self.disabled() {
            return Err(ServiceError::new(
                "TeleportService: teleports are disabled in the local engine",
            ));
        }
        if place_id < 0 {
            return Err(ServiceError::new("TeleportAsync: invalid placeId"));
        }
        let options = TeleportOptions {
            reserved_server_id: option_string(options, "ReservedServerId"),
            vip_server_id: option_string(options, "VipServerId"),
            reserved_server_access_code: option_string(options, "ReservedServerAccessCode"),
            should_reserve_server: option_bool(options, "ShouldReserveServer"),
            server_instance_id: option_string(options, "ServerInstanceId"),
            spawn_name: option_string(options, "SpawnName"),
            teleport_data: options
                .get_str("TeleportData")
                .filter(|value| !matches!(value, ServiceValue::Null))
                .map(to_backend),
            custom_loading_screen: None,
            force_public_server: option_bool(options, "ForcePublicServer"),
        };
        let request = TeleportRequest {
            place_id: place_id as u64,
            players: players.to_vec(),
            options,
        };
        let start = self
            .core
            .teleport
            .borrow_mut()
            .teleport_async(now_ms, Context::Server, request)
            .map_err(service_error)?;
        Ok(match start {
            TeleportStart::None | TeleportStart::Party(_) => TeleportAsyncOutcome::None,
            TeleportStart::Reserved(result) => TeleportAsyncOutcome::Reserved {
                access_code: result.reserved_server_access_code,
                private_server_id: result.private_server_id,
            },
        })
    }

    fn reserve_server_async(
        &self,
        place_id: i64,
        now_ms: i64,
    ) -> Result<(String, String), ServiceError> {
        if self.disabled() {
            return Err(ServiceError::new(
                "TeleportService: teleports are disabled in the local engine",
            ));
        }
        if place_id < 0 {
            return Err(ServiceError::new("TeleportAsync: invalid placeId"));
        }
        let reserved = self
            .core
            .teleport
            .borrow_mut()
            .reserve_server_async(now_ms, place_id as u64)
            .map_err(service_error)?;
        Ok((reserved.access_code, reserved.private_server_id))
    }

    fn player_place_instance(
        &self,
        user_id: i64,
        now_ms: i64,
    ) -> Result<Option<(u64, String)>, ServiceError> {
        if self.disabled() {
            return Err(ServiceError::new(
                "TeleportService: teleports are disabled in the local engine",
            ));
        }
        if user_id < 0 {
            return Err(ServiceError::new(
                "GetPlayerPlaceInstanceAsync: player is not in a local server",
            ));
        }
        let instance = self
            .core
            .teleport
            .borrow()
            .get_player_place_instance(now_ms, user_id as u64, &self.core.server_id)
            .map_err(service_error)?;
        Ok(Some((instance.place_id, instance.job_id)))
    }

    fn drain_events(&self, now_ms: i64) -> Vec<ServiceEvent> {
        self.core
            .teleport
            .borrow_mut()
            .tick_after_simulation(now_ms)
            .into_iter()
            .map(|event| match event {
                TeleportEvent::InitFailed {
                    player,
                    result,
                    message,
                    place_id,
                    ..
                } => ServiceEvent::TeleportInitFailed {
                    player,
                    result: result.value() as u32,
                    message,
                    place_id: place_id as i64,
                },
                TeleportEvent::InProgress { player, info } => ServiceEvent::TeleportInProgress {
                    player,
                    place_id: info.place_id as i64,
                    spawn_name: info.spawn_name,
                    teleport_data: info.teleport_data.as_ref().map(from_backend),
                    reserved_server_id: info.reserved_server_id,
                    vip_server_id: info.vip_server_id,
                    server_instance_id: info.server_instance_id,
                },
            })
            .collect()
    }

    fn get_setting(&self, key: &str) -> Option<ServiceValue> {
        self.core
            .teleport
            .borrow()
            .get_teleport_setting(Context::Client, 0, key)
            .ok()
            .flatten()
            .as_ref()
            .map(from_backend)
    }

    fn set_setting(&self, key: &str, value: ServiceValue) {
        let _ = self.core.teleport.borrow_mut().set_teleport_setting(
            Context::Client,
            0,
            key,
            to_backend(&value),
        );
    }

    fn local_player_teleport_data(&self) -> Option<ServiceValue> {
        self.core
            .teleport
            .borrow()
            .local_player_teleport_data(0)
            .as_ref()
            .map(from_backend)
    }
}

fn info_type(name: &str) -> Option<InfoType> {
    Some(match name {
        "Product" => InfoType::Product,
        "GamePass" => InfoType::GamePass,
        "Asset" => InfoType::Asset,
        "Bundle" => InfoType::Bundle,
        "Subscription" => InfoType::Subscription,
        _ => return None,
    })
}

impl MarketplaceProvider for MarketplaceBridge {
    fn disabled(&self) -> bool {
        self.core.marketplace.borrow().policy() == MarketplacePolicy::Deny
    }

    fn get_product_info(&self, id: i64, info_type: &str) -> Result<ServiceTable, ServiceError> {
        let info_type = if info_type.is_empty() {
            InfoType::Asset
        } else {
            info_type_name(info_type)
        };
        let info = self
            .core
            .marketplace
            .borrow()
            .get_product_info(id.max(0) as u64, info_type)
            .map_err(service_error)?;
        let mut table = ServiceTable::new();
        table.insert_str("Name", ServiceValue::str(&info.name));
        table.insert_str(
            "Description",
            match &info.description {
                Some(description) => ServiceValue::str(description),
                None => ServiceValue::Null,
            },
        );
        table.insert_str(
            "PriceInRobux",
            ServiceValue::Number(info.price_in_robux as f64),
        );
        table.insert_str("IsForSale", ServiceValue::Bool(info.is_for_sale));
        table.insert_str("IsPublicDomain", ServiceValue::Bool(false));
        table.insert_str("TargetId", ServiceValue::Number(info.target_id as f64));
        if let Some(product_id) = info.product_id {
            table.insert_str("ProductId", ServiceValue::Number(product_id as f64));
        }
        table.insert_str(
            "IconImageAssetId",
            ServiceValue::Number(info.icon_asset_id as f64),
        );
        let mut creator = ServiceTable::new();
        creator.insert_str("CreatorType", ServiceValue::str("User"));
        creator.insert_str("CreatorTargetId", ServiceValue::Number(1.0));
        creator.insert_str("Name", ServiceValue::str("local"));
        creator.insert_str("Id", ServiceValue::Number(1.0));
        table.insert_str("Creator", ServiceValue::Table(creator));
        Ok(table)
    }

    fn developer_products(&self) -> ServicePages {
        let pages = self.core.marketplace.borrow().developer_products();
        pages_to_service(pages, |info| {
            let mut table = ServiceTable::new();
            table.insert_str("Name", ServiceValue::str(&info.name));
            table.insert_str(
                "Description",
                match &info.description {
                    Some(description) => ServiceValue::str(description),
                    None => ServiceValue::Null,
                },
            );
            table.insert_str(
                "PriceInRobux",
                ServiceValue::Number(info.price_in_robux as f64),
            );
            table.insert_str(
                "ProductId",
                ServiceValue::Number(info.product_id.unwrap_or(info.target_id) as f64),
            );
            table.insert_str(
                "IconImageAssetId",
                ServiceValue::Number(info.icon_asset_id as f64),
            );
            ServiceValue::Table(table)
        })
    }

    fn user_owns_game_pass(&self, user_id: i64, game_pass_id: i64) -> bool {
        self.core
            .marketplace
            .borrow()
            .user_owns_game_pass(user_id.max(0) as u64, game_pass_id.max(0) as u64)
    }

    fn player_owns_asset(&self, user_id: i64, asset_id: i64) -> bool {
        self.core
            .marketplace
            .borrow()
            .player_owns_asset(user_id.max(0) as u64, asset_id.max(0) as u64)
    }

    fn player_owns_bundle(&self, user_id: i64, bundle_id: i64) -> bool {
        self.core
            .marketplace
            .borrow()
            .player_owns_bundle(user_id.max(0) as u64, bundle_id.max(0) as u64)
    }

    fn prompt(&self, kind: PromptEventKind, player: u64, item: u64) -> Result<(), ServiceError> {
        let mut service = self.core.marketplace.borrow_mut();
        service.player_joined(player);
        match kind {
            PromptEventKind::Product => {
                service.prompt_product_purchase(player, item, self.core.config.place_id);
            }
            PromptEventKind::GamePass => {
                service.prompt_game_pass_purchase(player, item);
            }
            PromptEventKind::Asset => {
                service.prompt_purchase(player, item);
            }
            PromptEventKind::Bundle => {
                service.prompt_bundle_purchase(player, item);
            }
        }
        Ok(())
    }

    fn resolve_prompts(&self, now_ms: i64) -> Vec<ServiceEvent> {
        self.core
            .marketplace
            .borrow_mut()
            .resolve_prompts(now_ms)
            .into_iter()
            .map(|event| match event {
                MarketplaceEvent::ProductFinished {
                    player,
                    product_id,
                    purchased,
                } => ServiceEvent::PromptFinished {
                    kind: PromptEventKind::Product,
                    player,
                    item: product_id,
                    success: purchased,
                },
                MarketplaceEvent::GamePassFinished {
                    player,
                    game_pass_id,
                    purchased,
                } => ServiceEvent::PromptFinished {
                    kind: PromptEventKind::GamePass,
                    player,
                    item: game_pass_id,
                    success: purchased,
                },
                MarketplaceEvent::AssetFinished {
                    player,
                    asset_id,
                    purchased,
                } => ServiceEvent::PromptFinished {
                    kind: PromptEventKind::Asset,
                    player,
                    item: asset_id,
                    success: purchased,
                },
                MarketplaceEvent::BundleFinished {
                    player,
                    bundle_id,
                    purchased,
                } => ServiceEvent::PromptFinished {
                    kind: PromptEventKind::Bundle,
                    player,
                    item: bundle_id,
                    success: purchased,
                },
                MarketplaceEvent::ReceiptCreated(info) => ServiceEvent::ReceiptCreated {
                    info: receipt_table(&info),
                },
            })
            .collect()
    }

    fn balance(&self, player: u64) -> Option<i64> {
        self.core.marketplace.borrow().balance(player)
    }

    fn acknowledge_receipt(&self, purchase_id: &str) -> Result<bool, ServiceError> {
        self.core
            .marketplace
            .borrow()
            .acknowledge_receipt(purchase_id)
            .map_err(service_error)
    }
}

fn receipt_table(info: &rbx_services::marketplace::ReceiptInfo) -> ServiceTable {
    let mut table = ServiceTable::new();
    table.insert_str("PurchaseId", ServiceValue::str(&info.purchase_id));
    table.insert_str("PlayerId", ServiceValue::Number(info.player_id as f64));
    table.insert_str("ProductId", ServiceValue::Number(info.product_id as f64));
    table.insert_str(
        "PlaceIdWherePurchased",
        ServiceValue::Number(info.place_id_where_purchased as f64),
    );
    table.insert_str(
        "CurrencySpent",
        ServiceValue::Number(info.currency_spent as f64),
    );
    table.insert_str(
        "CurrencyType",
        ServiceValue::Number(f64::from(info.currency_type)),
    );
    table
}

fn info_type_name(name: &str) -> InfoType {
    info_type(name).unwrap_or(InfoType::Asset)
}

/// The only network boundary: a blocking HTTP client installed only when the
/// host passed `--http-allow`.
struct RealHttpTransport;

impl std::fmt::Debug for RealHttpTransport {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("RealHttpTransport")
    }
}

impl HttpTransport for RealHttpTransport {
    fn request(
        &mut self,
        request: &rbx_services::http::HttpRequest,
    ) -> Result<rbx_services::http::TransportResponse, String> {
        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout(std::time::Duration::from_secs(u64::from(
                request.timeout_secs,
            )))
            .build();
        let mut outbound = agent.request(request.method.as_str(), &request.url);
        for header in &request.headers {
            outbound = outbound.set(&header.name, header.value.expose());
        }
        let response = if request.body.is_empty() {
            outbound.call()
        } else {
            outbound.send_bytes(&request.body)
        };
        let response = match response {
            Ok(response) => response,
            Err(ureq::Error::Status(_, response)) => response,
            Err(error) => return Err(error.to_string()),
        };
        let status = response.status();
        let status_message = response.status_text().to_owned();
        let mut headers = Vec::new();
        for name in response.headers_names() {
            let values = response.all(&name);
            if values.is_empty() {
                continue;
            }
            headers.push((name.to_ascii_lowercase(), values.join(", ")));
        }
        let mut body = Vec::new();
        use std::io::Read;
        if let Err(error) = response.into_reader().read_to_end(&mut body) {
            return Err(error.to_string());
        }
        Ok(rbx_services::http::TransportResponse {
            status,
            status_message,
            headers,
            body,
        })
    }
}
