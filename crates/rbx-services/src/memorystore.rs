//! Local MemoryStore queues, sorted maps and hash maps.
//!
//! Every item carries an absolute service-time expiry. Queue reads also mark
//! items invisible for the reading object's visibility timeout. Files are
//! created lazily and every operation is atomic per structure under the file
//! lock.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::datastore::Pages;
use crate::error::ServiceError;
use crate::json;
use crate::path::percent_encode;
use crate::root::{DataRoot, write_atomic};
use crate::value::Value;

/// The supported MemoryStore file format.
pub const MEMORYSTORE_FORMAT: u32 = 1;
/// The maximum key and structure-name length in Unicode scalar values.
pub const MEMORY_KEY_LIMIT: usize = 128;
/// The maximum serialised value size.
pub const MEMORY_VALUE_LIMIT: usize = 32_768;
/// The maximum expiration in seconds (45 days).
pub const MAX_EXPIRATION_SECONDS: i64 = 3_888_000;
/// The default expiration in seconds.
pub const DEFAULT_EXPIRATION_SECONDS: i64 = 3_888_000;
/// The maximum items in one structure.
pub const MAX_STRUCTURE_ITEMS: usize = 1_000_000;
/// The maximum key-plus-value bytes in one structure.
pub const MAX_STRUCTURE_BYTES: usize = 100 * 1024 * 1024;

/// A memory-store value model sort key.
#[derive(Debug, Clone, PartialEq)]
pub enum SortKey {
    /// A finite number.
    Number(f64),
    /// A string.
    String(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum StoredSortKey {
    Number { value: f64 },
    String { value: String },
    None,
}

impl StoredSortKey {
    fn from_public(key: Option<&SortKey>) -> Self {
        match key {
            Some(SortKey::Number(value)) => Self::Number { value: *value },
            Some(SortKey::String(value)) => Self::String {
                value: value.clone(),
            },
            None => Self::None,
        }
    }

    fn to_public(&self) -> Option<SortKey> {
        match self {
            Self::Number { value } => Some(SortKey::Number(*value)),
            Self::String { value } => Some(SortKey::String(value.clone())),
            Self::None => None,
        }
    }

    fn category(&self) -> u8 {
        match self {
            Self::Number { .. } => 0,
            Self::String { .. } => 1,
            Self::None => 2,
        }
    }
}

/// A `GetRangeAsync` bound.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RangeBound {
    /// The key part; a missing key compares as the empty string.
    pub key: Option<String>,
    /// The sort-key part; a missing sort key is the no-sort-key category.
    pub sort_key: Option<SortKey>,
}

impl RangeBound {
    /// Whether the bound carries neither field and is therefore nil.
    pub fn is_empty(&self) -> bool {
        self.key.is_none() && self.sort_key.is_none()
    }
}

/// The direction of a `GetRangeAsync`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortDirection {
    /// Ascending.
    Ascending,
    /// Descending.
    Descending,
}

/// One sorted-map range entry.
#[derive(Debug, Clone, PartialEq)]
pub struct SortedMapEntry {
    /// The key.
    pub key: String,
    /// The decoded value.
    pub value: Value,
    /// The sort key, if any.
    pub sort_key: Option<SortKey>,
}

/// The result of a sorted-map `UpdateAsync`.
#[derive(Debug, Clone, PartialEq)]
pub enum SortedMapUpdate {
    /// The callback wrote a value.
    Written {
        /// The final value.
        value: Value,
        /// The final sort key.
        sort_key: Option<SortKey>,
    },
    /// The callback returned nil.
    Cancelled,
}

/// The result of a hash-map `UpdateAsync`.
#[derive(Debug, Clone, PartialEq)]
pub enum HashMapUpdate {
    /// The callback wrote a value.
    Written(Value),
    /// The callback returned nil.
    Cancelled,
}

/// What a memory-store update callback returns.
#[derive(Debug, Clone, PartialEq)]
pub enum MemoryUpdateDecision {
    /// Store the value.
    Write {
        /// The new value.
        value: Value,
        /// The new sort key (sorted maps only).
        sort_key: Option<SortKey>,
    },
    /// Cancel with no write.
    Cancel,
}

/// One queue read attempt.
#[derive(Debug, Clone, PartialEq)]
pub struct QueueRead {
    /// The decoded values in read order.
    pub values: Vec<Value>,
    /// The group id, or the empty string for an empty read.
    pub id: String,
    /// When the host should retry, or `None` when the read is finished.
    pub next_poll_ms: Option<i64>,
    /// The caller's wait deadline, or `None` for an indefinite wait.
    pub deadline_ms: Option<i64>,
}

/// The hash-map pages type.
pub type MemoryStoreHashMapPages = Pages<(String, Value)>;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct QueueFile {
    format: u32,
    kind: String,
    name: String,
    next_item_seq: u64,
    next_read_seq: u64,
    items: Vec<QueueItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct QueueItem {
    seq: u64,
    value_json: String,
    priority: f64,
    added_ms: i64,
    expires_ms: i64,
    read_id: String,
    invisible_until_ms: i64,
}

impl QueueFile {
    fn new(name: &str) -> Self {
        Self {
            format: MEMORYSTORE_FORMAT,
            kind: "queue".to_owned(),
            name: name.to_owned(),
            next_item_seq: 1,
            next_read_seq: 1,
            items: Vec::new(),
        }
    }

    fn validate(&self, name: &str) -> Result<(), ServiceError> {
        if self.format != MEMORYSTORE_FORMAT || self.kind != "queue" || self.name != name {
            return Err(ServiceError::symbolic(
                "InternalError",
                "malformed backend file",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SortedMapFile {
    format: u32,
    kind: String,
    name: String,
    items: BTreeMap<String, SortedMapItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct SortedMapItem {
    value_json: String,
    sort_key: StoredSortKey,
    expires_ms: i64,
    updated_ms: i64,
}

impl SortedMapFile {
    fn new(name: &str) -> Self {
        Self {
            format: MEMORYSTORE_FORMAT,
            kind: "sorted-map".to_owned(),
            name: name.to_owned(),
            items: BTreeMap::new(),
        }
    }

    fn validate(&self, name: &str) -> Result<(), ServiceError> {
        if self.format != MEMORYSTORE_FORMAT || self.kind != "sorted-map" || self.name != name {
            return Err(ServiceError::symbolic(
                "InternalError",
                "malformed backend file",
            ));
        }
        Ok(())
    }

    fn prune(&mut self, now_ms: i64) -> bool {
        let before = self.items.len();
        self.items.retain(|_, item| item.expires_ms > now_ms);
        self.items.len() != before
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct HashMapFile {
    format: u32,
    kind: String,
    name: String,
    items: BTreeMap<String, HashMapItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct HashMapItem {
    value_json: String,
    expires_ms: i64,
    updated_ms: i64,
}

impl HashMapFile {
    fn new(name: &str) -> Self {
        Self {
            format: MEMORYSTORE_FORMAT,
            kind: "hash-map".to_owned(),
            name: name.to_owned(),
            items: BTreeMap::new(),
        }
    }

    fn validate(&self, name: &str) -> Result<(), ServiceError> {
        if self.format != MEMORYSTORE_FORMAT || self.kind != "hash-map" || self.name != name {
            return Err(ServiceError::symbolic(
                "InternalError",
                "malformed backend file",
            ));
        }
        Ok(())
    }

    fn prune(&mut self, now_ms: i64) -> bool {
        let before = self.items.len();
        self.items.retain(|_, item| item.expires_ms > now_ms);
        self.items.len() != before
    }
}

#[derive(Debug)]
struct ServiceInner {
    root: DataRoot,
    conflicts: Mutex<HashMap<String, u32>>,
}

/// The local MemoryStore service.
#[derive(Debug, Clone)]
pub struct MemoryStoreService {
    inner: Arc<ServiceInner>,
}

impl MemoryStoreService {
    /// Creates a service.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            inner: Arc::new(ServiceInner {
                root: DataRoot::new(root),
                conflicts: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// The data root.
    pub fn root(&self) -> &DataRoot {
        &self.inner.root
    }

    /// Test hook: force conflicts for a structure/key update.
    pub fn force_memorystore_conflicts(&self, structure: &str, key: &str, count: u32) {
        self.inner
            .conflicts
            .lock()
            .expect("conflict hook")
            .insert(format!("{structure}\u{0}{key}"), count);
    }

    fn take_conflict(&self, structure: &str, key: &str) -> bool {
        let mut hooks = self.inner.conflicts.lock().expect("conflict hook");
        match hooks.get_mut(&format!("{structure}\u{0}{key}")) {
            Some(remaining) if *remaining > 0 => {
                *remaining -= 1;
                true
            }
            _ => false,
        }
    }

    /// Opens a queue. `invisibility_timeout` is in seconds and defaults to 30.
    pub fn get_queue(
        &self,
        name: &str,
        invisibility_timeout: Option<f64>,
    ) -> Result<MemoryStoreQueue, ServiceError> {
        validate_name(name)?;
        let timeout = match invisibility_timeout {
            None => 30.0,
            Some(value) if value.is_finite() && value > 0.0 => value,
            Some(_) => {
                return Err(ServiceError::symbolic(
                    "InvalidRequest",
                    "invisibilityTimeout must be positive.",
                ));
            }
        };
        let seconds = timeout.ceil().min(MAX_EXPIRATION_SECONDS as f64);
        Ok(MemoryStoreQueue {
            service: self.clone(),
            name: name.to_owned(),
            invisibility_ms: (seconds as i64).saturating_mul(1000),
        })
    }

    /// Opens a sorted map.
    pub fn get_sorted_map(&self, name: &str) -> Result<MemoryStoreSortedMap, ServiceError> {
        validate_name(name)?;
        Ok(MemoryStoreSortedMap {
            service: self.clone(),
            name: name.to_owned(),
        })
    }

    /// Opens a hash map.
    pub fn get_hash_map(&self, name: &str) -> Result<MemoryStoreHashMap, ServiceError> {
        validate_name(name)?;
        Ok(MemoryStoreHashMap {
            service: self.clone(),
            name: name.to_owned(),
        })
    }
}

/// A local MemoryStore queue.
#[derive(Debug, Clone)]
pub struct MemoryStoreQueue {
    service: MemoryStoreService,
    name: String,
    invisibility_ms: i64,
}

impl MemoryStoreQueue {
    /// The structure name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The captured visibility timeout in milliseconds.
    pub fn invisibility_ms(&self) -> i64 {
        self.invisibility_ms
    }

    fn relative(&self) -> String {
        format!("memorystore/queue/{}.json", percent_encode(&self.name))
    }

    /// `AddAsync`.
    pub fn add_async(
        &self,
        now_ms: i64,
        value: &Value,
        expiration_seconds: Option<i64>,
        priority: Option<f64>,
    ) -> Result<(), ServiceError> {
        let priority = priority.unwrap_or(0.0);
        if !priority.is_finite() {
            return Err(ServiceError::symbolic(
                "InvalidRequest",
                "priority must be finite.",
            ));
        }
        let expiration = expiration_seconds.unwrap_or(DEFAULT_EXPIRATION_SECONDS);
        validate_expiration(expiration)?;
        let value_json = encode_value(value)?;
        let relative = self.relative();
        let name = self.name.clone();
        with_queue_file(&self.service, &relative, &name, |file| {
            file.items.retain(|item| item.expires_ms > now_ms);
            let seq = file.next_item_seq.max(1);
            file.next_item_seq = seq.saturating_add(1);
            file.items.push(QueueItem {
                seq,
                value_json,
                priority,
                added_ms: now_ms,
                expires_ms: now_ms.saturating_add(expiration.saturating_mul(1000)),
                read_id: String::new(),
                invisible_until_ms: 0,
            });
            check_structure_limits("queue", file.items.len(), queue_bytes(file))?;
            Ok(((), true))
        })
    }

    /// `ReadAsync`. A positive or negative wait is represented by
    /// [`QueueRead::next_poll_ms`]; the host retries with
    /// [`MemoryStoreQueue::read_continue`] at that service time.
    pub fn read_async(
        &self,
        now_ms: i64,
        count: i64,
        all_or_nothing: bool,
        wait_timeout: f64,
    ) -> Result<QueueRead, ServiceError> {
        if !wait_timeout.is_finite() && wait_timeout != -1.0 {
            return Err(ServiceError::symbolic(
                "InvalidRequest",
                "waitTimeout must be finite.",
            ));
        }
        let deadline = if wait_timeout > 0.0 {
            Some(now_ms.saturating_add((wait_timeout * 1000.0) as i64))
        } else if wait_timeout == 0.0 {
            Some(now_ms)
        } else {
            None
        };
        self.read_continue(now_ms, count, all_or_nothing, deadline)
    }

    /// Continues a waited read. `deadline_ms` is the original deadline (or
    /// `None` for an indefinite wait); the next poll is two seconds later,
    /// capped by the deadline.
    pub fn read_continue(
        &self,
        now_ms: i64,
        count: i64,
        all_or_nothing: bool,
        deadline_ms: Option<i64>,
    ) -> Result<QueueRead, ServiceError> {
        if !(1..=100).contains(&count) {
            return Err(ServiceError::symbolic(
                "InvalidRequest",
                "count must be between 1 and 100.",
            ));
        }
        if let Some(read) = self.read_attempt(now_ms, count, all_or_nothing)? {
            return Ok(read);
        }
        if let Some(deadline) = deadline_ms
            && now_ms >= deadline
        {
            return Ok(QueueRead {
                values: Vec::new(),
                id: String::new(),
                next_poll_ms: None,
                deadline_ms: Some(deadline),
            });
        }
        let next_poll = deadline_ms
            .map(|deadline| now_ms.saturating_add(2_000).min(deadline))
            .unwrap_or(now_ms.saturating_add(2_000));
        Ok(QueueRead {
            values: Vec::new(),
            id: String::new(),
            next_poll_ms: Some(next_poll),
            deadline_ms,
        })
    }

    fn read_attempt(
        &self,
        now_ms: i64,
        count: i64,
        all_or_nothing: bool,
    ) -> Result<Option<QueueRead>, ServiceError> {
        let relative = self.relative();
        let name = self.name.clone();
        with_queue_file(&self.service, &relative, &name, |file| {
            file.items.retain(|item| item.expires_ms > now_ms);
            let mut visible: Vec<usize> = file
                .items
                .iter()
                .enumerate()
                .filter(|(_, item)| item.expires_ms > now_ms && item.invisible_until_ms <= now_ms)
                .map(|(index, _)| index)
                .collect();
            visible.sort_by(|left, right| {
                let left = &file.items[*left];
                let right = &file.items[*right];
                let right_priority = if right.priority == 0.0 {
                    0.0
                } else {
                    right.priority
                };
                let left_priority = if left.priority == 0.0 {
                    0.0
                } else {
                    left.priority
                };
                right_priority
                    .total_cmp(&left_priority)
                    .then_with(|| left.seq.cmp(&right.seq))
            });
            let enough = visible.len() >= count as usize;
            if (all_or_nothing && !enough) || visible.is_empty() {
                return Ok((None, false));
            }
            let selected: Vec<usize> = visible.into_iter().take(count as usize).collect();
            let read_seq = file.next_read_seq.max(1);
            file.next_read_seq = read_seq.saturating_add(1);
            let first = file.items[selected[0]].seq;
            let last = file.items[*selected.last().expect("selected")].seq;
            let id = format!("q{read_seq}-{first}-{last}");
            let mut values = Vec::with_capacity(selected.len());
            for index in &selected {
                let item = &mut file.items[*index];
                values.push(json::decode(item.value_json.as_bytes()).map_err(|_| {
                    ServiceError::symbolic("InternalError", "malformed backend file")
                })?);
                item.read_id = id.clone();
                item.invisible_until_ms = now_ms.saturating_add(self.invisibility_ms);
            }
            Ok((
                Some(QueueRead {
                    values,
                    id,
                    next_poll_ms: None,
                    deadline_ms: None,
                }),
                true,
            ))
        })
    }

    /// `RemoveAsync`.
    pub fn remove_async(&self, now_ms: i64, id: &str) -> Result<(), ServiceError> {
        if id.is_empty() {
            return Ok(());
        }
        let relative = self.relative();
        let name = self.name.clone();
        with_queue_file(&self.service, &relative, &name, |file| {
            let before = file.items.len();
            file.items
                .retain(|item| !(item.read_id == id && item.invisible_until_ms > now_ms));
            Ok(((), file.items.len() != before))
        })
    }

    /// `GetSizeAsync`.
    pub fn get_size_async(
        &self,
        now_ms: i64,
        exclude_invisible: bool,
    ) -> Result<usize, ServiceError> {
        let relative = self.relative();
        let name = self.name.clone();
        with_queue_file(&self.service, &relative, &name, |file| {
            file.items.retain(|item| item.expires_ms > now_ms);
            let size = file
                .items
                .iter()
                .filter(|item| {
                    item.expires_ms > now_ms
                        && (!exclude_invisible || item.invisible_until_ms <= now_ms)
                })
                .count();
            Ok((size, false))
        })
    }
}

fn queue_bytes(file: &QueueFile) -> usize {
    file.items.iter().map(|item| item.value_json.len()).sum()
}

/// A local MemoryStore sorted map.
#[derive(Debug, Clone)]
pub struct MemoryStoreSortedMap {
    service: MemoryStoreService,
    name: String,
}

impl MemoryStoreSortedMap {
    /// The structure name.
    pub fn name(&self) -> &str {
        &self.name
    }

    fn relative(&self) -> String {
        format!("memorystore/sorted-map/{}.json", percent_encode(&self.name))
    }

    /// `SetAsync`.
    pub fn set_async(
        &self,
        now_ms: i64,
        key: &str,
        value: &Value,
        expiration_seconds: Option<i64>,
        sort_key: Option<SortKey>,
    ) -> Result<bool, ServiceError> {
        validate_key(key)?;
        let expiration = expiration_seconds.unwrap_or(DEFAULT_EXPIRATION_SECONDS);
        validate_expiration(expiration)?;
        validate_sort_key(sort_key.as_ref())?;
        let value_json = encode_value(value)?;
        let relative = self.relative();
        let name = self.name.clone();
        let key = key.to_owned();
        with_sorted_map_file(&self.service, &relative, &name, |file| {
            file.prune(now_ms);
            let overwritten = file
                .items
                .get(&key)
                .is_some_and(|item| item.expires_ms > now_ms);
            file.items.insert(
                key.clone(),
                SortedMapItem {
                    value_json,
                    sort_key: StoredSortKey::from_public(sort_key.as_ref()),
                    expires_ms: now_ms.saturating_add(expiration.saturating_mul(1000)),
                    updated_ms: now_ms,
                },
            );
            check_structure_limits("sorted-map", file.items.len(), sorted_map_bytes(file))?;
            Ok((overwritten, true))
        })
    }

    /// `GetAsync`.
    pub fn get_async(
        &self,
        now_ms: i64,
        key: &str,
    ) -> Result<Option<(Value, Option<SortKey>)>, ServiceError> {
        validate_key(key)?;
        let relative = self.relative();
        let name = self.name.clone();
        let key = key.to_owned();
        with_sorted_map_file(&self.service, &relative, &name, |file| {
            file.prune(now_ms);
            let Some(item) = file.items.get(&key) else {
                return Ok((None, false));
            };
            let value = json::decode(item.value_json.as_bytes())
                .map_err(|_| ServiceError::symbolic("InternalError", "malformed backend file"))?;
            Ok((Some((value, item.sort_key.to_public())), false))
        })
    }

    /// `GetRangeAsync`.
    pub fn get_range_async(
        &self,
        now_ms: i64,
        direction: SortDirection,
        count: usize,
        lower: Option<RangeBound>,
        upper: Option<RangeBound>,
    ) -> Result<Vec<SortedMapEntry>, ServiceError> {
        if !(1..=200).contains(&count) {
            return Err(ServiceError::symbolic(
                "InvalidRequest",
                "count must be between 1 and 200.",
            ));
        }
        let lower = lower.filter(|bound| !bound.is_empty());
        let upper = upper.filter(|bound| !bound.is_empty());
        let relative = self.relative();
        let name = self.name.clone();
        with_sorted_map_file(&self.service, &relative, &name, |file| {
            file.prune(now_ms);
            let mut entries = Vec::new();
            for (key, item) in &file.items {
                let sort_key = item.sort_key.to_public();
                if let Some(lower) = &lower {
                    let comparison = compare_to_bound(key, sort_key.as_ref(), lower);
                    let excluded = match direction {
                        SortDirection::Ascending => comparison.is_le(),
                        SortDirection::Descending => comparison.is_ge(),
                    };
                    if excluded {
                        continue;
                    }
                }
                if let Some(upper) = &upper {
                    let comparison = compare_to_bound(key, sort_key.as_ref(), upper);
                    let excluded = match direction {
                        SortDirection::Ascending => comparison.is_ge(),
                        SortDirection::Descending => comparison.is_le(),
                    };
                    if excluded {
                        continue;
                    }
                }
                let value = json::decode(item.value_json.as_bytes()).map_err(|_| {
                    ServiceError::symbolic("InternalError", "malformed backend file")
                })?;
                entries.push(SortedMapEntry {
                    key: key.clone(),
                    value,
                    sort_key,
                });
            }
            entries.sort_by(compare_sort_entries);
            if direction == SortDirection::Descending {
                entries.reverse();
            }
            entries.truncate(count);
            Ok((entries, false))
        })
    }

    /// `UpdateAsync` with a host-supplied transform. Eight attempts.
    pub fn update_async<F>(
        &self,
        now_ms: i64,
        key: &str,
        expiration_seconds: Option<i64>,
        mut transform: F,
    ) -> Result<SortedMapUpdate, ServiceError>
    where
        F: FnMut(Option<&Value>, Option<&SortKey>) -> Result<MemoryUpdateDecision, ServiceError>,
    {
        validate_key(key)?;
        let expiration = expiration_seconds.unwrap_or(DEFAULT_EXPIRATION_SECONDS);
        validate_expiration(expiration)?;
        let relative = self.relative();
        let name = self.name.clone();
        for attempt in 1..=8u32 {
            let (snapshot, current_value, current_sort) = {
                let relative = relative.clone();
                let name = name.clone();
                let key = key.to_owned();
                with_sorted_map_file(&self.service, &relative, &name, |file| {
                    file.prune(now_ms);
                    let snapshot = file.items.get(&key).cloned();
                    let value = match &snapshot {
                        Some(item) => {
                            Some(json::decode(item.value_json.as_bytes()).map_err(|_| {
                                ServiceError::symbolic("InternalError", "malformed backend file")
                            })?)
                        }
                        None => None,
                    };
                    let sort = snapshot.as_ref().and_then(|item| item.sort_key.to_public());
                    Ok(((snapshot, value, sort), false))
                })?
            };
            let decision = transform(current_value.as_ref(), current_sort.as_ref())
                .map_err(|_| transform_failed())?;
            let (value, sort_key) = match decision {
                MemoryUpdateDecision::Cancel => return Ok(SortedMapUpdate::Cancelled),
                MemoryUpdateDecision::Write { value, sort_key } => (value, sort_key),
            };
            validate_sort_key(sort_key.as_ref())?;
            let value_json = encode_value(&value)?;
            if self.service.take_conflict(&name, key) {
                let external = json::encode(&Value::str(&format!("v{}-external", attempt + 1)))
                    .expect("string encoding");
                let relative = relative.clone();
                let name = name.clone();
                let key_owned = key.to_owned();
                with_sorted_map_file(&self.service, &relative, &name, |file| {
                    file.prune(now_ms);
                    file.items.insert(
                        key_owned,
                        SortedMapItem {
                            value_json: external,
                            sort_key: StoredSortKey::None,
                            expires_ms: now_ms
                                .saturating_add(DEFAULT_EXPIRATION_SECONDS.saturating_mul(1000)),
                            updated_ms: now_ms,
                        },
                    );
                    Ok(((), true))
                })?;
                continue;
            }
            let relative = relative.clone();
            let name = name.clone();
            let key = key.to_owned();
            let committed = with_sorted_map_file(&self.service, &relative, &name, |file| {
                file.prune(now_ms);
                if file.items.get(&key).cloned() != snapshot {
                    return Ok((false, false));
                }
                file.items.insert(
                    key.clone(),
                    SortedMapItem {
                        value_json,
                        sort_key: StoredSortKey::from_public(sort_key.as_ref()),
                        expires_ms: now_ms.saturating_add(expiration.saturating_mul(1000)),
                        updated_ms: now_ms,
                    },
                );
                Ok((true, true))
            })?;
            if committed {
                return Ok(SortedMapUpdate::Written { value, sort_key });
            }
        }
        Err(ServiceError::symbolic(
            "UpdateConflict",
            "Exceeded max number of retries.",
        ))
    }

    /// `RemoveAsync`.
    pub fn remove_async(&self, now_ms: i64, key: &str) -> Result<(), ServiceError> {
        validate_key(key)?;
        let relative = self.relative();
        let name = self.name.clone();
        let key = key.to_owned();
        with_sorted_map_file(&self.service, &relative, &name, |file| {
            file.prune(now_ms);
            let removed = file.items.remove(&key).is_some();
            Ok(((), removed))
        })
    }

    /// `GetSizeAsync`.
    pub fn get_size_async(&self, now_ms: i64) -> Result<usize, ServiceError> {
        let relative = self.relative();
        let name = self.name.clone();
        with_sorted_map_file(&self.service, &relative, &name, |file| {
            file.prune(now_ms);
            Ok((file.items.len(), false))
        })
    }
}

fn sorted_map_bytes(file: &SortedMapFile) -> usize {
    file.items
        .iter()
        .map(|(key, item)| key.len() + item.value_json.len())
        .sum()
}

/// A local MemoryStore hash map.
#[derive(Debug, Clone)]
pub struct MemoryStoreHashMap {
    service: MemoryStoreService,
    name: String,
}

impl MemoryStoreHashMap {
    /// The structure name.
    pub fn name(&self) -> &str {
        &self.name
    }

    fn relative(&self) -> String {
        format!("memorystore/hash-map/{}.json", percent_encode(&self.name))
    }

    /// `SetAsync`. The expiration is required by the API.
    pub fn set_async(
        &self,
        now_ms: i64,
        key: &str,
        value: &Value,
        expiration_seconds: i64,
    ) -> Result<bool, ServiceError> {
        validate_key(key)?;
        validate_expiration(expiration_seconds)?;
        let value_json = encode_value(value)?;
        let relative = self.relative();
        let name = self.name.clone();
        let key = key.to_owned();
        with_hash_map_file(&self.service, &relative, &name, |file| {
            file.prune(now_ms);
            let overwritten = file.items.contains_key(&key);
            file.items.insert(
                key.clone(),
                HashMapItem {
                    value_json,
                    expires_ms: now_ms.saturating_add(expiration_seconds.saturating_mul(1000)),
                    updated_ms: now_ms,
                },
            );
            check_structure_limits("hash-map", file.items.len(), hash_map_bytes(file))?;
            Ok((overwritten, true))
        })
    }

    /// `GetAsync`.
    pub fn get_async(&self, now_ms: i64, key: &str) -> Result<Option<Value>, ServiceError> {
        validate_key(key)?;
        let relative = self.relative();
        let name = self.name.clone();
        let key = key.to_owned();
        with_hash_map_file(&self.service, &relative, &name, |file| {
            file.prune(now_ms);
            let Some(item) = file.items.get(&key) else {
                return Ok((None, false));
            };
            let value = json::decode(item.value_json.as_bytes())
                .map_err(|_| ServiceError::symbolic("InternalError", "malformed backend file"))?;
            Ok((Some(value), false))
        })
    }

    /// `UpdateAsync` with a host-supplied transform. Eight attempts.
    pub fn update_async<F>(
        &self,
        now_ms: i64,
        key: &str,
        expiration_seconds: i64,
        mut transform: F,
    ) -> Result<HashMapUpdate, ServiceError>
    where
        F: FnMut(Option<&Value>) -> Result<MemoryUpdateDecision, ServiceError>,
    {
        validate_key(key)?;
        validate_expiration(expiration_seconds)?;
        let relative = self.relative();
        let name = self.name.clone();
        for attempt in 1..=8u32 {
            let (snapshot, current) = {
                let relative = relative.clone();
                let name = name.clone();
                let key = key.to_owned();
                with_hash_map_file(&self.service, &relative, &name, |file| {
                    file.prune(now_ms);
                    let snapshot = file.items.get(&key).cloned();
                    let value = match &snapshot {
                        Some(item) => {
                            Some(json::decode(item.value_json.as_bytes()).map_err(|_| {
                                ServiceError::symbolic("InternalError", "malformed backend file")
                            })?)
                        }
                        None => None,
                    };
                    Ok(((snapshot, value), false))
                })?
            };
            let decision = transform(current.as_ref()).map_err(|_| transform_failed())?;
            let value = match decision {
                MemoryUpdateDecision::Cancel => return Ok(HashMapUpdate::Cancelled),
                MemoryUpdateDecision::Write { value, sort_key: _ } => value,
            };
            let value_json = encode_value(&value)?;
            if self.service.take_conflict(&name, key) {
                let external = json::encode(&Value::str(&format!("v{}-external", attempt + 1)))
                    .expect("string encoding");
                let relative = relative.clone();
                let name = name.clone();
                let key = key.to_owned();
                with_hash_map_file(&self.service, &relative, &name, |file| {
                    file.prune(now_ms);
                    file.items.insert(
                        key,
                        HashMapItem {
                            value_json: external,
                            expires_ms: now_ms
                                .saturating_add(expiration_seconds.saturating_mul(1000)),
                            updated_ms: now_ms,
                        },
                    );
                    Ok(((), true))
                })?;
                continue;
            }
            let relative = relative.clone();
            let name = name.clone();
            let key = key.to_owned();
            let committed = with_hash_map_file(&self.service, &relative, &name, |file| {
                file.prune(now_ms);
                if file.items.get(&key).cloned() != snapshot {
                    return Ok((false, false));
                }
                file.items.insert(
                    key,
                    HashMapItem {
                        value_json,
                        expires_ms: now_ms.saturating_add(expiration_seconds.saturating_mul(1000)),
                        updated_ms: now_ms,
                    },
                );
                Ok((true, true))
            })?;
            if committed {
                return Ok(HashMapUpdate::Written(value));
            }
        }
        Err(ServiceError::symbolic(
            "UpdateConflict",
            "Exceeded max number of retries.",
        ))
    }

    /// `RemoveAsync`.
    pub fn remove_async(&self, now_ms: i64, key: &str) -> Result<(), ServiceError> {
        validate_key(key)?;
        let relative = self.relative();
        let name = self.name.clone();
        let key = key.to_owned();
        with_hash_map_file(&self.service, &relative, &name, |file| {
            file.prune(now_ms);
            let removed = file.items.remove(&key).is_some();
            Ok(((), removed))
        })
    }

    /// `ListItemsAsync`.
    pub fn list_items_async(
        &self,
        now_ms: i64,
        count: usize,
    ) -> Result<MemoryStoreHashMapPages, ServiceError> {
        if !(1..=200).contains(&count) {
            return Err(ServiceError::symbolic(
                "InvalidRequest",
                "count must be between 1 and 200.",
            ));
        }
        let relative = self.relative();
        let name = self.name.clone();
        let items = with_hash_map_file(&self.service, &relative, &name, |file| {
            file.prune(now_ms);
            let mut items = Vec::new();
            for (key, item) in &file.items {
                let value = json::decode(item.value_json.as_bytes()).map_err(|_| {
                    ServiceError::symbolic("InternalError", "malformed backend file")
                })?;
                items.push((key.clone(), value));
            }
            Ok((items, false))
        })?;
        let pages = if items.is_empty() {
            vec![(Vec::new(), String::new())]
        } else {
            items
                .chunks(count)
                .map(|chunk| (chunk.to_vec(), String::new()))
                .collect()
        };
        Ok(MemoryStoreHashMapPages::new(pages))
    }
}

fn hash_map_bytes(file: &HashMapFile) -> usize {
    file.items
        .iter()
        .map(|(key, item)| key.len() + item.value_json.len())
        .sum()
}

fn transform_failed() -> ServiceError {
    ServiceError::symbolic(
        "TransformCallbackFailed",
        "Failed to invoke transformation callback function.",
    )
}

fn validate_name(name: &str) -> Result<(), ServiceError> {
    if name.is_empty() || name.chars().count() > MEMORY_KEY_LIMIT {
        return Err(ServiceError::symbolic(
            "MemoryStoreService",
            "name must be between 1 and 128 characters.",
        ));
    }
    Ok(())
}

fn validate_key(key: &str) -> Result<(), ServiceError> {
    if key.is_empty() || key.chars().count() > MEMORY_KEY_LIMIT {
        return Err(ServiceError::symbolic(
            "InvalidRequest",
            "key must be between 1 and 128 characters.",
        ));
    }
    Ok(())
}

fn validate_expiration(seconds: i64) -> Result<(), ServiceError> {
    if !(0..=MAX_EXPIRATION_SECONDS).contains(&seconds) {
        return Err(ServiceError::symbolic(
            "InvalidExpirationTime",
            "The field 'expiration' time must be between 0 and 3,888,000.",
        ));
    }
    Ok(())
}

fn validate_sort_key(key: Option<&SortKey>) -> Result<(), ServiceError> {
    if let Some(SortKey::Number(value)) = key
        && !value.is_finite()
    {
        return Err(invalid_sort_key());
    }
    Ok(())
}

fn invalid_sort_key() -> ServiceError {
    ServiceError::symbolic(
        "InvalidRequest",
        "Unable to convert sortKey to a valid number or string.",
    )
}

fn encode_value(value: &Value) -> Result<String, ServiceError> {
    let encoded = json::encode_value_or_null(value)
        .map_err(|_| ServiceError::symbolic("InvalidRequest", "value is not serializable"))?;
    if encoded.len() > MEMORY_VALUE_LIMIT {
        return Err(ServiceError::symbolic(
            "ItemValueSizeTooLarge",
            "Value size exceeds limit (32 KB).",
        ));
    }
    Ok(encoded)
}

fn check_structure_limits(kind: &str, items: usize, bytes: usize) -> Result<(), ServiceError> {
    let _ = kind;
    if items > MAX_STRUCTURE_ITEMS {
        return Err(ServiceError::symbolic(
            "DataStructureItemsOverLimit",
            "Exceeds data structure level item count limit (1M).",
        ));
    }
    if bytes > MAX_STRUCTURE_BYTES {
        return Err(ServiceError::symbolic(
            "DataStructureMemoryOverLimit",
            "Exceeds data structure level memory size limit (100 MB).",
        ));
    }
    Ok(())
}

fn compare_sort_entries(left: &SortedMapEntry, right: &SortedMapEntry) -> std::cmp::Ordering {
    let left_key = left.sort_key.as_ref().map(stored_from_public);
    let right_key = right.sort_key.as_ref().map(stored_from_public);
    compare_sort_keys(left_key.as_ref(), &left.key, right_key.as_ref(), &right.key)
}

fn stored_from_public(key: &SortKey) -> StoredSortKey {
    match key {
        SortKey::Number(value) => StoredSortKey::Number { value: *value },
        SortKey::String(value) => StoredSortKey::String {
            value: value.clone(),
        },
    }
}

fn compare_sort_keys(
    left_sort: Option<&StoredSortKey>,
    left_key: &str,
    right_sort: Option<&StoredSortKey>,
    right_key: &str,
) -> std::cmp::Ordering {
    let left_category = left_sort.map_or(2, StoredSortKey::category);
    let right_category = right_sort.map_or(2, StoredSortKey::category);
    let category = left_category.cmp(&right_category);
    if category != std::cmp::Ordering::Equal {
        return category;
    }
    let within = match (left_sort, right_sort) {
        (
            Some(StoredSortKey::Number { value: left }),
            Some(StoredSortKey::Number { value: right }),
        ) => {
            let left = if *left == 0.0 { 0.0 } else { *left };
            let right = if *right == 0.0 { 0.0 } else { *right };
            left.total_cmp(&right)
        }
        (
            Some(StoredSortKey::String { value: left }),
            Some(StoredSortKey::String { value: right }),
        ) => left.as_bytes().cmp(right.as_bytes()),
        _ => std::cmp::Ordering::Equal,
    };
    if within != std::cmp::Ordering::Equal {
        return within;
    }
    left_key.as_bytes().cmp(right_key.as_bytes())
}

fn compare_to_bound(
    key: &str,
    sort_key: Option<&SortKey>,
    bound: &RangeBound,
) -> std::cmp::Ordering {
    let bound_sort = bound.sort_key.as_ref().map(stored_from_public);
    compare_sort_keys(
        sort_key.map(stored_from_public).as_ref(),
        key,
        bound_sort.as_ref(),
        bound.key.as_deref().unwrap_or(""),
    )
}

fn with_queue_file<R>(
    service: &MemoryStoreService,
    relative: &str,
    name: &str,
    update: impl FnOnce(&mut QueueFile) -> Result<(R, bool), ServiceError>,
) -> Result<R, ServiceError> {
    let root = service.inner.root.clone();
    root.with_lock(relative, || {
        let mut file = match root.read_bytes(relative).map_err(internal_io)? {
            Some(bytes) => {
                let file: QueueFile = serde_json::from_slice(&bytes).map_err(|_| {
                    ServiceError::symbolic("InternalError", "malformed backend file")
                })?;
                file.validate(name)?;
                file
            }
            None => QueueFile::new(name),
        };
        let (result, dirty) = update(&mut file)?;
        if dirty {
            let bytes = serde_json::to_vec(&file).map_err(|_| ServiceError::internal())?;
            write_atomic(&root.join(relative), &bytes).map_err(internal_io)?;
        }
        Ok(result)
    })
}

fn with_sorted_map_file<R>(
    service: &MemoryStoreService,
    relative: &str,
    name: &str,
    update: impl FnOnce(&mut SortedMapFile) -> Result<(R, bool), ServiceError>,
) -> Result<R, ServiceError> {
    let root = service.inner.root.clone();
    root.with_lock(relative, || {
        let mut file = match root.read_bytes(relative).map_err(internal_io)? {
            Some(bytes) => {
                let file: SortedMapFile = serde_json::from_slice(&bytes).map_err(|_| {
                    ServiceError::symbolic("InternalError", "malformed backend file")
                })?;
                file.validate(name)?;
                file
            }
            None => SortedMapFile::new(name),
        };
        let (result, dirty) = update(&mut file)?;
        if dirty {
            let bytes = serde_json::to_vec(&file).map_err(|_| ServiceError::internal())?;
            write_atomic(&root.join(relative), &bytes).map_err(internal_io)?;
        }
        Ok(result)
    })
}

fn with_hash_map_file<R>(
    service: &MemoryStoreService,
    relative: &str,
    name: &str,
    update: impl FnOnce(&mut HashMapFile) -> Result<(R, bool), ServiceError>,
) -> Result<R, ServiceError> {
    let root = service.inner.root.clone();
    root.with_lock(relative, || {
        let mut file = match root.read_bytes(relative).map_err(internal_io)? {
            Some(bytes) => {
                let file: HashMapFile = serde_json::from_slice(&bytes).map_err(|_| {
                    ServiceError::symbolic("InternalError", "malformed backend file")
                })?;
                file.validate(name)?;
                file
            }
            None => HashMapFile::new(name),
        };
        let (result, dirty) = update(&mut file)?;
        if dirty {
            let bytes = serde_json::to_vec(&file).map_err(|_| ServiceError::internal())?;
            write_atomic(&root.join(relative), &bytes).map_err(internal_io)?;
        }
        Ok(result)
    })
}

fn internal_io(error: std::io::Error) -> ServiceError {
    ServiceError::symbolic("InternalServerError", error.to_string())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    const T0: i64 = 1_735_689_600_000;
    static NEXT_ROOT: AtomicU64 = AtomicU64::new(1);

    fn root() -> PathBuf {
        let id = NEXT_ROOT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rbx-services-memorystore-{}-{id}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("temp root");
        path
    }

    fn strings(values: &[&str]) -> Vec<Value> {
        values.iter().map(|value| Value::str(value)).collect()
    }

    #[test]
    fn queue_timeline() {
        let root = root();
        let service = MemoryStoreService::new(&root);
        let queue = service.get_queue("Q", Some(30.0)).expect("queue");
        queue
            .add_async(T0, &Value::str("A"), Some(60), None)
            .expect("add");
        queue
            .add_async(T0 + 1_000, &Value::str("B"), Some(60), None)
            .expect("add");
        queue
            .add_async(T0 + 2_000, &Value::str("C"), Some(300), Some(5.0))
            .expect("add");

        let read = queue.read_async(T0 + 2_500, 1, false, 0.0).expect("read");
        assert_eq!(read.values, strings(&["C"]));
        assert_eq!(read.id, "q1-3-3");
        assert!(read.next_poll_ms.is_none());

        let read = queue.read_async(T0 + 2_600, 10, false, 0.0).expect("read");
        assert_eq!(read.values, strings(&["A", "B"]));
        assert_eq!(read.id, "q2-1-2");

        assert_eq!(queue.get_size_async(T0 + 2_700, false).expect("size"), 3);
        // The prose rule (invisible items are excluded) yields 0. The
        // implementation-note section records the vector discrepancy.
        assert_eq!(queue.get_size_async(T0 + 2_700, true).expect("size"), 0);

        queue.remove_async(T0 + 2_800, "q1-3-3").expect("remove");
        assert_eq!(queue.get_size_async(T0 + 2_800, false).expect("size"), 2);

        let read = queue.read_async(T0 + 2_900, 10, false, 0.0).expect("read");
        assert!(read.values.is_empty());
        assert_eq!(read.id, "");

        queue.remove_async(T0 + 3_000, "q2-1-2").expect("remove");
        assert_eq!(queue.get_size_async(T0 + 3_000, false).expect("size"), 0);

        queue
            .add_async(T0 + 5_000, &Value::str("D"), Some(10), None)
            .expect("add");
        let read = queue.read_async(T0 + 5_100, 1, false, 0.0).expect("read");
        assert_eq!(read.values, strings(&["D"]));
        assert_eq!(read.id, "q3-4-4");
        assert_eq!(queue.get_size_async(T0 + 15_000, false).expect("size"), 0);
        queue.remove_async(T0 + 15_100, "q3-4-4").expect("remove");

        queue
            .add_async(T0 + 20_000, &Value::str("E"), Some(100), None)
            .expect("add");
        let read = queue.read_async(T0 + 20_100, 1, false, 0.0).expect("read");
        assert_eq!(read.id, "q4-5-5");
        queue.remove_async(T0 + 50_100, "q4-5-5").expect("remove");
        let read = queue.read_async(T0 + 50_101, 1, false, 0.0).expect("read");
        assert_eq!(read.values, strings(&["E"]));
        assert_eq!(read.id, "q5-5-5");
        assert_eq!(queue.get_size_async(T0 + 120_100, false).expect("size"), 0);

        queue
            .add_async(T0 + 130_000, &Value::str("F"), Some(100), None)
            .expect("add");
        queue
            .add_async(T0 + 130_000, &Value::str("G"), Some(100), None)
            .expect("add");
        let read = queue.read_async(T0 + 130_001, 3, true, 0.0).expect("read");
        assert!(read.values.is_empty());
        let read = queue.read_async(T0 + 130_002, 1, true, 0.0).expect("read");
        assert_eq!(read.values, strings(&["F"]));
        assert_eq!(read.id, "q6-6-6");

        queue
            .add_async(T0 + 130_003, &Value::str("H"), Some(100), Some(1.0))
            .expect("add");
        queue
            .add_async(T0 + 130_003, &Value::str("I"), Some(100), Some(1.0))
            .expect("add");
        let read = queue.read_async(T0 + 130_004, 2, false, 0.0).expect("read");
        assert_eq!(read.values, strings(&["H", "I"]));

        let waiting = service.get_queue("Q2", None).expect("queue");
        let read = waiting
            .read_async(T0 + 140_000, 1, false, 2.0)
            .expect("wait read");
        assert!(read.values.is_empty());
        assert_eq!(read.next_poll_ms, Some(T0 + 142_000));
        assert_eq!(read.deadline_ms, Some(T0 + 142_000));
        let read = waiting
            .read_async(T0 + 140_000, 1, false, -1.0)
            .expect("indefinite read");
        assert_eq!(read.next_poll_ms, Some(T0 + 142_000));
        assert!(read.deadline_ms.is_none());
        let read = waiting
            .read_continue(T0 + 142_000, 1, false, None)
            .expect("continue");
        assert_eq!(read.next_poll_ms, Some(T0 + 144_000));
        assert!(read.deadline_ms.is_none());
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn queue_limits_and_expiry() {
        let root = root();
        let service = MemoryStoreService::new(&root);
        let queue = service.get_queue("Q", None).expect("queue");
        assert_eq!(
            service.get_queue("", None).expect_err("name").to_string(),
            "MemoryStoreService: name must be between 1 and 128 characters."
        );
        assert_eq!(
            service
                .get_queue("Q", Some(0.0))
                .expect_err("timeout")
                .to_string(),
            "InvalidRequest: invisibilityTimeout must be positive."
        );
        assert_eq!(
            queue
                .add_async(T0, &Value::str("x"), None, Some(f64::NAN))
                .expect_err("priority")
                .to_string(),
            "InvalidRequest: priority must be finite."
        );
        assert_eq!(
            queue
                .add_async(T0, &Value::str("x"), Some(3_888_001), None)
                .expect_err("expiration")
                .to_string(),
            "InvalidExpirationTime: The field 'expiration' time must be between 0 and 3,888,000."
        );
        let large = Value::str(&"a".repeat(32_767));
        assert_eq!(
            queue
                .add_async(T0, &large, None, None)
                .expect_err("value")
                .to_string(),
            "ItemValueSizeTooLarge: Value size exceeds limit (32 KB)."
        );
        queue
            .add_async(T0, &Value::str("x"), Some(0), None)
            .expect("zero expiration");
        assert_eq!(queue.get_size_async(T0, false).expect("size"), 0);
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn sorted_map_ranges_and_update() {
        let root = root();
        let service = MemoryStoreService::new(&root);
        let map = service.get_sorted_map("M").expect("map");
        assert!(
            !map.set_async(
                T0,
                "a",
                &Value::Number(1.0),
                Some(10),
                Some(SortKey::Number(2.0))
            )
            .expect("set")
        );
        assert!(
            !map.set_async(
                T0,
                "b",
                &Value::Number(2.0),
                Some(1000),
                Some(SortKey::Number(1.0))
            )
            .expect("set")
        );
        assert!(
            !map.set_async(T0, "c", &Value::Number(3.0), Some(1000), None)
                .expect("set")
        );
        assert!(
            !map.set_async(
                T0,
                "d",
                &Value::Number(4.0),
                Some(1000),
                Some(SortKey::String("x".to_owned()))
            )
            .expect("set")
        );
        assert!(
            !map.set_async(
                T0,
                "e",
                &Value::Number(5.0),
                Some(1000),
                Some(SortKey::Number(2.0))
            )
            .expect("set")
        );
        assert!(
            map.set_async(
                T0,
                "a",
                &Value::Number(1.0),
                Some(10),
                Some(SortKey::Number(2.0))
            )
            .expect("overwrite")
        );
        assert_eq!(
            map.get_async(T0, "a").expect("get"),
            Some((Value::Number(1.0), Some(SortKey::Number(2.0))))
        );

        let ascending = map
            .get_range_async(T0, SortDirection::Ascending, 10, None, None)
            .expect("range");
        assert_eq!(
            ascending
                .iter()
                .map(|entry| entry.key.as_str())
                .collect::<Vec<_>>(),
            vec!["b", "a", "e", "d", "c"]
        );
        let descending = map
            .get_range_async(T0, SortDirection::Descending, 10, None, None)
            .expect("range");
        assert_eq!(
            descending
                .iter()
                .map(|entry| entry.key.as_str())
                .collect::<Vec<_>>(),
            vec!["c", "d", "e", "a", "b"]
        );
        let lower = map
            .get_range_async(
                T0,
                SortDirection::Ascending,
                10,
                Some(RangeBound {
                    key: Some("a".to_owned()),
                    sort_key: Some(SortKey::Number(2.0)),
                }),
                None,
            )
            .expect("range");
        assert_eq!(
            lower
                .iter()
                .map(|entry| entry.key.as_str())
                .collect::<Vec<_>>(),
            vec!["e", "d", "c"]
        );
        let upper = map
            .get_range_async(
                T0,
                SortDirection::Ascending,
                10,
                None,
                Some(RangeBound {
                    key: Some("d".to_owned()),
                    sort_key: Some(SortKey::String("x".to_owned())),
                }),
            )
            .expect("range");
        assert_eq!(
            upper
                .iter()
                .map(|entry| entry.key.as_str())
                .collect::<Vec<_>>(),
            vec!["b", "a", "e"]
        );
        let both = map
            .get_range_async(
                T0,
                SortDirection::Ascending,
                10,
                Some(RangeBound {
                    key: Some("a".to_owned()),
                    sort_key: Some(SortKey::Number(2.0)),
                }),
                Some(RangeBound {
                    key: Some("d".to_owned()),
                    sort_key: Some(SortKey::String("x".to_owned())),
                }),
            )
            .expect("range");
        assert_eq!(
            both.iter()
                .map(|entry| entry.key.as_str())
                .collect::<Vec<_>>(),
            vec!["e"]
        );

        assert_eq!(
            map.get_range_async(T0, SortDirection::Ascending, 0, None, None)
                .expect_err("count")
                .to_string(),
            "InvalidRequest: count must be between 1 and 200."
        );
        assert_eq!(
            map.set_async(
                T0,
                "f",
                &Value::Number(1.0),
                Some(10),
                Some(SortKey::Number(f64::NAN))
            )
            .expect_err("sort key")
            .to_string(),
            "InvalidRequest: Unable to convert sortKey to a valid number or string."
        );
        assert_eq!(
            map.set_async(T0, "g", &Value::Number(1.0), Some(3_888_001), None)
                .expect_err("expiration")
                .to_string(),
            "InvalidExpirationTime: The field 'expiration' time must be between 0 and 3,888,000."
        );
        assert_eq!(
            map.set_async(T0, "h", &Value::str(&"a".repeat(32_767)), Some(10), None)
                .expect_err("value")
                .to_string(),
            "ItemValueSizeTooLarge: Value size exceeds limit (32 KB)."
        );
        assert_eq!(map.get_size_async(T0 + 10_000).expect("size"), 4);
        assert_eq!(map.get_async(T0 + 10_000, "a").expect("get"), None);

        let update = map
            .update_async(T0, "b", Some(1000), |value, sort| {
                assert_eq!(value, Some(&Value::Number(2.0)));
                assert_eq!(sort, Some(&SortKey::Number(1.0)));
                Ok(MemoryUpdateDecision::Write {
                    value: Value::Number(20.0),
                    sort_key: Some(SortKey::Number(5.0)),
                })
            })
            .expect("update");
        assert!(matches!(
            update,
            SortedMapUpdate::Written { value: Value::Number(value), sort_key: Some(SortKey::Number(5.0)) } if value == 20.0
        ));
        assert_eq!(
            map.get_async(T0, "b").expect("get"),
            Some((Value::Number(20.0), Some(SortKey::Number(5.0))))
        );
        let cancel = map
            .update_async(T0, "b", Some(1000), |_, _| Ok(MemoryUpdateDecision::Cancel))
            .expect("cancel");
        assert!(matches!(cancel, SortedMapUpdate::Cancelled));
        assert_eq!(
            map.get_async(T0, "b").expect("get"),
            Some((Value::Number(20.0), Some(SortKey::Number(5.0))))
        );
        let error = map
            .update_async(T0, "b", Some(1000), |_, _| Err(ServiceError::internal()))
            .expect_err("callback error");
        assert_eq!(
            error.to_string(),
            "TransformCallbackFailed: Failed to invoke transformation callback function."
        );
        service.force_memorystore_conflicts("M", "b", 8);
        let mut calls = 0;
        let error = map
            .update_async(T0, "b", Some(1000), |_, _| {
                calls += 1;
                Ok(MemoryUpdateDecision::Write {
                    value: Value::Number(1.0),
                    sort_key: None,
                })
            })
            .expect_err("conflicts");
        assert_eq!(calls, 8);
        assert_eq!(
            error.to_string(),
            "UpdateConflict: Exceeded max number of retries."
        );
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn hash_map_vector() {
        let root = root();
        let service = MemoryStoreService::new(&root);
        let map = service.get_hash_map("HashMap1").expect("map");
        assert!(!map.set_async(T0, "k2", &Value::str("b"), 10).expect("set"));
        assert!(!map.set_async(T0, "k1", &Value::str("a"), 10).expect("set"));
        assert!(
            map.set_async(T0, "k1", &Value::str("c"), 10)
                .expect("overwrite")
        );
        assert_eq!(map.get_async(T0, "k1").expect("get"), Some(Value::str("c")));

        let pages = map.list_items_async(T0, 200).expect("list");
        assert_eq!(
            pages.current_page(),
            &[
                ("k1".to_owned(), Value::str("c")),
                ("k2".to_owned(), Value::str("b")),
            ]
        );
        assert!(pages.is_finished());

        assert_eq!(map.get_async(T0 + 10_000, "k1").expect("get"), None);
        let pages = map.list_items_async(T0 + 10_000, 200).expect("list");
        assert!(pages.current_page().is_empty());
        assert!(pages.is_finished());

        for expected in [1.0, 2.0] {
            let update = map
                .update_async(T0, "k3", 10, |value| {
                    let current = value.and_then(Value::as_number).unwrap_or(0.0);
                    Ok(MemoryUpdateDecision::Write {
                        value: Value::Number(current + 1.0),
                        sort_key: None,
                    })
                })
                .expect("update");
            assert!(
                matches!(update, HashMapUpdate::Written(Value::Number(value)) if value == expected)
            );
        }
        let update = map
            .update_async(T0, "k3", 10, |_| Ok(MemoryUpdateDecision::Cancel))
            .expect("cancel");
        assert!(matches!(update, HashMapUpdate::Cancelled));
        assert_eq!(
            map.get_async(T0, "k3").expect("get"),
            Some(Value::Number(2.0))
        );

        assert_eq!(
            map.set_async(T0, &"k".repeat(129), &Value::Number(1.0), 10)
                .expect_err("key")
                .to_string(),
            "InvalidRequest: key must be between 1 and 128 characters."
        );
        assert_eq!(
            map.set_async(T0, "k", &Value::str(&"a".repeat(32_767)), 10)
                .expect_err("value")
                .to_string(),
            "ItemValueSizeTooLarge: Value size exceeds limit (32 KB)."
        );
        map.set_async(T0, "k", &Value::str(&"a".repeat(32_766)), 10)
            .expect("exact value");
        assert_eq!(
            map.set_async(T0, "k", &Value::Number(1.0), 3_888_001)
                .expect_err("expiration")
                .to_string(),
            "InvalidExpirationTime: The field 'expiration' time must be between 0 and 3,888,000."
        );
        std::fs::remove_dir_all(root).expect("cleanup");
    }
}
