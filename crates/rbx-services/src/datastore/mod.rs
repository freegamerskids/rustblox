//! The file-backed DataStore backend.
//!
//! The backend owns serialisation, versioning, tombstones, retention,
//! ordering, listing, read caching and request budgets. The host owns the
//! script-facing object identity and converts Luau values into [`Value`].
//!
//! Every write takes the per-file advisory lock, re-reads the document,
//! applies the change and renames a flushed temporary file over the old one.
//! `UpdateAsync` uses compare-and-set on the full key record, which is the
//! local equivalent of another server writing the same key.

pub mod budget;
pub mod file;
mod pages;
#[cfg(test)]
mod tests;

pub use pages::{
    DataStoreKeyPages, DataStoreListingPages, DataStorePages, DataStoreVersionPages, Pages,
};

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use crate::error::ServiceError;
use crate::json;
use crate::root::{DataRoot, write_atomic};
use crate::value::Value;
use budget::{
    AcquireError, BudgetPolicy, BudgetSet, CallResult, Direction, KeyWindowId, KeyWindows,
    QueueTicket, RequestType, rate_limit_ranges,
};
use file::{
    DATASTORE_FORMAT, KeyRecord, OrderedRecord, VERSION_RETENTION_MS, encode_store_value,
    metadata_from_table, utc_hour, validate_metadata, validate_ordered_value, validate_user_ids,
    version_id,
};
pub use file::{
    DataStoreFile, KeyInfo, MetadataValue, OrderedFile, SortedEntry, StoreInfo, VersionInfo,
    VersionRecord,
};

/// The maximum characters in a store name, scope or key.
pub const NAME_LIMIT: usize = 50;
/// The read-cache lifetime in milliseconds.
pub const CACHE_TTL_MS: i64 = 4_000;
/// The retention window for legacy version removal.
pub const LIST_VERSIONS_DEFAULT_PAGE: usize = 1_024;

/// Whether a call should charge the request budget itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Charge {
    /// Charge one request from the service budgets.
    #[default]
    Automatic,
    /// The host already acquired a queued ticket; do not charge again.
    Paid,
}

/// One DataStore call site, used to select the documented throttle error.
#[allow(clippy::enum_variant_names)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Method {
    GetAsync,
    GetVersionAsync,
    GetVersionAtTimeAsync,
    SetAsync,
    IncrementAsync,
    UpdateAsync,
    RemoveAsync,
    BatchGetAsync,
    GetSortedAsync,
    ListKeysAsync,
    ListVersionsAsync,
    ListDataStoresAsync,
    RemoveVersionAsync,
}

impl Method {
    fn queue_full(self) -> ServiceError {
        match self {
            Self::GetAsync => ServiceError::numeric(
                301,
                "GetAsync request dropped. Request was throttled but queue was full.",
            ),
            Self::SetAsync => ServiceError::numeric(
                302,
                "SetAsync request dropped. Request was throttled but queue was full.",
            ),
            Self::IncrementAsync => ServiceError::numeric(
                303,
                "IncrementAsync request dropped. Request was throttled but queue was full.",
            ),
            Self::UpdateAsync => ServiceError::numeric(
                304,
                "UpdateAsync request dropped. Request was throttled but queue was full.",
            ),
            Self::GetSortedAsync => ServiceError::numeric(
                305,
                "GetSorted request dropped. Request was throttled but queue was full.",
            ),
            Self::RemoveAsync => ServiceError::numeric(
                306,
                "RemoveAsync request dropped. Request was throttled but queue was full.",
            ),
            other => other.throttled(),
        }
    }

    fn throttled(self) -> ServiceError {
        match self {
            Self::GetAsync => ServiceError::numeric(
                301,
                "GetAsync request dropped. Request was throttled but queue was full.",
            ),
            Self::SetAsync => ServiceError::numeric(
                302,
                "SetAsync request dropped. Request was throttled but queue was full.",
            ),
            Self::IncrementAsync => ServiceError::numeric(
                303,
                "IncrementAsync request dropped. Request was throttled but queue was full.",
            ),
            Self::UpdateAsync => ServiceError::numeric(
                304,
                "UpdateAsync request dropped. Request was throttled but queue was full.",
            ),
            Self::GetSortedAsync => ServiceError::symbolic(
                "GetSortedThrottle",
                "GetSorted request dropped. Request was throttled.",
            ),
            Self::RemoveAsync => ServiceError::symbolic(
                "RemoveAsyncThrottle",
                "RemoveAsync request dropped. Request was throttled.",
            ),
            Self::GetVersionAsync => ServiceError::symbolic(
                "GetVersionAsyncThrottle",
                "GetVersionAsync request dropped. Request was throttled.",
            ),
            Self::GetVersionAtTimeAsync => ServiceError::symbolic(
                "GetVersionAtTimeAsyncThrottle",
                "GetVersionAtTimeAsync request dropped. Request was throttled.",
            ),
            Self::BatchGetAsync => ServiceError::numeric(
                301,
                "GetAsync request dropped. Request was throttled but queue was full.",
            ),
            Self::ListKeysAsync => ServiceError::symbolic(
                "ListKeysAsyncThrottle",
                "ListKeysAsync request dropped. Request was throttled.",
            ),
            Self::ListVersionsAsync => ServiceError::symbolic(
                "ListVersionsAsyncThrottle",
                "ListVersionsAsync request dropped. Request was throttled.",
            ),
            Self::ListDataStoresAsync => ServiceError::symbolic(
                "ListDataStoresAsyncThrottle",
                "ListDataStoresAsync request dropped. Request was throttled.",
            ),
            Self::RemoveVersionAsync => ServiceError::symbolic(
                "RemoveVersionAsyncThrottle",
                "RemoveVersionAsync request dropped. Request was throttled.",
            ),
        }
    }
}

/// Options for `GetDataStore`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DataStoreOptions {
    /// Views every scope of the store name.
    pub all_scopes: bool,
}

/// Per-read options.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DataStoreGetOptions {
    /// Whether the reading object's cache may satisfy the request.
    pub use_cache: bool,
}

impl Default for DataStoreGetOptions {
    fn default() -> Self {
        Self { use_cache: true }
    }
}

/// Per-write metadata options.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DataStoreSetOptions {
    metadata: BTreeMap<String, MetadataValue>,
}

impl DataStoreSetOptions {
    /// Creates empty options.
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces the metadata after validating it.
    pub fn set_metadata(
        &mut self,
        metadata: BTreeMap<String, MetadataValue>,
    ) -> Result<(), ServiceError> {
        validate_metadata(&metadata)?;
        self.metadata = metadata;
        Ok(())
    }

    /// Sets metadata from a model table.
    pub fn set_metadata_table(&mut self, table: &crate::value::Table) -> Result<(), ServiceError> {
        let metadata = metadata_from_table(table)?;
        self.metadata = metadata;
        Ok(())
    }

    /// The stored metadata snapshot.
    pub fn metadata(&self) -> &BTreeMap<String, MetadataValue> {
        &self.metadata
    }
}

/// Per-increment metadata options.
pub type DataStoreIncrementOptions = DataStoreSetOptions;

/// The callback result of a DataStore `UpdateAsync`.
#[derive(Debug, Clone, PartialEq)]
pub struct UpdateOutput {
    /// The value to store. Nil is allowed and stored as `null`.
    pub value: Value,
    /// User ids for the new version.
    pub user_ids: Vec<u64>,
    /// Metadata for the new version.
    pub metadata: BTreeMap<String, MetadataValue>,
}

/// What a transform callback decided.
#[derive(Debug, Clone, PartialEq)]
pub enum UpdateDecision {
    /// Store the returned value.
    Write(UpdateOutput),
    /// Cancel the write.
    Cancel,
}

/// The result of a successful `UpdateAsync` call.
#[derive(Debug, Clone, PartialEq)]
pub enum UpdateOutcome {
    /// A version was written.
    Written {
        /// The stored value (nil is represented by [`Value::Null`]).
        value: Value,
        /// The new version's key info.
        info: KeyInfo,
    },
    /// The callback returned nil; the latest key info, if any.
    Cancelled {
        /// The latest key info at the read that led to cancellation.
        info: Option<KeyInfo>,
    },
}

/// The result of an ordered-store `UpdateAsync`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrderedUpdateOutcome {
    /// A value was written.
    Written {
        /// The new integer value.
        value: i64,
    },
    /// The callback returned nil.
    Cancelled,
}

/// An ordered-store batch read result.
pub type BatchGetResult = BTreeMap<String, i64>;

/// One removed value and, for versioned stores, its key info.
#[derive(Debug, Clone, PartialEq)]
pub struct RemovedValue {
    /// The value before removal.
    pub value: Value,
    /// The removed version's info, or `None` for ordered stores.
    pub info: Option<KeyInfo>,
}

#[derive(Debug, Clone)]
struct CacheEntry {
    value: Option<(Value, KeyInfo)>,
    expires_ms: i64,
}

#[derive(Debug)]
struct ServiceInner {
    root: DataRoot,
    budgets: Mutex<BudgetSet>,
    windows: Mutex<KeyWindows>,
    conflicts: Mutex<HashMap<String, u32>>,
    budget_policy: BudgetPolicy,
}

/// The DataStore service: one data root, one set of budgets.
#[derive(Debug, Clone)]
pub struct DataStoreService {
    inner: Arc<ServiceInner>,
}

impl DataStoreService {
    /// Creates a service with the default enforced budgets and no players.
    pub fn new(root: impl Into<PathBuf>, now_ms: i64) -> Self {
        Self::with_config(root, now_ms, BudgetPolicy::Enforce, 0)
    }

    /// Creates a service with an explicit policy and player count.
    pub fn with_config(
        root: impl Into<PathBuf>,
        now_ms: i64,
        policy: BudgetPolicy,
        players: u64,
    ) -> Self {
        Self {
            inner: Arc::new(ServiceInner {
                root: DataRoot::new(root),
                budgets: Mutex::new(BudgetSet::new(policy, players, now_ms)),
                windows: Mutex::new(KeyWindows::new()),
                conflicts: Mutex::new(HashMap::new()),
                budget_policy: policy,
            }),
        }
    }

    /// The data root.
    pub fn root(&self) -> &DataRoot {
        &self.inner.root
    }

    /// The budget policy.
    pub fn budget_policy(&self) -> BudgetPolicy {
        self.inner.budget_policy
    }

    /// Changes the player count used by rate formulas.
    pub fn set_player_count(&self, players: u64, now_ms: i64) {
        let mut budgets = self.budgets();
        budgets.set_player_count(players);
        budgets.refresh(now_ms);
    }

    /// Refills budgets and services queued requests at `now_ms`.
    pub fn service_queues(&self, now_ms: i64) {
        self.budgets().refresh(now_ms);
    }

    /// The reported budget for a request family.
    pub fn request_budget(&self, now_ms: i64, request: RequestType) -> u64 {
        self.budgets().budget_for(now_ms, request)
    }

    /// The reported budget for the legacy `UpdateAsync` type.
    pub fn update_budget(&self, now_ms: i64, ordered: bool) -> u64 {
        self.budgets().update_budget_for(now_ms, ordered)
    }

    /// The reported budget for a reflected or legacy request-type name.
    ///
    /// `UpdateAsync` and `OnUpdate` report the smaller of the standard or
    /// ordered read and write budgets; every other accepted name maps through
    /// [`RequestType::from_legacy_name`].
    pub fn budget_for_name(&self, now_ms: i64, name: &str, ordered: bool) -> Option<u64> {
        match name {
            "UpdateAsync" | "OnUpdate" => Some(self.update_budget(now_ms, ordered)),
            other => RequestType::from_legacy_name(other)
                .map(|request| self.request_budget(now_ms, request)),
        }
    }

    /// The number of currently queued requests.
    pub fn queued_count(&self) -> usize {
        self.budgets().queued_count()
    }

    /// Implements `SetRateLimitForRequestType`.
    pub fn set_rate_limit(
        &self,
        now_ms: i64,
        request_type: &str,
        base_limit: u64,
        per_player_limit: u64,
    ) -> Result<(), ServiceError> {
        if matches!(request_type, "UpdateAsync" | "OnUpdate") {
            return Err(ServiceError::symbolic(
                "SetRateLimitForRequestType",
                format!("cannot configure {request_type}."),
            ));
        }
        let Some(((base_min, base_max), (player_min, player_max))) =
            rate_limit_ranges(request_type)
        else {
            return Err(ServiceError::symbolic(
                "SetRateLimitForRequestType",
                "unknown request type.",
            ));
        };
        if !(base_min..=base_max).contains(&base_limit)
            || !(player_min..=player_max).contains(&per_player_limit)
        {
            return Err(ServiceError::symbolic(
                "SetRateLimitForRequestType",
                "value is out of range.",
            ));
        }
        let Some(request) = RequestType::from_legacy_name(request_type) else {
            return Err(ServiceError::symbolic(
                "SetRateLimitForRequestType",
                "unknown request type.",
            ));
        };
        let mut budgets = self.budgets();
        budgets.set_limits(request, base_limit, per_player_limit);
        budgets.refresh(now_ms);
        Ok(())
    }

    /// Test hook: make the next `count` compare-and-set commits for `key`
    /// conflict after writing `<attempt>-external` to the backend.
    pub fn force_datastore_conflicts(&self, key: &str, count: u32) {
        self.inner
            .conflicts
            .lock()
            .expect("conflict hook")
            .insert(key.to_owned(), count);
    }

    /// Opens a standard data store.
    pub fn get_data_store(
        &self,
        name: &str,
        scope: &str,
        options: DataStoreOptions,
    ) -> Result<DataStore, ServiceError> {
        validate_store_name(name)?;
        validate_scope(scope)?;
        if options.all_scopes && !scope.is_empty() {
            return Err(ServiceError::symbolic(
                "DataStoreOptions",
                "AllScopes requires an empty scope.",
            ));
        }
        Ok(DataStore {
            service: self.clone(),
            name: name.to_owned(),
            scope: scope.to_owned(),
            all_scopes: options.all_scopes,
            cache: HashMap::new(),
        })
    }

    /// Opens the fixed global data store (`Name = "Global"`, scope `u`).
    pub fn get_global_data_store(&self) -> DataStore {
        DataStore {
            service: self.clone(),
            name: "Global".to_owned(),
            scope: "u".to_owned(),
            all_scopes: false,
            cache: HashMap::new(),
        }
    }

    /// Opens an ordered data store.
    pub fn get_ordered_data_store(
        &self,
        name: &str,
        scope: &str,
    ) -> Result<OrderedDataStore, ServiceError> {
        validate_store_name(name)?;
        validate_scope(scope)?;
        Ok(OrderedDataStore {
            service: self.clone(),
            name: name.to_owned(),
            scope: scope.to_owned(),
        })
    }

    /// Lists data stores. `page_size` 0 means 32.
    pub fn list_data_stores(
        &self,
        now_ms: i64,
        prefix: &str,
        page_size: u32,
        cursor: Option<&str>,
        charge: Charge,
    ) -> Result<CallResult<DataStoreListingPages>, ServiceError> {
        let page_size = normalize_page_size(page_size, 32, 100)?;
        if let Some(ticket) = acquire(
            &self.inner,
            now_ms,
            RequestType::StandardList,
            1,
            charge,
            Method::ListDataStoresAsync,
        )? {
            return Ok(CallResult::Queued(ticket));
        }
        let mut stores = Vec::new();
        let directory = self.inner.root.datastores_dir();
        for name_dir in self
            .inner
            .root
            .list_names("datastores")
            .map_err(|error| ServiceError::symbolic("InternalServerError", error.to_string()))?
        {
            let relative_dir = name_dir.clone();
            let entries = match std::fs::read_dir(directory.join(&relative_dir)) {
                Ok(entries) => entries,
                Err(_) => continue,
            };
            for entry in entries.flatten() {
                let file_name = entry.file_name();
                let Some(file_name) = file_name.to_str() else {
                    continue;
                };
                if file_name.ends_with(".lock") || file_name.ends_with(".tmp") {
                    continue;
                }
                let relative = format!("datastores/{relative_dir}/{file_name}");
                let Some(loaded) = load_any(&self.inner.root, &relative)? else {
                    continue;
                };
                let (name, scope, created_ms, updated_ms, live) = match loaded {
                    Loaded::Data(file) => (
                        file.name.clone(),
                        file.scope.clone(),
                        file.created_ms,
                        file.updated_ms,
                        file.has_live_records(now_ms),
                    ),
                    Loaded::Ordered(file) => (
                        file.name.clone(),
                        file.scope.clone(),
                        file.created_ms,
                        file.updated_ms,
                        file.keys.values().any(|record| record.updated_ms != 0),
                    ),
                };
                if !live || !name.starts_with(prefix) {
                    continue;
                }
                stores.push(StoreInfo {
                    name,
                    scope,
                    created_ms,
                    updated_ms,
                });
            }
        }
        stores.sort_by(|left, right| {
            left.name
                .as_bytes()
                .cmp(right.name.as_bytes())
                .then_with(|| left.scope.as_bytes().cmp(right.scope.as_bytes()))
        });
        let (offset, count) = parse_cursor(cursor, stores.len())?;
        let pages = paginate(&stores, page_size, offset, count)?;
        Ok(CallResult::Ready(DataStoreListingPages::new(pages)))
    }

    fn budgets(&self) -> MutexGuard<'_, BudgetSet> {
        self.inner.budgets.lock().expect("budget mutex")
    }

    fn windows(&self) -> MutexGuard<'_, KeyWindows> {
        self.inner.windows.lock().expect("window mutex")
    }

    fn take_conflict(&self, key: &str) -> bool {
        let mut hooks = self.inner.conflicts.lock().expect("conflict hook");
        match hooks.get_mut(key) {
            Some(remaining) if *remaining > 0 => {
                *remaining -= 1;
                true
            }
            _ => false,
        }
    }
}

fn validate_store_name(name: &str) -> Result<(), ServiceError> {
    if name.is_empty() {
        return Err(ServiceError::symbolic(
            "DataStoreNameEmpty",
            "Data store name can't be empty.",
        ));
    }
    if name.chars().count() > NAME_LIMIT {
        return Err(ServiceError::symbolic(
            "DataStoreNameLimit",
            "Data store name exceeds the 50 character limit.",
        ));
    }
    Ok(())
}

fn validate_scope(scope: &str) -> Result<(), ServiceError> {
    if scope.chars().count() > NAME_LIMIT {
        return Err(ServiceError::symbolic(
            "ScopeLimit",
            "Scope exceeds the 50 character limit.",
        ));
    }
    Ok(())
}

fn validate_key(key: &str) -> Result<(), ServiceError> {
    if key.is_empty() {
        return Err(ServiceError::numeric(101, "Key name can't be empty."));
    }
    if key.chars().count() > NAME_LIMIT {
        return Err(ServiceError::numeric(
            102,
            "Key name exceeds the 50 character limit.",
        ));
    }
    Ok(())
}

fn check_key_throttle(method: Method) -> ServiceError {
    let _ = method;
    ServiceError::symbolic(
        "KeyThrottled",
        "The request rate exceeds the allowed maximum for the key.",
    )
}

fn normalize_page_size(value: u32, default: usize, max: usize) -> Result<usize, ServiceError> {
    if value == 0 {
        return Ok(default);
    }
    let value = value as usize;
    if value > max {
        return Err(ServiceError::numeric(
            106,
            "PageSize must be within a predefined range.",
        ));
    }
    Ok(value)
}

fn parse_cursor(cursor: Option<&str>, length: usize) -> Result<(usize, usize), ServiceError> {
    let Some(cursor) = cursor.filter(|cursor| !cursor.is_empty()) else {
        return Ok((0, 0));
    };
    let invalid = || {
        ServiceError::symbolic(
            "InvalidExclusiveStartKey",
            "The provided exclusive start key is not valid.",
        )
    };
    let Some(rest) = cursor.strip_prefix("c1:") else {
        return Err(invalid());
    };
    let Some((offset, count)) = rest.split_once(':') else {
        return Err(invalid());
    };
    let offset: usize = offset.parse().map_err(|_| invalid())?;
    let count: usize = count.parse().map_err(|_| invalid())?;
    if offset > length || count > offset {
        return Err(invalid());
    }
    Ok((offset, count))
}

fn paginate<T: Clone>(
    items: &[T],
    page_size: usize,
    offset: usize,
    returned: usize,
) -> Result<Vec<(Vec<T>, String)>, ServiceError> {
    if offset > items.len() {
        return Err(ServiceError::symbolic(
            "InvalidExclusiveStartKey",
            "The provided exclusive start key is not valid.",
        ));
    }
    if items.is_empty() {
        return Ok(vec![(Vec::new(), format!("c1:{offset}:{returned}"))]);
    }
    let mut pages = Vec::new();
    let mut start = offset;
    let mut count = returned;
    loop {
        let end = (start + page_size).min(items.len());
        let page: Vec<T> = items[start..end].to_vec();
        let cursor = format!("c1:{end}:{}", count + page.len());
        count += page.len();
        pages.push((page, cursor));
        if end == items.len() {
            break;
        }
        start = end;
    }
    Ok(pages)
}

fn acquire(
    inner: &ServiceInner,
    now_ms: i64,
    request: RequestType,
    units: u64,
    charge: Charge,
    method: Method,
) -> Result<Option<QueueTicket>, ServiceError> {
    if charge == Charge::Paid || inner.budget_policy == BudgetPolicy::Off {
        return Ok(None);
    }
    let mut budgets = inner.budgets.lock().expect("budget mutex");
    match budgets.request(now_ms, request, units) {
        Ok(CallResult::Ready(())) => Ok(None),
        Ok(CallResult::Queued(ticket)) => Ok(Some(ticket)),
        Err(AcquireError::QueueFull) => Err(method.queue_full()),
        Err(AcquireError::NoQueue) => Err(method.throttled()),
    }
}

fn acquire_update(
    inner: &ServiceInner,
    now_ms: i64,
    ordered: bool,
    charge: Charge,
) -> Result<Option<QueueTicket>, ServiceError> {
    if charge == Charge::Paid || inner.budget_policy == BudgetPolicy::Off {
        return Ok(None);
    }
    let mut budgets = inner.budgets.lock().expect("budget mutex");
    match budgets.request_update(now_ms, ordered) {
        Ok(CallResult::Ready(())) => Ok(None),
        Ok(CallResult::Queued(ticket)) => Ok(Some(ticket)),
        Err(AcquireError::QueueFull) => Err(Method::UpdateAsync.queue_full()),
        Err(AcquireError::NoQueue) => Err(Method::UpdateAsync.throttled()),
    }
}

fn store_relative(name: &str, scope: &str) -> String {
    format!(
        "datastores/{}/{}.json",
        crate::path::percent_encode(name),
        crate::path::percent_encode(scope)
    )
}

enum Loaded {
    Data(DataStoreFile),
    Ordered(OrderedFile),
}

fn probe(bytes: &[u8]) -> Result<(u32, bool), ServiceError> {
    #[derive(serde::Deserialize)]
    struct Probe {
        format: u32,
        #[serde(default)]
        ordered: bool,
    }
    let probe: Probe =
        serde_json::from_slice(bytes).map_err(|_| ServiceError::corrupt_backend())?;
    Ok((probe.format, probe.ordered))
}

fn load_any(root: &DataRoot, relative: &str) -> Result<Option<Loaded>, ServiceError> {
    let Some(bytes) = root
        .read_bytes(relative)
        .map_err(|error| ServiceError::symbolic("InternalServerError", error.to_string()))?
    else {
        return Ok(None);
    };
    let (format, ordered) = probe(&bytes)?;
    if format != DATASTORE_FORMAT {
        return Err(ServiceError::corrupt_backend());
    }
    if ordered {
        let file: OrderedFile =
            serde_json::from_slice(&bytes).map_err(|_| ServiceError::corrupt_backend())?;
        Ok(Some(Loaded::Ordered(file)))
    } else {
        let file: DataStoreFile =
            serde_json::from_slice(&bytes).map_err(|_| ServiceError::corrupt_backend())?;
        Ok(Some(Loaded::Data(file)))
    }
}

fn load_data(
    root: &DataRoot,
    name: &str,
    scope: &str,
    now_ms: i64,
) -> Result<Option<DataStoreFile>, ServiceError> {
    let relative = store_relative(name, scope);
    match load_any(root, &relative)? {
        None => Ok(None),
        Some(Loaded::Ordered(_)) => Err(ServiceError::corrupt_backend()),
        Some(Loaded::Data(mut file)) => {
            file.validate(name, scope)?;
            file.prune(now_ms);
            Ok(Some(file))
        }
    }
}

fn load_ordered(
    root: &DataRoot,
    name: &str,
    scope: &str,
) -> Result<Option<OrderedFile>, ServiceError> {
    let relative = store_relative(name, scope);
    match load_any(root, &relative)? {
        None => Ok(None),
        Some(Loaded::Data(_)) => Err(ServiceError::corrupt_backend()),
        Some(Loaded::Ordered(file)) => {
            file.validate(name, scope)?;
            Ok(Some(file))
        }
    }
}

/// Applies a versioned write and returns the new version and info.
fn apply_versioned_write(
    file: &mut DataStoreFile,
    now_ms: i64,
    key: &str,
    value_json: String,
    user_ids: Vec<u64>,
    metadata: BTreeMap<String, MetadataValue>,
) -> (String, KeyInfo) {
    file.updated_ms = now_ms;
    let record = file.keys.entry(key.to_owned()).or_default();
    record.prune(now_ms);
    let same_hour_live = record
        .latest(now_ms)
        .filter(|version| !version.deleted && utc_hour(version.created_ms) == utc_hour(now_ms))
        .map(|version| version.version.clone());
    if let Some(latest_id) = same_hour_live
        && let Some(version) = record
            .versions
            .iter_mut()
            .find(|version| version.version == latest_id)
    {
        version.value_json = value_json;
        version.user_ids = user_ids;
        version.metadata = metadata;
        version.updated_ms = now_ms;
        return (version.version.clone(), version.key_info());
    }
    if let Some(previous_id) = record.latest_version.clone()
        && let Some(previous) = record
            .versions
            .iter_mut()
            .find(|version| version.version == previous_id)
        && !previous.expired(now_ms)
    {
        previous.superseded_ms = Some(now_ms);
        if !previous.deleted {
            previous.expires_ms = Some(now_ms.saturating_add(VERSION_RETENTION_MS));
        }
    }
    let sequence = record.next_version_seq.max(1);
    record.next_version_seq = sequence.saturating_add(1);
    let id = version_id(sequence, now_ms);
    let version = VersionRecord {
        version: id.clone(),
        created_ms: now_ms,
        updated_ms: now_ms,
        superseded_ms: None,
        deleted: false,
        value_json,
        user_ids,
        metadata,
        expires_ms: None,
    };
    let info = version.key_info();
    record.versions.push(version);
    record.latest_version = Some(id.clone());
    (id, info)
}

/// Applies a tombstone and returns the previous value and info.
fn apply_tombstone(
    file: &mut DataStoreFile,
    now_ms: i64,
    key: &str,
) -> Result<Option<(Value, KeyInfo)>, ServiceError> {
    let record = file.keys.entry(key.to_owned()).or_default();
    let changed = record.prune(now_ms);
    let Some(latest) = record.latest(now_ms).cloned() else {
        if changed {
            file.updated_ms = now_ms;
        }
        return Ok(None);
    };
    if latest.deleted {
        if changed {
            file.updated_ms = now_ms;
        }
        return Ok(None);
    }
    let old_value = latest.value()?;
    let old_info = latest.key_info();
    if let Some(previous) = record
        .versions
        .iter_mut()
        .find(|version| version.version == latest.version)
    {
        previous.superseded_ms = Some(now_ms);
        previous.expires_ms = Some(now_ms.saturating_add(VERSION_RETENTION_MS));
    }
    let sequence = record.next_version_seq.max(1);
    record.next_version_seq = sequence.saturating_add(1);
    let id = version_id(sequence, now_ms);
    record.versions.push(VersionRecord {
        version: id.clone(),
        created_ms: now_ms,
        updated_ms: now_ms,
        superseded_ms: None,
        deleted: true,
        value_json: "null".to_owned(),
        user_ids: Vec::new(),
        metadata: BTreeMap::new(),
        expires_ms: Some(now_ms.saturating_add(VERSION_RETENTION_MS)),
    });
    record.latest_version = Some(id);
    file.updated_ms = now_ms;
    Ok(Some((old_value, old_info)))
}

fn key_window(name: &str, scope: &str, key: &str) -> KeyWindowId {
    KeyWindowId {
        name: name.to_owned(),
        scope: scope.to_owned(),
        key: key.to_owned(),
    }
}

fn json_size(value_json: &str) -> u64 {
    value_json.len() as u64
}

fn write_error(error: std::io::Error) -> ServiceError {
    ServiceError::symbolic("InternalServerError", error.to_string())
}

fn with_data_file<R>(
    service: &DataStoreService,
    name: &str,
    scope: &str,
    now_ms: i64,
    update: impl FnOnce(&mut DataStoreFile) -> Result<(R, bool), ServiceError>,
) -> Result<R, ServiceError> {
    let relative = store_relative(name, scope);
    let root = service.inner.root.clone();
    root.with_lock(&relative, || {
        let mut file = match root.read_bytes(&relative).map_err(write_error)? {
            Some(bytes) => {
                let (format, ordered) = probe(&bytes)?;
                if format != DATASTORE_FORMAT || ordered {
                    return Err(ServiceError::corrupt_backend());
                }
                let mut file: DataStoreFile =
                    serde_json::from_slice(&bytes).map_err(|_| ServiceError::corrupt_backend())?;
                file.validate(name, scope)?;
                if file.name.is_empty() {
                    file.name = name.to_owned();
                }
                if file.scope.is_empty() {
                    file.scope = scope.to_owned();
                }
                file
            }
            None => DataStoreFile::new(name, scope, now_ms),
        };
        file.prune(now_ms);
        let (result, dirty) = update(&mut file)?;
        if dirty {
            let bytes = serde_json::to_vec(&file).map_err(|_| ServiceError::internal())?;
            write_atomic(&root.join(&relative), &bytes).map_err(write_error)?;
        }
        Ok(result)
    })
}

fn with_ordered_file<R>(
    service: &DataStoreService,
    name: &str,
    scope: &str,
    now_ms: i64,
    update: impl FnOnce(&mut OrderedFile) -> Result<(R, bool), ServiceError>,
) -> Result<R, ServiceError> {
    let relative = store_relative(name, scope);
    let root = service.inner.root.clone();
    root.with_lock(&relative, || {
        let mut file = match root.read_bytes(&relative).map_err(write_error)? {
            Some(bytes) => {
                let (format, ordered) = probe(&bytes)?;
                if format != DATASTORE_FORMAT || !ordered {
                    return Err(ServiceError::corrupt_backend());
                }
                let mut file: OrderedFile =
                    serde_json::from_slice(&bytes).map_err(|_| ServiceError::corrupt_backend())?;
                file.validate(name, scope)?;
                if file.name.is_empty() {
                    file.name = name.to_owned();
                }
                if file.scope.is_empty() {
                    file.scope = scope.to_owned();
                }
                file
            }
            None => OrderedFile::new(name, scope, now_ms),
        };
        let (result, dirty) = update(&mut file)?;
        if dirty {
            let bytes = serde_json::to_vec(&file).map_err(|_| ServiceError::internal())?;
            write_atomic(&root.join(&relative), &bytes).map_err(write_error)?;
        }
        Ok(result)
    })
}

/// One standard data-store object.
///
/// The host owns object identity; this handle owns the object's read cache.
#[derive(Debug, Clone)]
pub struct DataStore {
    service: DataStoreService,
    name: String,
    scope: String,
    all_scopes: bool,
    cache: HashMap<String, CacheEntry>,
}

impl DataStore {
    /// The requested store name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The store scope (empty for an `AllScopes` view).
    pub fn scope(&self) -> &str {
        &self.scope
    }

    /// Whether this is an `AllScopes` view.
    pub fn all_scopes(&self) -> bool {
        self.all_scopes
    }

    fn resolve_key(&self, key: &str) -> Result<(String, String, String), ServiceError> {
        if self.all_scopes {
            let Some((scope, key)) = crate::path::split_all_scopes_key(key) else {
                return Err(ServiceError::symbolic(
                    "DataStoreOptions",
                    "AllScopes keys must be \"<scope>/<key>\".",
                ));
            };
            if scope.chars().count() > NAME_LIMIT {
                return Err(ServiceError::symbolic(
                    "ScopeLimit",
                    "Scope exceeds the 50 character limit.",
                ));
            }
            validate_key(key)?;
            Ok((scope.to_owned(), key.to_owned(), format!("{scope}/{key}")))
        } else {
            validate_key(key)?;
            Ok((self.scope.clone(), key.to_owned(), key.to_owned()))
        }
    }

    fn cache_lookup(&mut self, cache_key: &str, now_ms: i64) -> Option<Option<(Value, KeyInfo)>> {
        let expired = match self.cache.get(cache_key) {
            Some(entry) => entry.expires_ms <= now_ms,
            None => false,
        };
        if expired {
            self.cache.remove(cache_key);
            return None;
        }
        self.cache.get(cache_key).map(|entry| entry.value.clone())
    }

    fn cache_put(&mut self, cache_key: String, value: Option<(Value, KeyInfo)>, now_ms: i64) {
        self.cache.insert(
            cache_key,
            CacheEntry {
                value,
                expires_ms: now_ms.saturating_add(CACHE_TTL_MS),
            },
        );
    }

    /// `GetAsync`. A stored nil is `Some((Value::Null, info))`; a missing or
    /// deleted key is `None`.
    pub fn get_async(
        &mut self,
        now_ms: i64,
        key: &str,
        options: DataStoreGetOptions,
        charge: Charge,
    ) -> Result<CallResult<Option<(Value, KeyInfo)>>, ServiceError> {
        let (scope, resolved, cache_key) = self.resolve_key(key)?;
        if options.use_cache
            && let Some(value) = self.cache_lookup(&cache_key, now_ms)
        {
            return Ok(CallResult::Ready(value));
        }
        if let Some(ticket) = acquire(
            &self.service.inner,
            now_ms,
            RequestType::StandardRead,
            1,
            charge,
            Method::GetAsync,
        )? {
            return Ok(CallResult::Queued(ticket));
        }
        let file = load_data(&self.service.inner.root, &self.name, &scope, now_ms)?;
        let record = file.as_ref().and_then(|file| file.keys.get(&resolved));
        let latest = record.and_then(|record| record.latest(now_ms));
        let read_size = latest.map_or(0, |version| json_size(&version.value_json));
        if self
            .service
            .windows()
            .charge(
                now_ms,
                &key_window(&self.name, &scope, &resolved),
                Direction::Read,
                read_size,
                self.service.inner.budget_policy == BudgetPolicy::Enforce,
            )
            .is_err()
        {
            return Err(check_key_throttle(Method::GetAsync));
        }
        let result = match latest {
            None => None,
            Some(version) if version.deleted => None,
            Some(version) => Some((version.value()?, version.key_info())),
        };
        if result.is_some() {
            self.cache_put(cache_key, result.clone(), now_ms);
        } else {
            self.cache.remove(&cache_key);
        }
        Ok(CallResult::Ready(result))
    }

    /// `SetAsync`. Returns the version identifier.
    pub fn set_async(
        &mut self,
        now_ms: i64,
        key: &str,
        value: &Value,
        user_ids: &[u64],
        options: &DataStoreSetOptions,
        charge: Charge,
    ) -> Result<CallResult<String>, ServiceError> {
        let (scope, resolved, cache_key) = self.resolve_key(key)?;
        validate_user_ids(user_ids)?;
        validate_metadata(options.metadata())?;
        let value_json = encode_store_value(value)?;
        if let Some(ticket) = acquire(
            &self.service.inner,
            now_ms,
            RequestType::StandardWrite,
            1,
            charge,
            Method::SetAsync,
        )? {
            return Ok(CallResult::Queued(ticket));
        }
        self.service
            .windows()
            .charge(
                now_ms,
                &key_window(&self.name, &scope, &resolved),
                Direction::Write,
                json_size(&value_json),
                self.service.inner.budget_policy == BudgetPolicy::Enforce,
            )
            .map_err(|_| check_key_throttle(Method::SetAsync))?;
        let metadata = options.metadata().clone();
        let user_ids = user_ids.to_vec();
        let (id, info) = with_data_file(&self.service, &self.name, &scope, now_ms, |file| {
            let (id, info) =
                apply_versioned_write(file, now_ms, &resolved, value_json, user_ids, metadata);
            Ok(((id, info), true))
        })?;
        self.cache_put(cache_key, Some((value.clone(), info)), now_ms);
        Ok(CallResult::Ready(id))
    }

    /// `IncrementAsync`. The delta must be integral.
    pub fn increment_async(
        &mut self,
        now_ms: i64,
        key: &str,
        delta: f64,
        user_ids: &[u64],
        options: &DataStoreIncrementOptions,
        charge: Charge,
    ) -> Result<CallResult<f64>, ServiceError> {
        if !delta.is_finite() || delta.fract() != 0.0 {
            return Err(ServiceError::numeric(106, "Delta must be an integer."));
        }
        let (scope, resolved, cache_key) = self.resolve_key(key)?;
        validate_user_ids(user_ids)?;
        validate_metadata(options.metadata())?;
        if let Some(ticket) = acquire(
            &self.service.inner,
            now_ms,
            RequestType::StandardWrite,
            1,
            charge,
            Method::IncrementAsync,
        )? {
            return Ok(CallResult::Queued(ticket));
        }
        let metadata = options.metadata().clone();
        let user_ids = user_ids.to_vec();
        let result = with_data_file(&self.service, &self.name, &scope, now_ms, |file| {
            let record = file.keys.entry(resolved.clone()).or_default();
            record.prune(now_ms);
            let current = match record.latest(now_ms) {
                None => 0.0,
                Some(version) if version.deleted => 0.0,
                Some(version) => match version.value()? {
                    Value::Null => 0.0,
                    Value::Number(number) if number.is_finite() => {
                        if number.fract() != 0.0 {
                            return Err(ServiceError::numeric(
                                103,
                                "Can't increment a non-integer value.",
                            ));
                        }
                        number
                    }
                    Value::Number(_) => {
                        return Err(ServiceError::numeric(
                            103,
                            "Can't increment a non-number value.",
                        ));
                    }
                    _ => {
                        return Err(ServiceError::numeric(
                            103,
                            "Can't increment a non-number value.",
                        ));
                    }
                },
            };
            let new_value = current + delta;
            if !new_value.is_finite()
                || new_value.fract() != 0.0
                || new_value.abs() > file::MAX_EXACT_INTEGER
            {
                return Err(ServiceError::numeric(
                    104,
                    "Can't store number in DataStore.",
                ));
            }
            let value_json =
                json::encode(&Value::Number(new_value)).expect("finite number encoding");
            self.service
                .windows()
                .charge(
                    now_ms,
                    &key_window(&self.name, &scope, &resolved),
                    Direction::Write,
                    json_size(&value_json),
                    self.service.inner.budget_policy == BudgetPolicy::Enforce,
                )
                .map_err(|_| check_key_throttle(Method::IncrementAsync))?;
            let metadata = metadata.clone();
            let user_ids = user_ids.clone();
            let (_, info) =
                apply_versioned_write(file, now_ms, &resolved, value_json, user_ids, metadata);
            Ok(((new_value, info), true))
        })?;
        let (new_value, info) = result;
        self.cache_put(cache_key, Some((Value::Number(new_value), info)), now_ms);
        Ok(CallResult::Ready(new_value))
    }

    /// `RemoveAsync`. Returns the old value when the key was live.
    pub fn remove_async(
        &mut self,
        now_ms: i64,
        key: &str,
        charge: Charge,
    ) -> Result<CallResult<Option<RemovedValue>>, ServiceError> {
        let (scope, resolved, cache_key) = self.resolve_key(key)?;
        if let Some(ticket) = acquire(
            &self.service.inner,
            now_ms,
            RequestType::StandardRemove,
            1,
            charge,
            Method::RemoveAsync,
        )? {
            return Ok(CallResult::Queued(ticket));
        }
        let result = with_data_file(&self.service, &self.name, &scope, now_ms, |file| {
            let size = file
                .keys
                .get(&resolved)
                .and_then(|record| record.latest(now_ms))
                .filter(|version| !version.deleted)
                .map_or(0, |version| json_size(&version.value_json));
            // The size check runs before the tombstone is written; a denied
            // request changes nothing.
            let service = &self.service;
            service
                .windows()
                .charge(
                    now_ms,
                    &key_window(&self.name, &scope, &resolved),
                    Direction::Write,
                    size,
                    service.inner.budget_policy == BudgetPolicy::Enforce,
                )
                .map_err(|_| check_key_throttle(Method::RemoveAsync))?;
            let old = apply_tombstone(file, now_ms, &resolved)?;
            let dirty = old.is_some();
            Ok((
                old.map(|(value, info)| RemovedValue {
                    value,
                    info: Some(info),
                }),
                dirty,
            ))
        })?;
        self.cache.remove(&cache_key);
        Ok(CallResult::Ready(result))
    }

    /// `UpdateAsync` with a host-supplied transform.
    ///
    /// The callback is invoked up to 20 times. It must not yield; the host's
    /// Luau wrapper is responsible for reporting the documented 104 error and
    /// returning it here without a write.
    pub fn update_async<F>(
        &mut self,
        now_ms: i64,
        key: &str,
        mut transform: F,
        charge: Charge,
    ) -> Result<CallResult<UpdateOutcome>, ServiceError>
    where
        F: FnMut(Option<&Value>, Option<&KeyInfo>) -> Result<UpdateDecision, ServiceError>,
    {
        let (scope, resolved, cache_key) = self.resolve_key(key)?;
        if let Some(ticket) = acquire_update(&self.service.inner, now_ms, false, charge)? {
            return Ok(CallResult::Queued(ticket));
        }
        let mut read_charged = false;
        let mut write_charged = false;
        for attempt in 1..=20u32 {
            let snapshot = read_snapshot(&self.service, &self.name, &scope, &resolved, now_ms)?;
            if !read_charged {
                self.service
                    .windows()
                    .charge(
                        now_ms,
                        &key_window(&self.name, &scope, &resolved),
                        Direction::Read,
                        snapshot.read_size,
                        self.service.inner.budget_policy == BudgetPolicy::Enforce,
                    )
                    .map_err(|_| check_key_throttle(Method::UpdateAsync))?;
                read_charged = true;
            }
            match transform(snapshot.value.as_ref(), snapshot.info.as_ref())? {
                UpdateDecision::Cancel => {
                    if self.service.inner.budget_policy == BudgetPolicy::Enforce {
                        self.service.budgets().refund(RequestType::StandardWrite, 1);
                    }
                    return Ok(CallResult::Ready(UpdateOutcome::Cancelled {
                        info: snapshot.cancel_info,
                    }));
                }
                UpdateDecision::Write(output) => {
                    validate_user_ids(&output.user_ids)?;
                    validate_metadata(&output.metadata)?;
                    let value_json = encode_store_value(&output.value)?;
                    if !write_charged {
                        self.service
                            .windows()
                            .charge(
                                now_ms,
                                &key_window(&self.name, &scope, &resolved),
                                Direction::Write,
                                json_size(&value_json),
                                self.service.inner.budget_policy == BudgetPolicy::Enforce,
                            )
                            .map_err(|_| check_key_throttle(Method::UpdateAsync))?;
                        write_charged = true;
                    }
                    if self.service.take_conflict(&resolved) {
                        let external =
                            json::encode(&Value::str(&format!("v{}-external", attempt + 1)))
                                .expect("string encoding");
                        hostile_write(
                            &self.service,
                            &self.name,
                            &scope,
                            &resolved,
                            external,
                            now_ms,
                        )?;
                        continue;
                    }
                    let committed = cas_write(
                        &self.service,
                        &self.name,
                        &scope,
                        now_ms,
                        &resolved,
                        snapshot.record.as_ref(),
                        value_json,
                        output.user_ids,
                        output.metadata,
                    )?;
                    if let Some(info) = committed {
                        self.cache_put(
                            cache_key,
                            Some((output.value.clone(), info.clone())),
                            now_ms,
                        );
                        return Ok(CallResult::Ready(UpdateOutcome::Written {
                            value: output.value,
                            info,
                        }));
                    }
                }
            }
        }
        Err(ServiceError::symbolic(
            "UpdateAsyncConflict",
            "Exceeded maximum number of retries.",
        ))
    }

    /// `GetVersionAsync`. A tombstone returns `Value::Null` with its info.
    pub fn get_version_async(
        &self,
        now_ms: i64,
        key: &str,
        version: &str,
        charge: Charge,
    ) -> Result<CallResult<Option<(Value, KeyInfo)>>, ServiceError> {
        let (scope, resolved, _) = self.resolve_key(key)?;
        if let Some(ticket) = acquire(
            &self.service.inner,
            now_ms,
            RequestType::StandardRead,
            1,
            charge,
            Method::GetVersionAsync,
        )? {
            return Ok(CallResult::Queued(ticket));
        }
        let file = load_data(&self.service.inner.root, &self.name, &scope, now_ms)?;
        let record = file.as_ref().and_then(|file| file.keys.get(&resolved));
        let found = record
            .and_then(|record| record.versions.iter().find(|item| item.version == version))
            .filter(|item| !item.expired(now_ms));
        let size = found.map_or(0, |item| json_size(&item.value_json));
        self.service
            .windows()
            .charge(
                now_ms,
                &key_window(&self.name, &scope, &resolved),
                Direction::Read,
                size,
                self.service.inner.budget_policy == BudgetPolicy::Enforce,
            )
            .map_err(|_| check_key_throttle(Method::GetVersionAsync))?;
        let result = match found {
            None => None,
            Some(item) if item.deleted => Some((Value::Null, item.key_info())),
            Some(item) => Some((item.value()?, item.key_info())),
        };
        Ok(CallResult::Ready(result))
    }

    /// `GetVersionAtTimeAsync`.
    pub fn get_version_at_time_async(
        &self,
        now_ms: i64,
        key: &str,
        timestamp_ms: i64,
        charge: Charge,
    ) -> Result<CallResult<Option<(Value, KeyInfo)>>, ServiceError> {
        if timestamp_ms <= 0 || timestamp_ms > now_ms.saturating_add(600_000) {
            return Err(ServiceError::symbolic(
                "InvalidTimestamp",
                "Timestamp must be positive and not more than ten minutes in the future.",
            ));
        }
        let (scope, resolved, _) = self.resolve_key(key)?;
        if let Some(ticket) = acquire(
            &self.service.inner,
            now_ms,
            RequestType::StandardRead,
            1,
            charge,
            Method::GetVersionAtTimeAsync,
        )? {
            return Ok(CallResult::Queued(ticket));
        }
        let file = load_data(&self.service.inner.root, &self.name, &scope, now_ms)?;
        let found = file
            .as_ref()
            .and_then(|file| file.keys.get(&resolved))
            .and_then(|record| {
                record.versions.iter().find(|version| {
                    !version.expired(now_ms)
                        && version.created_ms <= timestamp_ms
                        && version
                            .superseded_ms
                            .is_none_or(|superseded| superseded > timestamp_ms)
                })
            });
        let size = found.map_or(0, |item| json_size(&item.value_json));
        self.service
            .windows()
            .charge(
                now_ms,
                &key_window(&self.name, &scope, &resolved),
                Direction::Read,
                size,
                self.service.inner.budget_policy == BudgetPolicy::Enforce,
            )
            .map_err(|_| check_key_throttle(Method::GetVersionAtTimeAsync))?;
        let result = match found {
            None => None,
            Some(item) if item.deleted => Some((Value::Null, item.key_info())),
            Some(item) => Some((item.value()?, item.key_info())),
        };
        Ok(CallResult::Ready(result))
    }

    /// `ListKeysAsync`.
    pub fn list_keys_async(
        &self,
        now_ms: i64,
        prefix: &str,
        page_size: u32,
        cursor: Option<&str>,
        exclude_deleted: bool,
        charge: Charge,
    ) -> Result<CallResult<DataStoreKeyPages>, ServiceError> {
        let page_size = normalize_page_size(page_size, 50, 100)?;
        if let Some(ticket) = acquire(
            &self.service.inner,
            now_ms,
            RequestType::StandardList,
            1,
            charge,
            Method::ListKeysAsync,
        )? {
            return Ok(CallResult::Queued(ticket));
        }
        let mut candidates = Vec::new();
        if self.all_scopes {
            let directory = format!("datastores/{}", crate::path::percent_encode(&self.name));
            let names = self
                .service
                .inner
                .root
                .list_names(&directory)
                .map_err(|error| {
                    ServiceError::symbolic("InternalServerError", error.to_string())
                })?;
            for name in names {
                if name.ends_with(".lock") || name.ends_with(".tmp") {
                    continue;
                }
                let relative = format!("{directory}/{name}");
                match load_any(&self.service.inner.root, &relative)? {
                    Some(Loaded::Data(file)) if !file.scope.is_empty() => {
                        for (key, record) in &file.keys {
                            if !record.present(now_ms) {
                                continue;
                            }
                            let full = format!("{}/{}", file.scope, key);
                            if full.starts_with(prefix) {
                                candidates.push((
                                    full,
                                    record.latest(now_ms).is_some_and(|item| item.deleted),
                                ));
                            }
                        }
                    }
                    Some(Loaded::Data(_)) | Some(Loaded::Ordered(_)) => {}
                    None => {}
                }
            }
        } else {
            let file = load_data(&self.service.inner.root, &self.name, &self.scope, now_ms)?;
            if let Some(file) = file {
                for (key, record) in &file.keys {
                    if record.present(now_ms) && key.starts_with(prefix) {
                        candidates.push((
                            key.clone(),
                            record.latest(now_ms).is_some_and(|item| item.deleted),
                        ));
                    }
                }
            }
        }
        candidates.sort_by(|left, right| left.0.as_bytes().cmp(right.0.as_bytes()));
        let (offset, count) = parse_cursor(cursor, candidates.len())?;
        let pages = build_key_pages(candidates, page_size, offset, count, exclude_deleted);
        Ok(CallResult::Ready(DataStoreKeyPages::new(pages)))
    }

    /// `ListVersionsAsync`.
    #[allow(clippy::too_many_arguments)]
    pub fn list_versions_async(
        &self,
        now_ms: i64,
        key: &str,
        ascending: bool,
        min_date_ms: Option<i64>,
        max_date_ms: Option<i64>,
        page_size: u32,
        charge: Charge,
    ) -> Result<CallResult<DataStoreVersionPages>, ServiceError> {
        if min_date_ms.is_some_and(|value| value < 0) {
            return Err(ServiceError::numeric(
                106,
                "Timestamp must not be negative.",
            ));
        }
        if max_date_ms.is_some_and(|value| value < 0) {
            return Err(ServiceError::numeric(
                106,
                "Timestamp must not be negative.",
            ));
        }
        let min_date_ms = min_date_ms.filter(|value| *value != 0);
        let max_date_ms = max_date_ms.filter(|value| *value != 0);
        let page_size = normalize_page_size(page_size, LIST_VERSIONS_DEFAULT_PAGE, 1_024)?;
        let (scope, resolved, _) = self.resolve_key(key)?;
        if let Some(ticket) = acquire(
            &self.service.inner,
            now_ms,
            RequestType::StandardList,
            1,
            charge,
            Method::ListVersionsAsync,
        )? {
            return Ok(CallResult::Queued(ticket));
        }
        let file = load_data(&self.service.inner.root, &self.name, &scope, now_ms)?;
        let mut versions: Vec<VersionInfo> = file
            .as_ref()
            .and_then(|file| file.keys.get(&resolved))
            .map(|record| {
                record
                    .versions
                    .iter()
                    .filter(|version| !version.expired(now_ms))
                    .filter(|version| {
                        min_date_ms.is_none_or(|min| version.created_ms >= min)
                            && max_date_ms.is_none_or(|max| version.created_ms <= max)
                    })
                    .map(|version| VersionInfo {
                        version: version.version.clone(),
                        created_ms: version.created_ms,
                        is_deleted: version.deleted,
                    })
                    .collect()
            })
            .unwrap_or_default();
        versions.sort_by(|left, right| {
            left.created_ms
                .cmp(&right.created_ms)
                .then_with(|| left.version.cmp(&right.version))
        });
        if !ascending {
            versions.reverse();
        }
        let pages = paginate_plain(&versions, page_size);
        Ok(CallResult::Ready(DataStoreVersionPages::new(pages)))
    }

    /// `RemoveVersionAsync`.
    pub fn remove_version_async(
        &self,
        now_ms: i64,
        key: &str,
        version: &str,
        charge: Charge,
    ) -> Result<CallResult<()>, ServiceError> {
        let (scope, resolved, _) = self.resolve_key(key)?;
        if let Some(ticket) = acquire(
            &self.service.inner,
            now_ms,
            RequestType::LegacyRemoveVersion,
            1,
            charge,
            Method::RemoveVersionAsync,
        )? {
            return Ok(CallResult::Queued(ticket));
        }
        with_data_file(&self.service, &self.name, &scope, now_ms, |file| {
            let Some(record) = file.keys.get_mut(&resolved) else {
                return Ok(((), false));
            };
            if record.latest_version.as_deref() == Some(version) {
                return Err(ServiceError::symbolic(
                    "RemoveVersionAsync",
                    "the latest version cannot be removed.",
                ));
            }
            let before = record.versions.len();
            record.versions.retain(|item| item.version != version);
            let removed = record.versions.len() != before;
            if removed {
                file.updated_ms = now_ms;
            }
            Ok(((), removed))
        })?;
        Ok(CallResult::Ready(()))
    }
}

struct Snapshot {
    record: Option<KeyRecord>,
    value: Option<Value>,
    info: Option<KeyInfo>,
    cancel_info: Option<KeyInfo>,
    read_size: u64,
}

fn read_snapshot(
    service: &DataStoreService,
    name: &str,
    scope: &str,
    key: &str,
    now_ms: i64,
) -> Result<Snapshot, ServiceError> {
    let file = load_data(&service.inner.root, name, scope, now_ms)?;
    let record = file.as_ref().and_then(|file| file.keys.get(key)).cloned();
    let latest = record.as_ref().and_then(|record| record.latest(now_ms));
    let (value, info, cancel_info, read_size) = match latest {
        None => (None, None, None, 0),
        Some(version) if version.deleted => (
            None,
            None,
            Some(version.key_info()),
            json_size(&version.value_json),
        ),
        Some(version) => {
            let info = version.key_info();
            let value = version.value()?;
            (
                Some(value),
                Some(info.clone()),
                Some(info),
                json_size(&version.value_json),
            )
        }
    };
    Ok(Snapshot {
        record,
        value,
        info,
        cancel_info,
        read_size,
    })
}

fn hostile_write(
    service: &DataStoreService,
    name: &str,
    scope: &str,
    key: &str,
    value_json: String,
    now_ms: i64,
) -> Result<(), ServiceError> {
    with_data_file(service, name, scope, now_ms, |file| {
        apply_versioned_write(file, now_ms, key, value_json, Vec::new(), BTreeMap::new());
        Ok(((), true))
    })
}

#[allow(clippy::too_many_arguments)]
fn cas_write(
    service: &DataStoreService,
    name: &str,
    scope: &str,
    now_ms: i64,
    key: &str,
    expected: Option<&KeyRecord>,
    value_json: String,
    user_ids: Vec<u64>,
    metadata: BTreeMap<String, MetadataValue>,
) -> Result<Option<KeyInfo>, ServiceError> {
    with_data_file(service, name, scope, now_ms, |file| {
        let current = file.keys.get(key).cloned();
        if current.as_ref() != expected {
            return Ok((None, false));
        }
        let (_, info) = apply_versioned_write(file, now_ms, key, value_json, user_ids, metadata);
        Ok((Some(info), true))
    })
}

fn build_key_pages(
    candidates: Vec<(String, bool)>,
    page_size: usize,
    offset: usize,
    returned: usize,
    exclude_deleted: bool,
) -> Vec<(Vec<String>, String)> {
    if candidates.is_empty() {
        return vec![(Vec::new(), format!("c1:{offset}:{returned}"))];
    }
    let mut pages = Vec::new();
    let mut start = offset;
    let mut count = returned;
    while start < candidates.len() {
        let mut page = Vec::new();
        let mut inspected = 0usize;
        let mut end = start;
        while end < candidates.len() && inspected < 512 && page.len() < page_size {
            inspected += 1;
            if !exclude_deleted || !candidates[end].1 {
                page.push(candidates[end].0.clone());
            }
            end += 1;
        }
        if page.is_empty() && inspected == 512 && end < candidates.len() {
            count += 0;
            pages.push((Vec::new(), format!("c1:{end}:{count}")));
            start = end;
            continue;
        }
        count += page.len();
        pages.push((page, format!("c1:{end}:{count}")));
        start = end;
    }
    if pages.is_empty() {
        pages.push((Vec::new(), format!("c1:{offset}:{returned}")));
    }
    pages
}

fn paginate_plain<T: Clone>(items: &[T], page_size: usize) -> Vec<(Vec<T>, String)> {
    if items.is_empty() {
        return vec![(Vec::new(), String::new())];
    }
    let mut pages = Vec::new();
    for chunk in items.chunks(page_size) {
        pages.push((chunk.to_vec(), String::new()));
    }
    pages
}

/// One ordered data-store object.
#[derive(Debug, Clone)]
pub struct OrderedDataStore {
    service: DataStoreService,
    name: String,
    scope: String,
}

impl OrderedDataStore {
    /// The requested store name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The store scope.
    pub fn scope(&self) -> &str {
        &self.scope
    }

    fn resolve_key(&self, key: &str) -> Result<String, ServiceError> {
        validate_key(key)?;
        Ok(key.to_owned())
    }

    /// Ordered `GetAsync`. Key info is always nil.
    pub fn get_async(
        &self,
        now_ms: i64,
        key: &str,
        charge: Charge,
    ) -> Result<CallResult<Option<i64>>, ServiceError> {
        let key = self.resolve_key(key)?;
        if let Some(ticket) = acquire(
            &self.service.inner,
            now_ms,
            RequestType::OrderedRead,
            1,
            charge,
            Method::GetAsync,
        )? {
            return Ok(CallResult::Queued(ticket));
        }
        let file = load_ordered(&self.service.inner.root, &self.name, &self.scope)?;
        let found = file
            .as_ref()
            .and_then(|file| file.keys.get(&key))
            .map(|record| record.value);
        let size = found
            .map(|value| json::encode_number(value as f64).len() as u64)
            .unwrap_or(0);
        self.service
            .windows()
            .charge(
                now_ms,
                &key_window(&self.name, &self.scope, &key),
                Direction::Read,
                size,
                self.service.inner.budget_policy == BudgetPolicy::Enforce,
            )
            .map_err(|_| check_key_throttle(Method::GetAsync))?;
        Ok(CallResult::Ready(found))
    }

    /// Ordered `SetAsync`. Returns whether a live value was overwritten.
    pub fn set_async(
        &self,
        now_ms: i64,
        key: &str,
        value: f64,
        charge: Charge,
    ) -> Result<CallResult<bool>, ServiceError> {
        let key = self.resolve_key(key)?;
        let value = validate_ordered_value(value)?;
        if let Some(ticket) = acquire(
            &self.service.inner,
            now_ms,
            RequestType::OrderedWrite,
            1,
            charge,
            Method::SetAsync,
        )? {
            return Ok(CallResult::Queued(ticket));
        }
        let size = json::encode_number(value as f64).len() as u64;
        self.service
            .windows()
            .charge(
                now_ms,
                &key_window(&self.name, &self.scope, &key),
                Direction::Write,
                size,
                self.service.inner.budget_policy == BudgetPolicy::Enforce,
            )
            .map_err(|_| check_key_throttle(Method::SetAsync))?;
        let overwritten =
            with_ordered_file(&self.service, &self.name, &self.scope, now_ms, |file| {
                file.updated_ms = now_ms;
                match file.keys.get_mut(&key) {
                    Some(record) => {
                        record.value = value;
                        record.updated_ms = now_ms;
                        Ok((true, true))
                    }
                    None => {
                        file.keys.insert(
                            key,
                            OrderedRecord {
                                value,
                                created_ms: now_ms,
                                updated_ms: now_ms,
                            },
                        );
                        Ok((false, true))
                    }
                }
            })?;
        Ok(CallResult::Ready(overwritten))
    }

    /// Ordered `IncrementAsync`.
    pub fn increment_async(
        &self,
        now_ms: i64,
        key: &str,
        delta: f64,
        charge: Charge,
    ) -> Result<CallResult<i64>, ServiceError> {
        if !delta.is_finite() || delta.fract() != 0.0 {
            return Err(ServiceError::numeric(106, "Delta must be an integer."));
        }
        let key = self.resolve_key(key)?;
        if let Some(ticket) = acquire(
            &self.service.inner,
            now_ms,
            RequestType::OrderedWrite,
            1,
            charge,
            Method::IncrementAsync,
        )? {
            return Ok(CallResult::Queued(ticket));
        }
        let new_value =
            with_ordered_file(&self.service, &self.name, &self.scope, now_ms, |file| {
                file.updated_ms = now_ms;
                let current = file.keys.get(&key).map_or(0i64, |record| record.value);
                let delta = delta as i64;
                let Some(new_value) = current.checked_add(delta) else {
                    return Err(ServiceError::numeric(
                        104,
                        "Can't store number in OrderedDataStore.",
                    ));
                };
                validate_ordered_value(new_value as f64)?;
                self.service
                    .windows()
                    .charge(
                        now_ms,
                        &key_window(&self.name, &self.scope, &key),
                        Direction::Write,
                        json::encode_number(new_value as f64).len() as u64,
                        self.service.inner.budget_policy == BudgetPolicy::Enforce,
                    )
                    .map_err(|_| check_key_throttle(Method::IncrementAsync))?;
                match file.keys.get_mut(&key) {
                    Some(record) => {
                        record.value = new_value;
                        record.updated_ms = now_ms;
                    }
                    None => {
                        file.keys.insert(
                            key.clone(),
                            OrderedRecord {
                                value: new_value,
                                created_ms: now_ms,
                                updated_ms: now_ms,
                            },
                        );
                    }
                }
                Ok((new_value, true))
            })?;
        Ok(CallResult::Ready(new_value))
    }

    /// Ordered `RemoveAsync`.
    pub fn remove_async(
        &self,
        now_ms: i64,
        key: &str,
        charge: Charge,
    ) -> Result<CallResult<Option<i64>>, ServiceError> {
        let key = self.resolve_key(key)?;
        if let Some(ticket) = acquire(
            &self.service.inner,
            now_ms,
            RequestType::OrderedRemove,
            1,
            charge,
            Method::RemoveAsync,
        )? {
            return Ok(CallResult::Queued(ticket));
        }
        let old = with_ordered_file(&self.service, &self.name, &self.scope, now_ms, |file| {
            let size = file
                .keys
                .get(&key)
                .map(|record| json::encode_number(record.value as f64).len() as u64)
                .unwrap_or(0);
            self.service
                .windows()
                .charge(
                    now_ms,
                    &key_window(&self.name, &self.scope, &key),
                    Direction::Write,
                    size,
                    self.service.inner.budget_policy == BudgetPolicy::Enforce,
                )
                .map_err(|_| check_key_throttle(Method::RemoveAsync))?;
            let old = file.keys.remove(&key);
            let existed = old.is_some();
            if existed {
                file.updated_ms = now_ms;
            }
            Ok((old.map(|record| record.value), existed))
        })?;
        Ok(CallResult::Ready(old))
    }

    /// Ordered `UpdateAsync`. The callback receives the current integer or
    /// nil and returns the new integer or nil to cancel. User ids and
    /// metadata do not exist for ordered stores.
    pub fn update_async<F>(
        &self,
        now_ms: i64,
        key: &str,
        mut transform: F,
        charge: Charge,
    ) -> Result<CallResult<OrderedUpdateOutcome>, ServiceError>
    where
        F: FnMut(Option<i64>) -> Result<Option<i64>, ServiceError>,
    {
        let key = self.resolve_key(key)?;
        if let Some(ticket) = acquire_update(&self.service.inner, now_ms, true, charge)? {
            return Ok(CallResult::Queued(ticket));
        }
        let mut read_charged = false;
        let mut write_charged = false;
        for attempt in 1..=20u32 {
            let snapshot = load_ordered(&self.service.inner.root, &self.name, &self.scope)?
                .and_then(|file| file.keys.get(&key).cloned());
            if !read_charged {
                let size = snapshot
                    .as_ref()
                    .map(|record| json::encode_number(record.value as f64).len() as u64)
                    .unwrap_or(0);
                self.service
                    .windows()
                    .charge(
                        now_ms,
                        &key_window(&self.name, &self.scope, &key),
                        Direction::Read,
                        size,
                        self.service.inner.budget_policy == BudgetPolicy::Enforce,
                    )
                    .map_err(|_| check_key_throttle(Method::UpdateAsync))?;
                read_charged = true;
            }
            let Some(new_value) = transform(snapshot.as_ref().map(|record| record.value))? else {
                if self.service.inner.budget_policy == BudgetPolicy::Enforce {
                    self.service.budgets().refund(RequestType::OrderedWrite, 1);
                }
                return Ok(CallResult::Ready(OrderedUpdateOutcome::Cancelled));
            };
            validate_ordered_value(new_value as f64)?;
            let value_json = json::encode(&Value::Number(new_value as f64))
                .expect("finite ordered value encoding");
            if !write_charged {
                self.service
                    .windows()
                    .charge(
                        now_ms,
                        &key_window(&self.name, &self.scope, &key),
                        Direction::Write,
                        json_size(&value_json),
                        self.service.inner.budget_policy == BudgetPolicy::Enforce,
                    )
                    .map_err(|_| check_key_throttle(Method::UpdateAsync))?;
                write_charged = true;
            }
            if self.service.take_conflict(&key) {
                let external = i64::from(attempt) + 1;
                with_ordered_file(&self.service, &self.name, &self.scope, now_ms, |file| {
                    file.updated_ms = now_ms;
                    match file.keys.get_mut(&key) {
                        Some(record) => {
                            record.value = external;
                            record.updated_ms = now_ms;
                        }
                        None => {
                            file.keys.insert(
                                key.clone(),
                                OrderedRecord {
                                    value: external,
                                    created_ms: now_ms,
                                    updated_ms: now_ms,
                                },
                            );
                        }
                    }
                    Ok(((), true))
                })?;
                continue;
            }
            let committed =
                with_ordered_file(&self.service, &self.name, &self.scope, now_ms, |file| {
                    if file.keys.get(&key).cloned() != snapshot {
                        return Ok((false, false));
                    }
                    file.updated_ms = now_ms;
                    match file.keys.get_mut(&key) {
                        Some(record) => {
                            record.value = new_value;
                            record.updated_ms = now_ms;
                        }
                        None => {
                            file.keys.insert(
                                key.clone(),
                                OrderedRecord {
                                    value: new_value,
                                    created_ms: now_ms,
                                    updated_ms: now_ms,
                                },
                            );
                        }
                    }
                    Ok((true, true))
                })?;
            if committed {
                return Ok(CallResult::Ready(OrderedUpdateOutcome::Written {
                    value: new_value,
                }));
            }
        }
        Err(ServiceError::symbolic(
            "UpdateAsyncConflict",
            "Exceeded maximum number of retries.",
        ))
    }

    /// `BatchGetAsync` on an ordered store.
    pub fn batch_get_async(
        &self,
        now_ms: i64,
        keys: &[String],
        charge: Charge,
    ) -> Result<CallResult<BatchGetResult>, ServiceError> {
        if keys.is_empty() || keys.len() > 100 {
            return Err(ServiceError::numeric(
                104,
                "Can't store table in DataStore. BatchGetAsync requires 1 to 100 keys.",
            ));
        }
        for key in keys {
            validate_key(key)?;
        }
        if let Some(ticket) = acquire(
            &self.service.inner,
            now_ms,
            RequestType::OrderedRead,
            keys.len() as u64,
            charge,
            Method::BatchGetAsync,
        )? {
            return Ok(CallResult::Queued(ticket));
        }
        let file = load_ordered(&self.service.inner.root, &self.name, &self.scope)?;
        let mut result = BTreeMap::new();
        if let Some(file) = file {
            for key in keys {
                if let Some(record) = file.keys.get(key) {
                    result.insert(key.clone(), record.value);
                }
            }
        }
        for key in keys {
            let size = result
                .get(key)
                .map(|value| json::encode_number(*value as f64).len() as u64)
                .unwrap_or(0);
            self.service
                .windows()
                .charge(
                    now_ms,
                    &key_window(&self.name, &self.scope, key),
                    Direction::Read,
                    size,
                    self.service.inner.budget_policy == BudgetPolicy::Enforce,
                )
                .map_err(|_| check_key_throttle(Method::BatchGetAsync))?;
        }
        Ok(CallResult::Ready(result))
    }

    /// `GetSortedAsync`.
    #[allow(clippy::too_many_arguments)]
    pub fn get_sorted_async(
        &self,
        now_ms: i64,
        ascending: bool,
        page_size: u32,
        min_value: Option<f64>,
        max_value: Option<f64>,
        charge: Charge,
    ) -> Result<CallResult<DataStorePages>, ServiceError> {
        let page_size = normalize_page_size(page_size, 50, 100)?;
        let min_value = match min_value {
            Some(value) if value.is_finite() && value.fract() == 0.0 => Some(value as i64),
            Some(_) => {
                return Err(ServiceError::numeric(106, "MinValue must be an integer."));
            }
            None => None,
        };
        let max_value = match max_value {
            Some(value) if value.is_finite() && value.fract() == 0.0 => Some(value as i64),
            Some(_) => {
                return Err(ServiceError::numeric(106, "MaxValue must be an integer."));
            }
            None => None,
        };
        if let (Some(min), Some(max)) = (min_value, max_value)
            && max < min
        {
            return Err(ServiceError::numeric(
                107,
                "MaxValue must be greater than or equal to MinValue.",
            ));
        }
        if let Some(ticket) = acquire(
            &self.service.inner,
            now_ms,
            RequestType::OrderedList,
            1,
            charge,
            Method::GetSortedAsync,
        )? {
            return Ok(CallResult::Queued(ticket));
        }
        let file = load_ordered(&self.service.inner.root, &self.name, &self.scope)?;
        let mut entries: Vec<SortedEntry> = file
            .map(|file| {
                file.keys
                    .into_iter()
                    .filter(|(_, record)| {
                        min_value.is_none_or(|min| record.value >= min)
                            && max_value.is_none_or(|max| record.value <= max)
                    })
                    .map(|(key, record)| SortedEntry {
                        key,
                        value: record.value,
                    })
                    .collect()
            })
            .unwrap_or_default();
        entries.sort_by(|left, right| {
            left.value
                .cmp(&right.value)
                .then_with(|| left.key.as_bytes().cmp(right.key.as_bytes()))
        });
        if !ascending {
            entries.reverse();
        }
        Ok(CallResult::Ready(DataStorePages::new(paginate_plain(
            &entries, page_size,
        ))))
    }
}
