//! Server data services: provider traits, the value bridge and the Luau API.
//!
//! `rbx-script` never depends on the local file backends. The integration
//! layer installs a [`ServiceRuntime`] with
//! [`crate::ScriptContext::set_service_runtime`]; every method below then
//! routes through one of the provider traits. The data-store, memory-store,
//! messaging, HTTP, teleport and marketplace behaviour itself lives in the
//! provider, as required by `docs/spec/server-services.md` section 14.1.
//!
//! Service arguments and results use [`ServiceValue`], a JSON-shaped model
//! that mirrors the provider's value type. Scalar values map onto
//! `rbx_variant::Variant`; tables cannot be represented by `Variant`, so the
//! host carries them in this dedicated model and converts to Luau tables at
//! the boundary. Tables never expose identity or metatables to scripts.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, Value};
use rbx_variant::Variant;

use crate::enum_api;
use crate::host::HostState;
use crate::instance_api::{self, InstanceData};
use crate::signal_api;

/// A host value kind with no JSON representation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceUnsupported {
    /// A function.
    Function,
    /// A coroutine or thread.
    Thread,
    /// Other userdata.
    Userdata,
    /// An `Instance`.
    Instance,
    /// An `EnumItem`.
    EnumItem,
    /// An `RBXScriptSignal`.
    Signal,
    /// An `RBXScriptConnection`.
    Connection,
    /// A `Secret`.
    Secret,
}

impl ServiceUnsupported {
    /// The canonical type name used in service errors.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::Thread => "thread",
            Self::Userdata => "userdata",
            Self::Instance => "Instance",
            Self::EnumItem => "EnumItem",
            Self::Signal => "RBXScriptSignal",
            Self::Connection => "RBXScriptConnection",
            Self::Secret => "Secret",
        }
    }
}

impl fmt::Display for ServiceUnsupported {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// One key of a [`ServiceTable`].
#[derive(Debug, Clone, PartialEq)]
pub enum ServiceKey {
    /// A numeric key.
    Number(f64),
    /// A byte-string key.
    String(Vec<u8>),
    /// A key that has no JSON representation.
    Unsupported,
}

impl ServiceKey {
    /// Creates a numeric key, normalising negative zero.
    pub fn number(value: f64) -> Self {
        if value == 0.0 {
            Self::Number(0.0)
        } else {
            Self::Number(value)
        }
    }

    /// Creates a string key from bytes.
    pub fn string(bytes: impl Into<Vec<u8>>) -> Self {
        Self::String(bytes.into())
    }

    /// Creates a string key from a Rust string.
    pub fn str(value: &str) -> Self {
        Self::String(value.as_bytes().to_vec())
    }

    /// The numeric value, when this is a numeric key.
    pub fn as_number(&self) -> Option<f64> {
        match self {
            Self::Number(value) => Some(*value),
            _ => None,
        }
    }

    /// The bytes, when this is a string key.
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::String(bytes) => Some(bytes),
            _ => None,
        }
    }
}

impl Eq for ServiceKey {}

impl PartialOrd for ServiceKey {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ServiceKey {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        match (self, other) {
            (Self::Number(left), Self::Number(right)) => {
                let left = if *left == 0.0 { 0.0 } else { *left };
                let right = if *right == 0.0 { 0.0 } else { *right };
                left.total_cmp(&right)
            }
            (Self::String(left), Self::String(right)) => left.cmp(right),
            (Self::Number(_), _) => std::cmp::Ordering::Less,
            (Self::String(_), Self::Number(_)) => std::cmp::Ordering::Greater,
            (Self::String(_), Self::Unsupported) => std::cmp::Ordering::Less,
            (Self::Unsupported, Self::Unsupported) => std::cmp::Ordering::Equal,
            (Self::Unsupported, _) => std::cmp::Ordering::Greater,
        }
    }
}

/// A Luau-like table with string and numeric keys.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ServiceTable {
    entries: BTreeMap<ServiceKey, ServiceValue>,
}

impl ServiceTable {
    /// Creates an empty table.
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds a table from entries. A later duplicate key wins.
    pub fn from_entries(entries: impl IntoIterator<Item = (ServiceKey, ServiceValue)>) -> Self {
        let mut table = Self::new();
        for (key, value) in entries {
            table.insert(key, value);
        }
        table
    }

    /// Inserts one entry.
    pub fn insert(&mut self, key: ServiceKey, value: ServiceValue) -> Option<ServiceValue> {
        self.entries.insert(key, value)
    }

    /// Inserts a string-keyed entry.
    pub fn insert_str(&mut self, key: &str, value: ServiceValue) -> Option<ServiceValue> {
        self.insert(ServiceKey::str(key), value)
    }

    /// Inserts a numeric entry.
    pub fn insert_number(&mut self, key: f64, value: ServiceValue) -> Option<ServiceValue> {
        self.insert(ServiceKey::number(key), value)
    }

    /// Looks up an entry.
    pub fn get(&self, key: &ServiceKey) -> Option<&ServiceValue> {
        self.entries.get(key)
    }

    /// Looks up a string-keyed entry.
    pub fn get_str(&self, key: &str) -> Option<&ServiceValue> {
        self.entries.get(&ServiceKey::str(key))
    }

    /// Looks up a numeric entry.
    pub fn get_number(&self, key: f64) -> Option<&ServiceValue> {
        self.entries.get(&ServiceKey::number(key))
    }

    /// Removes an entry.
    pub fn remove(&mut self, key: &ServiceKey) -> Option<ServiceValue> {
        self.entries.remove(key)
    }

    /// The number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the table has no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The entries in canonical key order.
    pub fn entries(&self) -> impl Iterator<Item = (&ServiceKey, &ServiceValue)> {
        self.entries.iter()
    }

    /// A deterministic contiguous array from values, using keys `1..=n`.
    pub fn array(values: impl IntoIterator<Item = ServiceValue>) -> Self {
        let mut table = Self::new();
        for (index, value) in values.into_iter().enumerate() {
            table.insert_number(index as f64 + 1.0, value);
        }
        table
    }
}

/// One JSON-shaped service value.
#[derive(Debug, Clone, PartialEq)]
pub enum ServiceValue {
    /// `nil`.
    Null,
    /// A boolean.
    Bool(bool),
    /// An IEEE-754 binary64 number.
    Number(f64),
    /// A byte string.
    String(Vec<u8>),
    /// A binary buffer.
    Buffer(Vec<u8>),
    /// A table.
    Table(ServiceTable),
    /// A repeated table encountered while walking a Luau value.
    Cyclic,
    /// A value without a JSON representation.
    Unsupported(ServiceUnsupported),
}

impl ServiceValue {
    /// Creates a string value.
    pub fn str(value: &str) -> Self {
        Self::String(value.as_bytes().to_vec())
    }

    /// Creates a string value from bytes.
    pub fn bytes(value: impl Into<Vec<u8>>) -> Self {
        Self::String(value.into())
    }

    /// The canonical type name used in error messages.
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Null => "nil",
            Self::Bool(_) => "boolean",
            Self::Number(_) => "number",
            Self::String(_) => "string",
            Self::Buffer(_) => "buffer",
            Self::Table(_) | Self::Cyclic => "table",
            Self::Unsupported(kind) => kind.as_str(),
        }
    }

    /// The valid UTF-8 text of a string value.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(bytes) => std::str::from_utf8(bytes).ok(),
            _ => None,
        }
    }

    /// The table inside this value.
    pub fn as_table(&self) -> Option<&ServiceTable> {
        match self {
            Self::Table(table) => Some(table),
            _ => None,
        }
    }

    /// The boolean inside this value.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }
}

/// A typed service failure. The message is the script-visible error text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceError {
    message: String,
}

impl ServiceError {
    /// Creates an error with an already formatted message.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// The script-visible text.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for ServiceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for ServiceError {}

impl From<ServiceError> for mlua::Error {
    fn from(error: ServiceError) -> Self {
        mlua::Error::RuntimeError(error.message)
    }
}

/// Whether a call's request unit was already acquired by the queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ServiceCharge {
    /// Charge the request unit from the budget.
    #[default]
    Automatic,
    /// A queued ticket was already charged; do not charge again.
    Paid,
}

/// A queued request that becomes complete when service time advances.
#[derive(Clone)]
pub struct ServiceTicket {
    complete: Rc<dyn Fn() -> bool>,
}

impl ServiceTicket {
    /// Wraps a provider completion probe.
    pub fn new(complete: impl Fn() -> bool + 'static) -> Self {
        Self {
            complete: Rc::new(complete),
        }
    }

    /// Whether the request may be retried.
    pub fn is_complete(&self) -> bool {
        (self.complete)()
    }
}

impl fmt::Debug for ServiceTicket {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ServiceTicket")
            .field("complete", &self.is_complete())
            .finish()
    }
}

/// The start of a budgeted service call.
#[derive(Debug, Clone)]
pub enum ServiceCallResult<T> {
    /// The call ran.
    Ready(T),
    /// The call is queued; retry it with [`ServiceCharge::Paid`] once the
    /// ticket completes.
    Queued(ServiceTicket),
}

impl<T> ServiceCallResult<T> {
    /// The ready value, when the call ran.
    pub fn ready(self) -> Option<T> {
        match self {
            Self::Ready(value) => Some(value),
            Self::Queued(_) => None,
        }
    }
}

/// The result of a budgeted provider call.
pub type ServiceResult<T> = Result<ServiceCallResult<T>, ServiceError>;
/// An optional read result: a value and its key info.
pub type DataStoreRead = Option<(ServiceValue, Option<KeyInfo>)>;
/// The transform callback of a DataStore update.
pub type DataStoreTransform<'a> = dyn FnMut(Option<&ServiceValue>, Option<&KeyInfo>) -> Result<ServiceUpdateDecision, ServiceError>
    + 'a;
/// The transform callback of a sorted-map update.
pub type SortedTransform<'a> = dyn FnMut(
        Option<&ServiceValue>,
        Option<&MemorySortKey>,
    ) -> Result<MemoryUpdateDecision, ServiceError>
    + 'a;
/// The transform callback of a hash-map update.
pub type HashTransform<'a> =
    dyn FnMut(Option<&ServiceValue>) -> Result<MemoryUpdateDecision, ServiceError> + 'a;

/// One version's metadata exposed through `DataStoreKeyInfo`.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyInfo {
    /// The opaque version identifier.
    pub version: String,
    /// Version creation time in service-time milliseconds.
    pub created_ms: i64,
    /// Most recent write time in service-time milliseconds.
    pub updated_ms: i64,
    /// Stored user ids in order.
    pub user_ids: Vec<u64>,
    /// Stored metadata.
    pub metadata: ServiceTable,
}

/// A finite page sequence returned by a listing call.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ServicePages {
    /// Each page's entries.
    pub pages: Vec<Vec<ServiceValue>>,
    /// Opaque cursors, parallel to `pages`.
    pub cursors: Vec<String>,
}

/// One DataStore `UpdateAsync` callback decision.
#[derive(Debug, Clone, PartialEq)]
pub enum ServiceUpdateDecision {
    /// Store the returned value and metadata.
    Write {
        /// The value to store.
        value: ServiceValue,
        /// User ids for the new version.
        user_ids: Vec<u64>,
        /// User metadata for the new version.
        metadata: ServiceTable,
    },
    /// Cancel without writing.
    Cancel,
}

/// The outcome of a successful DataStore `UpdateAsync`.
#[derive(Debug, Clone, PartialEq)]
pub enum ServiceUpdateOutcome {
    /// A version was written.
    Written {
        /// The stored value.
        value: ServiceValue,
        /// The new version's info, or none for an ordered store.
        info: Option<KeyInfo>,
    },
    /// The callback returned nil.
    Cancelled {
        /// The info observed by the cancelling attempt.
        info: Option<KeyInfo>,
    },
}

/// One memory-store sort key.
#[derive(Debug, Clone, PartialEq)]
pub enum MemorySortKey {
    /// A finite number.
    Number(f64),
    /// A UTF-8 string.
    String(String),
}

/// A memory-store range bound.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MemoryRangeBound {
    /// The key part.
    pub key: Option<String>,
    /// The sort-key part.
    pub sort_key: Option<MemorySortKey>,
}

/// One sorted-map range entry.
#[derive(Debug, Clone, PartialEq)]
pub struct MemorySortedEntry {
    /// The key.
    pub key: String,
    /// The value.
    pub value: ServiceValue,
    /// The sort key.
    pub sort_key: Option<MemorySortKey>,
}

/// One memory-store queue read attempt.
#[derive(Debug, Clone, PartialEq)]
pub struct MemoryQueueRead {
    /// Decoded values in read order.
    pub values: Vec<ServiceValue>,
    /// The group id, empty when nothing was read.
    pub id: String,
    /// When the host should retry, when the read is still waiting.
    pub next_poll_ms: Option<i64>,
    /// The caller's original deadline, if any.
    pub deadline_ms: Option<i64>,
}

/// One memory-store update decision.
#[derive(Debug, Clone, PartialEq)]
pub enum MemoryUpdateDecision {
    /// Store the value.
    Write {
        /// The new value.
        value: ServiceValue,
        /// The new sort key.
        sort_key: Option<MemorySortKey>,
    },
    /// Cancel without writing.
    Cancel,
}

/// The result of a sorted-map update.
#[derive(Debug, Clone, PartialEq)]
pub enum MemorySortedUpdate {
    /// The value was written.
    Written {
        /// The new value.
        value: ServiceValue,
        /// The new sort key.
        sort_key: Option<MemorySortKey>,
    },
    /// The callback returned nil.
    Cancelled,
}

/// The result of a hash-map update.
#[derive(Debug, Clone, PartialEq)]
pub enum MemoryHashMapUpdate {
    /// The value was written.
    Written(ServiceValue),
    /// The callback returned nil.
    Cancelled,
}

/// One delivered cross-server message.
#[derive(Debug, Clone, PartialEq)]
pub struct MessageDelivery {
    /// The provider's subscription identity.
    pub subscription: u64,
    /// The decoded message.
    pub data: ServiceValue,
    /// `floor(sent_ms / 1000)`.
    pub sent_seconds: i64,
}

/// One HTTP response as scripts observe it.
#[derive(Debug, Clone, PartialEq)]
pub struct HttpResponseView {
    /// True for a 2xx status.
    pub success: bool,
    /// Status code.
    pub status: u16,
    /// Reason phrase.
    pub status_message: String,
    /// Lowercase headers to joined values.
    pub headers: BTreeMap<String, String>,
    /// Raw body bytes.
    pub body: Vec<u8>,
}

/// One teleport request result exposed to scripts.
#[derive(Debug, Clone, PartialEq)]
pub enum TeleportAsyncOutcome {
    /// Nothing is returned.
    None,
    /// An `TeleportAsyncResult`-like object.
    Reserved {
        /// `ReservedServerAccessCode`.
        access_code: String,
        /// `PrivateServerId`.
        private_server_id: String,
    },
}

/// One asynchronous teleport or marketplace event drained at Heartbeat.
#[derive(Debug, Clone, PartialEq)]
pub enum ServiceEvent {
    /// A teleport failed before players were removed.
    TeleportInitFailed {
        /// The affected player's user id.
        player: u64,
        /// `Enum.TeleportResult` value.
        result: u32,
        /// Diagnostic text.
        message: String,
        /// Destination place id.
        place_id: i64,
    },
    /// A queued teleport is removing its players.
    TeleportInProgress {
        /// The affected player's user id.
        player: u64,
        /// Destination place id.
        place_id: i64,
        /// Destination spawn name.
        spawn_name: Option<String>,
        /// Arrival payload.
        teleport_data: Option<ServiceValue>,
        /// Reserved server id.
        reserved_server_id: Option<String>,
        /// VIP server id.
        vip_server_id: Option<String>,
        /// Existing server instance id.
        server_instance_id: Option<String>,
    },
    /// A developer-product receipt was created.
    ReceiptCreated {
        /// The `receiptInfo` table.
        info: ServiceTable,
    },
    /// A prompt finished.
    PromptFinished {
        /// Prompt kind.
        kind: PromptEventKind,
        /// Player user id where the event carries one.
        player: u64,
        /// Product, pass, asset or bundle id.
        item: u64,
        /// Whether the purchase succeeded.
        success: bool,
    },
}

/// Which `*Finished` signal a prompt event maps to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptEventKind {
    /// `PromptProductPurchaseFinished`.
    Product,
    /// `PromptGamePassPurchaseFinished`.
    GamePass,
    /// `PromptPurchaseFinished`.
    Asset,
    /// `PromptBundlePurchaseFinished`.
    Bundle,
}

/// One marketplace prompt the local host records without a purchase backend.
///
/// The unsupported prompt kinds share the documented prompt lifecycle: the
/// call validates its arguments, records the prompt and returns, and the
/// matching `*Finished` event fires at the next Heartbeat when the local
/// client closes the prompt without purchasing anything.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum PendingPrompt {
    /// `PromptPremiumPurchase`.
    Premium {
        /// The player who received the prompt.
        player: rbx_variant::Ref,
    },
    /// `PromptRobloxSubscriptionPurchase`.
    RobloxSubscription {
        /// The player who received the prompt.
        player: rbx_variant::Ref,
    },
    /// `PromptSubscriptionPurchase`.
    Subscription {
        /// The player who received the prompt.
        player: rbx_variant::Ref,
        /// The subscription shown in the prompt.
        subscription_id: String,
    },
    /// `PromptCancelSubscription`, which has no close event.
    CancelSubscription {
        /// The player who received the prompt.
        player: rbx_variant::Ref,
        /// The subscription shown in the prompt.
        subscription_id: String,
    },
    /// `PromptVIPServerPurchase`, which has no close event.
    VipServer {
        /// The player who received the prompt.
        player: rbx_variant::Ref,
    },
    /// `PromptBulkPurchase`.
    Bulk {
        /// The player who received the prompt.
        player: rbx_variant::Ref,
        /// The recorded line items.
        items: Vec<BulkPromptItem>,
    },
}

impl PendingPrompt {
    /// The player the prompt belongs to.
    pub(crate) fn player(&self) -> rbx_variant::Ref {
        match self {
            Self::Premium { player }
            | Self::RobloxSubscription { player }
            | Self::Subscription { player, .. }
            | Self::CancelSubscription { player, .. }
            | Self::VipServer { player }
            | Self::Bulk { player, .. } => *player,
        }
    }
}

/// One recorded `PromptBulkPurchase` line item.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BulkPromptItem {
    /// The `Enum.MarketplaceProductType` item name.
    pub(crate) product_type: String,
    /// The asset or bundle id, as the string the prompt reports.
    pub(crate) id: String,
}

/// The DataStore backend used by the server script API.
pub trait DataStoreProvider {
    /// Validates and opens a standard store identity.
    fn open_store(&self, name: &str, scope: &str, all_scopes: bool) -> Result<(), ServiceError>;
    /// Validates and opens an ordered store identity.
    fn open_ordered_store(&self, name: &str, scope: &str) -> Result<(), ServiceError>;
    /// Reads one key.
    #[allow(clippy::too_many_arguments)]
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
    ) -> ServiceResult<DataStoreRead>;
    /// Writes one key.
    #[allow(clippy::too_many_arguments)]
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
    ) -> Result<ServiceCallResult<Option<String>>, ServiceError>;
    /// Increments one key.
    #[allow(clippy::too_many_arguments)]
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
    ) -> Result<ServiceCallResult<f64>, ServiceError>;
    /// Removes one key.
    #[allow(clippy::too_many_arguments)]
    fn remove(
        &self,
        ordered: bool,
        name: &str,
        scope: &str,
        all_scopes: bool,
        key: &str,
        charge: ServiceCharge,
        now_ms: i64,
    ) -> ServiceResult<DataStoreRead>;
    /// Runs one compare-and-set update.
    #[allow(clippy::too_many_arguments)]
    fn update(
        &self,
        ordered: bool,
        name: &str,
        scope: &str,
        all_scopes: bool,
        key: &str,
        transform: &mut DataStoreTransform,
        charge: ServiceCharge,
        now_ms: i64,
    ) -> Result<ServiceCallResult<ServiceUpdateOutcome>, ServiceError>;
    /// Reads one version.
    #[allow(clippy::too_many_arguments)]
    fn get_version(
        &self,
        name: &str,
        scope: &str,
        all_scopes: bool,
        key: &str,
        version: &str,
        charge: ServiceCharge,
        now_ms: i64,
    ) -> ServiceResult<DataStoreRead>;
    /// Reads the version current at a timestamp.
    #[allow(clippy::too_many_arguments)]
    fn get_version_at_time(
        &self,
        name: &str,
        scope: &str,
        all_scopes: bool,
        key: &str,
        timestamp: i64,
        charge: ServiceCharge,
        now_ms: i64,
    ) -> ServiceResult<DataStoreRead>;
    /// Removes one version.
    #[allow(clippy::too_many_arguments)]
    fn remove_version(
        &self,
        name: &str,
        scope: &str,
        all_scopes: bool,
        key: &str,
        version: &str,
        charge: ServiceCharge,
        now_ms: i64,
    ) -> Result<ServiceCallResult<()>, ServiceError>;
    /// Lists keys.
    #[allow(clippy::too_many_arguments)]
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
    ) -> Result<ServiceCallResult<ServicePages>, ServiceError>;
    /// Lists versions.
    #[allow(clippy::too_many_arguments)]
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
    ) -> Result<ServiceCallResult<ServicePages>, ServiceError>;
    /// Lists data stores.
    #[allow(clippy::too_many_arguments)]
    fn list_stores(
        &self,
        prefix: &str,
        page_size: u32,
        cursor: Option<&str>,
        charge: ServiceCharge,
        now_ms: i64,
    ) -> Result<ServiceCallResult<ServicePages>, ServiceError>;
    /// Reads a sorted ordered-store page.
    #[allow(clippy::too_many_arguments)]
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
    ) -> Result<ServiceCallResult<ServicePages>, ServiceError>;
    /// Batch-reads ordered-store keys.
    fn batch_get(
        &self,
        name: &str,
        scope: &str,
        keys: &[String],
        charge: ServiceCharge,
        now_ms: i64,
    ) -> Result<ServiceCallResult<ServiceTable>, ServiceError>;
    /// The reported budget for a reflected request-type name.
    fn request_budget(&self, name: &str, ordered: bool, now_ms: i64) -> Option<u64>;
    /// Changes one request family's rate limit.
    fn set_rate_limit(
        &self,
        name: &str,
        base: u64,
        per_player: u64,
        now_ms: i64,
    ) -> Result<(), ServiceError>;
    /// Validates a metadata table.
    fn validate_metadata(&self, metadata: &ServiceTable) -> Result<(), ServiceError>;
    /// Validates user ids.
    fn validate_user_ids(&self, user_ids: &[u64]) -> Result<(), ServiceError>;
}

/// The MemoryStore backend used by the server script API.
pub trait MemoryStoreProvider {
    /// Validates a queue and returns the captured timeout in milliseconds.
    fn open_queue(
        &self,
        name: &str,
        invisibility_timeout: Option<f64>,
    ) -> Result<i64, ServiceError>;
    /// Validates a sorted map.
    fn open_sorted_map(&self, name: &str) -> Result<(), ServiceError>;
    /// Validates a hash map.
    fn open_hash_map(&self, name: &str) -> Result<(), ServiceError>;
    /// Appends a queue item.
    fn queue_add(
        &self,
        name: &str,
        visibility_ms: i64,
        value: &ServiceValue,
        expiration: Option<i64>,
        priority: Option<f64>,
        now_ms: i64,
    ) -> Result<(), ServiceError>;
    /// Starts or continues a queue read.
    #[allow(clippy::too_many_arguments)]
    fn queue_read(
        &self,
        name: &str,
        visibility_ms: i64,
        count: i64,
        all_or_nothing: bool,
        wait_timeout: f64,
        deadline_ms: Option<i64>,
        now_ms: i64,
    ) -> Result<MemoryQueueRead, ServiceError>;
    /// Removes one read group.
    fn queue_remove(
        &self,
        name: &str,
        visibility_ms: i64,
        id: &str,
        now_ms: i64,
    ) -> Result<(), ServiceError>;
    /// Counts queue items.
    fn queue_size(
        &self,
        name: &str,
        visibility_ms: i64,
        exclude_invisible: bool,
        now_ms: i64,
    ) -> Result<usize, ServiceError>;
    /// Writes a sorted-map item.
    #[allow(clippy::too_many_arguments)]
    fn sorted_set(
        &self,
        name: &str,
        key: &str,
        value: &ServiceValue,
        expiration: Option<i64>,
        sort_key: Option<MemorySortKey>,
        now_ms: i64,
    ) -> Result<bool, ServiceError>;
    /// Reads a sorted-map item.
    fn sorted_get(
        &self,
        name: &str,
        key: &str,
        now_ms: i64,
    ) -> Result<Option<(ServiceValue, Option<MemorySortKey>)>, ServiceError>;
    /// Reads a sorted-map range.
    #[allow(clippy::too_many_arguments)]
    fn sorted_range(
        &self,
        name: &str,
        ascending: bool,
        count: usize,
        lower: Option<MemoryRangeBound>,
        upper: Option<MemoryRangeBound>,
        now_ms: i64,
    ) -> Result<Vec<MemorySortedEntry>, ServiceError>;
    /// Runs a sorted-map update.
    #[allow(clippy::too_many_arguments)]
    fn sorted_update(
        &self,
        name: &str,
        key: &str,
        expiration: Option<i64>,
        transform: &mut SortedTransform,
        now_ms: i64,
    ) -> Result<MemorySortedUpdate, ServiceError>;
    /// Removes a sorted-map item.
    fn sorted_remove(&self, name: &str, key: &str, now_ms: i64) -> Result<(), ServiceError>;
    /// Counts sorted-map items.
    fn sorted_size(&self, name: &str, now_ms: i64) -> Result<usize, ServiceError>;
    /// Writes a hash-map item.
    fn hash_set(
        &self,
        name: &str,
        key: &str,
        value: &ServiceValue,
        expiration: i64,
        now_ms: i64,
    ) -> Result<bool, ServiceError>;
    /// Reads a hash-map item.
    fn hash_get(
        &self,
        name: &str,
        key: &str,
        now_ms: i64,
    ) -> Result<Option<ServiceValue>, ServiceError>;
    /// Runs a hash-map update.
    fn hash_update(
        &self,
        name: &str,
        key: &str,
        expiration: i64,
        transform: &mut HashTransform,
        now_ms: i64,
    ) -> Result<MemoryHashMapUpdate, ServiceError>;
    /// Removes a hash-map item.
    fn hash_remove(&self, name: &str, key: &str, now_ms: i64) -> Result<(), ServiceError>;
    /// Lists hash-map pages.
    fn hash_list(
        &self,
        name: &str,
        count: usize,
        now_ms: i64,
    ) -> Result<ServicePages, ServiceError>;
}

/// The Messaging backend used by the server script API.
pub trait MessagingProvider {
    /// Publishes one message.
    fn publish(&self, topic: &str, message: &ServiceValue, now_ms: i64)
    -> Result<(), ServiceError>;
    /// Registers a subscription and returns its provider identity.
    fn subscribe(&self, topic: &str, now_ms: i64) -> Result<u64, ServiceError>;
    /// Disconnects a subscription immediately.
    fn disconnect(&self, subscription: u64);
    /// Collects messages for the Heartbeat delivery pass.
    fn deliver(&self, now_ms: i64) -> Vec<MessageDelivery>;
    /// Number of active subscriptions.
    fn active_subscriptions(&self) -> usize;
    /// Persists the per-server cursors.
    fn persist_cursors(&self) -> Result<(), ServiceError>;
}

/// The HttpService backend used by the script API.
pub trait HttpProvider {
    /// The script-visible `HttpEnabled` value.
    fn http_enabled(&self) -> bool;
    /// Host-only `HttpEnabled` write.
    fn set_http_enabled(&self, enabled: bool);
    /// The canonical JSON encoder.
    fn json_encode(&self, value: &ServiceValue) -> Result<String, ServiceError>;
    /// The canonical JSON decoder.
    fn json_decode(&self, input: &[u8]) -> Result<ServiceValue, ServiceError>;
    /// A version-4 GUID.
    fn generate_guid(&self, wrap_in_curly_braces: bool) -> String;
    /// RFC 3986 percent-encoding for a byte string.
    fn url_encode(&self, input: &[u8]) -> String;
    /// Checks the three network gates in documented order.
    fn check_network(&self, client: bool) -> Result<(), ServiceError>;
    /// One `RequestAsync` call.
    fn request(
        &self,
        client: bool,
        options: &ServiceTable,
        now_ms: i64,
    ) -> Result<HttpResponseView, ServiceError>;
    /// One `GetAsync` call.
    fn get(
        &self,
        client: bool,
        url: &str,
        headers: &ServiceTable,
        now_ms: i64,
    ) -> Result<Vec<u8>, ServiceError>;
    /// One `PostAsync` call.
    #[allow(clippy::too_many_arguments)]
    fn post(
        &self,
        client: bool,
        url: &str,
        data: &[u8],
        content_type: &str,
        compress: bool,
        headers: &ServiceTable,
        now_ms: i64,
    ) -> Result<Vec<u8>, ServiceError>;
}

/// The TeleportService backend used by the script API.
pub trait TeleportProvider {
    /// Whether the offline deny policy is active.
    fn disabled(&self) -> bool;
    /// One `TeleportAsync` call.
    fn teleport_async(
        &self,
        place_id: i64,
        players: &[u64],
        options: &ServiceTable,
        now_ms: i64,
    ) -> Result<TeleportAsyncOutcome, ServiceError>;
    /// One `ReserveServerAsync` call.
    fn reserve_server_async(
        &self,
        place_id: i64,
        now_ms: i64,
    ) -> Result<(String, String), ServiceError>;
    /// One `GetPlayerPlaceInstanceAsync` call.
    fn player_place_instance(
        &self,
        user_id: i64,
        now_ms: i64,
    ) -> Result<Option<(u64, String)>, ServiceError>;
    /// Drains asynchronous events at the post-simulation point.
    fn drain_events(&self, now_ms: i64) -> Vec<ServiceEvent>;
    /// A client teleport setting.
    fn get_setting(&self, key: &str) -> Option<ServiceValue>;
    /// Stores a client teleport setting.
    fn set_setting(&self, key: &str, value: ServiceValue);
    /// The local player's arrival payload.
    fn local_player_teleport_data(&self) -> Option<ServiceValue>;
}

/// The MarketplaceService backend used by the script API.
pub trait MarketplaceProvider {
    /// Whether the offline deny policy is active.
    fn disabled(&self) -> bool;
    /// Product information.
    fn get_product_info(&self, id: i64, info_type: &str) -> Result<ServiceTable, ServiceError>;
    /// Developer products, as one finished page sequence.
    fn developer_products(&self) -> ServicePages;
    /// Game-pass ownership.
    fn user_owns_game_pass(&self, user_id: i64, game_pass_id: i64) -> bool;
    /// Asset ownership.
    fn player_owns_asset(&self, user_id: i64, asset_id: i64) -> bool;
    /// Bundle ownership.
    fn player_owns_bundle(&self, user_id: i64, bundle_id: i64) -> bool;
    /// Queues one prompt.
    fn prompt(&self, kind: PromptEventKind, player: u64, item: u64) -> Result<(), ServiceError>;
    /// Resolves queued prompts at Heartbeat.
    fn resolve_prompts(&self, now_ms: i64) -> Vec<ServiceEvent>;
    /// A player's simulated balance.
    fn balance(&self, player: u64) -> Option<i64>;
    /// Marks one open receipt granted.
    fn acknowledge_receipt(&self, purchase_id: &str) -> Result<bool, ServiceError>;
}

/// The installed service backends and the deterministic service clock.
pub trait ServiceRuntime {
    /// The current service time in milliseconds.
    fn now_ms(&self) -> i64;
    /// Sets the simulated elapsed time from the script host clock.
    fn set_elapsed_ms(&self, elapsed_ms: i64);
    /// The `BindToClose` wait budget in milliseconds. Defaults to 30 seconds.
    fn shutdown_timeout_ms(&self) -> i64 {
        30_000
    }
    /// The DataStore backend, when installed.
    fn data_store(&self) -> Option<Rc<dyn DataStoreProvider>> {
        None
    }
    /// The MemoryStore backend, when installed.
    fn memory_store(&self) -> Option<Rc<dyn MemoryStoreProvider>> {
        None
    }
    /// The Messaging backend, when installed.
    fn messaging(&self) -> Option<Rc<dyn MessagingProvider>> {
        None
    }
    /// The HttpService backend, when installed.
    fn http(&self) -> Option<Rc<dyn HttpProvider>> {
        None
    }
    /// The TeleportService backend, when installed.
    fn teleport(&self) -> Option<Rc<dyn TeleportProvider>> {
        None
    }
    /// The MarketplaceService backend, when installed.
    fn marketplace(&self) -> Option<Rc<dyn MarketplaceProvider>> {
        None
    }
}

/// Converts a Luau value into the provider value model.
///
/// Tables are walked with cycle detection; an unsupported kind keeps its
/// canonical type name so the provider's encoder can produce the exact
/// service error. Table identity and metatables are not carried.
pub(crate) fn lua_to_service(
    _host: &Rc<RefCell<HostState>>,
    value: &Value,
) -> mlua::Result<ServiceValue> {
    let mut active = Vec::new();
    lua_to_service_inner(value, &mut active, 0)
}

fn lua_to_service_inner(
    value: &Value,
    active: &mut Vec<usize>,
    depth: usize,
) -> mlua::Result<ServiceValue> {
    Ok(match value {
        Value::Nil => ServiceValue::Null,
        Value::Boolean(value) => ServiceValue::Bool(*value),
        Value::Integer(value) => ServiceValue::Number(*value as f64),
        Value::Number(value) => ServiceValue::Number(*value),
        Value::String(value) => ServiceValue::String(value.as_bytes().to_vec()),
        Value::Buffer(value) => ServiceValue::Buffer(value.to_vec()),
        Value::Table(table) => {
            if depth > 400 {
                // The canonical encoder reports the depth error; stop the
                // walk here so a hostile input cannot exhaust the Rust stack.
                return Ok(ServiceValue::Table(ServiceTable::new()));
            }
            let pointer = table.to_pointer() as usize;
            if active.contains(&pointer) {
                return Ok(ServiceValue::Cyclic);
            }
            active.push(pointer);
            let mut converted = ServiceTable::new();
            for pair in table.clone().pairs::<Value, Value>() {
                let (key, value) = pair?;
                let key = match key {
                    Value::Integer(number) => ServiceKey::number(number as f64),
                    Value::Number(number) => ServiceKey::number(number),
                    Value::String(text) => ServiceKey::string(text.as_bytes().to_vec()),
                    Value::Nil => continue,
                    _ => ServiceKey::Unsupported,
                };
                let value = lua_to_service_inner(&value, active, depth + 1)?;
                converted.insert(key, value);
            }
            active.pop();
            ServiceValue::Table(converted)
        }
        Value::Function(_) => ServiceValue::Unsupported(ServiceUnsupported::Function),
        Value::Thread(_) => ServiceValue::Unsupported(ServiceUnsupported::Thread),
        Value::UserData(userdata) => classify_userdata(userdata),
        _ => ServiceValue::Unsupported(ServiceUnsupported::Userdata),
    })
}

/// Classifies one userdata value for the service boundary.
fn classify_userdata(userdata: &AnyUserData) -> ServiceValue {
    if userdata.is::<InstanceData>() {
        ServiceValue::Unsupported(ServiceUnsupported::Instance)
    } else if userdata.is::<enum_api::EnumItemData>() {
        ServiceValue::Unsupported(ServiceUnsupported::EnumItem)
    } else if userdata.is::<signal_api::SignalData>() {
        ServiceValue::Unsupported(ServiceUnsupported::Signal)
    } else if userdata.is::<signal_api::ConnectionData>() {
        ServiceValue::Unsupported(ServiceUnsupported::Connection)
    } else {
        ServiceValue::Unsupported(ServiceUnsupported::Userdata)
    }
}

/// Converts a provider value into a fresh Luau value.
pub(crate) fn service_to_lua(lua: &Lua, value: &ServiceValue) -> mlua::Result<Value> {
    Ok(match value {
        ServiceValue::Null => Value::Nil,
        ServiceValue::Bool(value) => Value::Boolean(*value),
        ServiceValue::Number(value) => Value::Number(*value),
        ServiceValue::String(bytes) => Value::String(lua.create_string(bytes)?),
        ServiceValue::Buffer(bytes) => Value::Buffer(lua.create_buffer(bytes)?),
        ServiceValue::Table(table) => {
            let target = lua.create_table()?;
            for (key, value) in table.entries() {
                let value = service_to_lua(lua, value)?;
                match key {
                    ServiceKey::Number(number) => target.set(*number, value)?,
                    ServiceKey::String(bytes) => {
                        target.set(lua.create_string(bytes)?, value)?;
                    }
                    ServiceKey::Unsupported => {}
                }
            }
            Value::Table(target)
        }
        ServiceValue::Cyclic | ServiceValue::Unsupported(_) => Value::Nil,
    })
}

/// A Luau pack used by the service method wrapper.
///
/// The wrapper returns the packed values, or raises `pack.err`.
pub(crate) fn pack(lua: &Lua, values: impl IntoIterator<Item = Value>) -> mlua::Result<Value> {
    let table = lua.create_table()?;
    let mut count = 0i64;
    for value in values {
        count += 1;
        table.set(count, value)?;
    }
    table.set("n", count)?;
    Ok(Value::Table(table))
}

/// A error pack the wrapper raises with `error(pack.err, 0)`.
pub(crate) fn pack_error(lua: &Lua, error: &ServiceError) -> mlua::Result<Value> {
    let table = lua.create_table()?;
    table.set("err", error.message())?;
    table.set("n", 0i64)?;
    Ok(Value::Table(table))
}

/// Packs one optional value pair returned by a data-store read.
pub(crate) fn pack_read(
    lua: &Lua,
    value: Option<(ServiceValue, Option<KeyInfo>)>,
    host: &Rc<RefCell<HostState>>,
) -> mlua::Result<Value> {
    match value {
        None => pack(lua, [Value::Nil, Value::Nil]),
        Some((value, info)) => {
            let value = service_to_lua(lua, &value)?;
            let info = match info {
                Some(info) => key_info_value(lua, host, &info)?,
                None => Value::Nil,
            };
            pack(lua, [value, info])
        }
    }
}

/// Creates a `DataStoreKeyInfo` instance carrying one version's metadata.
pub(crate) fn key_info_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    info: &KeyInfo,
) -> mlua::Result<Value> {
    let dom = host.borrow().dom.clone();
    let instance = dom
        .create_for_load("DataStoreKeyInfo")
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    let referent = instance.referent();
    instance
        .load_property("Version", Variant::String(info.version.clone()))
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    instance
        .load_property("CreatedTime", Variant::Int64(info.created_ms))
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    instance
        .load_property("UpdatedTime", Variant::Int64(info.updated_ms))
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    host.borrow_mut()
        .service_host
        .key_infos
        .insert(referent, info.clone());
    let value = instance_api::instance_value(lua, host, &instance)?;
    Ok(Value::UserData(value))
}

/// A page object's backend snapshot.
#[derive(Debug, Clone, Default)]
pub(crate) struct PageState {
    pub(crate) pages: Vec<Vec<ServiceValue>>,
    pub(crate) cursors: Vec<String>,
    pub(crate) index: usize,
}

impl PageState {
    /// Builds a page state from a provider sequence.
    pub(crate) fn new(pages: &ServicePages) -> Self {
        if pages.pages.is_empty() {
            Self {
                pages: vec![Vec::new()],
                cursors: vec![String::new()],
                index: 0,
            }
        } else {
            Self {
                pages: pages.pages.clone(),
                cursors: pages.cursors.clone(),
                index: 0,
            }
        }
    }

    /// Whether the current page is the last.
    pub(crate) fn is_finished(&self) -> bool {
        self.index + 1 >= self.pages.len()
    }

    /// The current page.
    pub(crate) fn current(&self) -> &[ServiceValue] {
        &self.pages[self.index]
    }

    /// The current page's cursor.
    pub(crate) fn cursor(&self) -> &str {
        self.cursors
            .get(self.index)
            .map(String::as_str)
            .unwrap_or_default()
    }

    /// Advances one page.
    pub(crate) fn advance(&mut self) -> Result<(), ServiceError> {
        if self.is_finished() {
            return Err(ServiceError::new("N/A: No pages to advance to."));
        }
        self.index += 1;
        Ok(())
    }
}

/// A bound shutdown callback.
pub(crate) struct BindToCloseEntry {
    pub(crate) callback: Function,
    pub(crate) takes_reason: bool,
}

/// One registered receipt handler.
pub(crate) struct ReceiptHandler {
    pub(crate) connection: u64,
    pub(crate) products: Option<Vec<u64>>,
    pub(crate) callback: Function,
}

/// One messaging subscription and its host connection.
pub(crate) struct Subscription {
    pub(crate) connection: u64,
    pub(crate) callback: Function,
    pub(crate) script: Option<rbx_variant::Ref>,
}

/// One parked service call.
pub(crate) struct ServiceWait {
    pub(crate) thread: u64,
    pub(crate) ticket: Option<ServiceTicket>,
    pub(crate) due_ms: Option<i64>,
    pub(crate) retry: Retry,
}

/// How to re-run a parked service call.
#[derive(Clone)]
pub(crate) enum Retry {
    /// A queued standard-store read.
    Get {
        ordered: bool,
        name: String,
        scope: String,
        all_scopes: bool,
        key: String,
        use_cache: bool,
    },
    /// A queued standard-store write.
    Set {
        ordered: bool,
        name: String,
        scope: String,
        all_scopes: bool,
        key: String,
        value: ServiceValue,
        user_ids: Vec<u64>,
        metadata: ServiceTable,
    },
    /// A queued increment.
    Increment {
        ordered: bool,
        name: String,
        scope: String,
        all_scopes: bool,
        key: String,
        delta: f64,
        user_ids: Vec<u64>,
        metadata: ServiceTable,
    },
    /// A queued remove.
    Remove {
        ordered: bool,
        name: String,
        scope: String,
        all_scopes: bool,
        key: String,
    },
    /// A queued update.
    Update {
        ordered: bool,
        name: String,
        scope: String,
        all_scopes: bool,
        key: String,
        callback: Function,
    },
    /// A queued version read.
    GetVersion {
        name: String,
        scope: String,
        all_scopes: bool,
        key: String,
        version: String,
    },
    /// A queued version-at-time read.
    GetVersionAtTime {
        name: String,
        scope: String,
        all_scopes: bool,
        key: String,
        timestamp: i64,
    },
    /// A queued version removal.
    RemoveVersion {
        name: String,
        scope: String,
        all_scopes: bool,
        key: String,
        version: String,
    },
    /// A queued key listing.
    ListKeys {
        name: String,
        scope: String,
        all_scopes: bool,
        prefix: String,
        page_size: u32,
        cursor: Option<String>,
        exclude_deleted: bool,
    },
    /// A queued version listing.
    ListVersions {
        name: String,
        scope: String,
        all_scopes: bool,
        key: String,
        ascending: bool,
        min_date: Option<i64>,
        max_date: Option<i64>,
        page_size: u32,
    },
    /// A queued data-store listing.
    ListStores {
        prefix: String,
        page_size: u32,
        cursor: Option<String>,
    },
    /// A queued ordered-store page read.
    GetSorted {
        name: String,
        scope: String,
        ascending: bool,
        page_size: u32,
        min_value: Option<f64>,
        max_value: Option<f64>,
    },
    /// A queued ordered-store batch read.
    BatchGet {
        name: String,
        scope: String,
        keys: Vec<String>,
    },
    /// A queue read waiting for a poll or deadline.
    QueueRead {
        name: String,
        visibility_ms: i64,
        count: i64,
        all_or_nothing: bool,
        deadline_ms: Option<i64>,
    },
}

/// The provider identity a data-store object was opened with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StoreIdentity {
    /// A standard `DataStore`.
    Standard {
        /// Store name.
        name: String,
        /// Store scope.
        scope: String,
        /// Whether the object is an `AllScopes` view.
        all_scopes: bool,
    },
    /// An `OrderedDataStore`.
    Ordered {
        /// Store name.
        name: String,
        /// Store scope.
        scope: String,
    },
}

/// Host-owned state for the installed service backends.
#[derive(Default)]
pub(crate) struct HostServices {
    /// Standard-store objects by `(name, scope, allScopes)`.
    pub(crate) stores: std::collections::HashMap<(String, String, bool), rbx_variant::Ref>,
    /// Ordered-store objects by `(name, scope)`.
    pub(crate) ordered_stores: std::collections::HashMap<(String, String), rbx_variant::Ref>,
    /// The identity behind each data-store object.
    pub(crate) store_identities: std::collections::HashMap<rbx_variant::Ref, StoreIdentity>,
    /// The `(name, visibility_ms)` behind each queue object.
    pub(crate) queue_identities: std::collections::HashMap<rbx_variant::Ref, (String, i64)>,
    /// The structure name behind each sorted-map object.
    pub(crate) sorted_identities: std::collections::HashMap<rbx_variant::Ref, String>,
    /// The structure name behind each hash-map object.
    pub(crate) hash_identities: std::collections::HashMap<rbx_variant::Ref, String>,
    /// Queue objects by `(name, visibility_ms)`.
    pub(crate) queues: std::collections::HashMap<(String, i64), rbx_variant::Ref>,
    /// Sorted-map objects by name.
    pub(crate) sorted_maps: std::collections::HashMap<String, rbx_variant::Ref>,
    /// Hash-map objects by name.
    pub(crate) hash_maps: std::collections::HashMap<String, rbx_variant::Ref>,
    /// Metadata stored on an options instance.
    pub(crate) option_metadata: std::collections::HashMap<rbx_variant::Ref, ServiceTable>,
    /// Key info behind each `DataStoreKeyInfo` instance.
    pub(crate) key_infos: std::collections::HashMap<rbx_variant::Ref, KeyInfo>,
    /// Backend snapshots behind page objects.
    pub(crate) pages: std::collections::HashMap<rbx_variant::Ref, PageState>,
    /// Parked calls.
    pub(crate) waits: Vec<ServiceWait>,
    /// `BindToClose` callbacks in registration order.
    pub(crate) bindings: Vec<BindToCloseEntry>,
    /// Parked messaging subscriptions.
    pub(crate) subscriptions: std::collections::HashMap<u64, Subscription>,
    /// Connection id to provider subscription id.
    pub(crate) subscription_connections: std::collections::HashMap<u64, u64>,
    /// Bound developer-product receipt handlers in registration order.
    pub(crate) receipt_handlers: Vec<ReceiptHandler>,
    /// Teleport data stored on each `TeleportOptions` instance.
    pub(crate) teleport_option_data: std::collections::HashMap<rbx_variant::Ref, ServiceValue>,
    /// The currently assigned `ProcessReceipt` callback.
    pub(crate) process_receipt: Option<Function>,
    /// Prompts that have no purchase backend, resolved at the next Heartbeat.
    pub(crate) pending_prompts: Vec<PendingPrompt>,
    /// Legacy `Player:Save*` values, keyed by player and key.
    pub(crate) player_values:
        std::collections::HashMap<(rbx_variant::Ref, String), rbx_variant::Variant>,
    /// The service time of the last `PromptAgeCheck` per player.
    pub(crate) age_check_prompts: std::collections::HashMap<rbx_variant::Ref, f64>,
    /// Extra replication foci per player, in the order they were added.
    pub(crate) replication_foci: std::collections::HashMap<rbx_variant::Ref, Vec<rbx_variant::Ref>>,
    /// The visible self-view position, or `None` while the view is hidden.
    pub(crate) self_view: Option<u32>,
    /// The mock selfie image set through `AvatarCreationService`.
    pub(crate) mock_selfie: Option<rbx_variant::Ref>,
    /// Whether the server is closing.
    pub(crate) closing: bool,
    /// Whether the shutdown wait budget has expired.
    pub(crate) timed_out: bool,
    /// Whether the shutdown sequence completed.
    pub(crate) closed: bool,
    /// The close reason passed to callbacks.
    pub(crate) close_reason: u32,
}

impl HostServices {
    /// Whether the service state is past the shutdown wait.
    pub(crate) fn inaccessible(&self) -> bool {
        self.timed_out || self.closed
    }
}
