//! The on-disk DataStore document schema and version helpers.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::ServiceError;
use crate::json;
use crate::value::{Table, TableKey, Value};

/// The only supported DataStore file format.
pub const DATASTORE_FORMAT: u32 = 1;
/// One version's retention after being superseded, in milliseconds.
pub const VERSION_RETENTION_MS: i64 = 2_592_000_000;
/// The serialised value limit in bytes.
pub const VALUE_LIMIT: usize = 4_194_304;

/// A scalar metadata value stored with a version.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MetadataValue {
    /// A boolean.
    Bool(bool),
    /// A finite number.
    Number(f64),
    /// A string.
    String(String),
}

impl MetadataValue {
    /// The number of Unicode scalar values this value contributes to the
    /// metadata character count.
    pub fn character_count(&self) -> usize {
        match self {
            Self::Bool(true) => 4,
            Self::Bool(false) => 5,
            Self::Number(number) => crate::json::encode_number(*number).chars().count(),
            Self::String(text) => text.chars().count(),
        }
    }

    /// The value as the crate-local model.
    pub fn to_value(&self) -> Value {
        match self {
            Self::Bool(value) => Value::Bool(*value),
            Self::Number(value) => Value::Number(*value),
            Self::String(value) => Value::str(value),
        }
    }

    /// Converts a scalar model value. Tables, nil and non-finite numbers are
    /// rejected with the metadata format error.
    pub fn from_value(value: &Value) -> Result<Self, ServiceError> {
        match value {
            Value::Bool(value) => Ok(Self::Bool(*value)),
            Value::Number(number) if number.is_finite() => Ok(Self::Number(*number)),
            Value::String(bytes) => std::str::from_utf8(bytes)
                .map(|text| Self::String(text.to_owned()))
                .map_err(|_| metadata_format_error()),
            _ => Err(metadata_format_error()),
        }
    }
}

fn metadata_format_error() -> ServiceError {
    ServiceError::numeric(513, "Attribute metadata format is invalid.")
}

/// One version record as stored in a DataStore file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VersionRecord {
    /// The opaque version identifier.
    pub version: String,
    /// The first write in the version's UTC hour.
    pub created_ms: i64,
    /// The most recent write in the version's UTC hour.
    pub updated_ms: i64,
    /// When a later version superseded this one.
    #[serde(default)]
    pub superseded_ms: Option<i64>,
    /// Whether this is a removal tombstone.
    #[serde(default)]
    pub deleted: bool,
    /// The canonical JSON text of the value.
    #[serde(default = "null_json")]
    pub value_json: String,
    /// User ids in the order supplied.
    #[serde(default)]
    pub user_ids: Vec<u64>,
    /// User metadata.
    #[serde(default)]
    pub metadata: BTreeMap<String, MetadataValue>,
    /// Absolute expiry; absent for a live latest version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_ms: Option<i64>,
}

fn null_json() -> String {
    "null".to_owned()
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl VersionRecord {
    /// Whether the record is absent at `now_ms` (expiry is inclusive).
    pub fn expired(&self, now_ms: i64) -> bool {
        self.expires_ms.is_some_and(|expires| expires <= now_ms)
    }

    /// The key info for this version.
    pub fn key_info(&self) -> KeyInfo {
        KeyInfo {
            version: self.version.clone(),
            created_ms: self.created_ms,
            updated_ms: self.updated_ms,
            user_ids: self.user_ids.clone(),
            metadata: self.metadata.clone(),
        }
    }

    /// The decoded value, or the backend corruption error.
    pub fn value(&self) -> Result<Value, ServiceError> {
        json::decode(self.value_json.as_bytes()).map_err(|_| ServiceError::corrupt_backend())
    }
}

/// One key's version history.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct KeyRecord {
    /// The next per-key version sequence.
    #[serde(default)]
    pub next_version_seq: u64,
    /// The identifier of the latest version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_version: Option<String>,
    /// All retained versions in creation order.
    #[serde(default)]
    pub versions: Vec<VersionRecord>,
}

impl KeyRecord {
    /// The latest version when it is present and not expired.
    pub fn latest(&self, now_ms: i64) -> Option<&VersionRecord> {
        let latest = self.latest_version.as_deref()?;
        self.versions
            .iter()
            .find(|version| version.version == latest && !version.expired(now_ms))
    }

    /// Whether the key has a non-expired latest version, including a
    /// tombstone.
    pub fn present(&self, now_ms: i64) -> bool {
        self.latest(now_ms).is_some()
    }

    /// The latest version's value and info for `GetAsync`.
    ///
    /// A missing key, a missing latest record or a tombstone returns `None`
    /// for the value but keeps the key-info distinction through the caller.
    pub fn read_latest(
        &self,
        now_ms: i64,
    ) -> Result<Option<(Option<Value>, KeyInfo)>, ServiceError> {
        let Some(version) = self.latest(now_ms) else {
            return Ok(None);
        };
        let value = if version.deleted {
            None
        } else {
            Some(version.value()?)
        };
        Ok(Some((value, version.key_info())))
    }

    /// Drops expired versions. Returns true when anything changed.
    pub fn prune(&mut self, now_ms: i64) -> bool {
        let before = self.versions.len();
        let latest = self.latest_version.clone();
        // A tombstone's expiry purges every version of the key.
        let latest_expired = latest.as_deref().is_some_and(|id| {
            self.versions
                .iter()
                .find(|version| version.version == id)
                .is_some_and(|version| version.expired(now_ms))
        });
        if latest_expired {
            self.versions.clear();
            self.latest_version = None;
            return before != 0;
        }
        self.versions.retain(|version| !version.expired(now_ms));
        self.versions.len() != before
    }

    /// Marks every currently superseded version with its retention expiry.
    fn refresh_expiries(&mut self) {
        for version in &mut self.versions {
            if let Some(superseded) = version.superseded_ms
                && !version.deleted
                && version.expires_ms.is_none()
            {
                version.expires_ms = Some(superseded.saturating_add(VERSION_RETENTION_MS));
            }
        }
    }
}

/// A versioned `DataStore` file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DataStoreFile {
    /// Format version.
    pub format: u32,
    /// Store name.
    #[serde(default)]
    pub name: String,
    /// Store scope.
    #[serde(default)]
    pub scope: String,
    /// Whether this is an `AllScopes` view (never written in practice).
    #[serde(default)]
    pub all_scopes: bool,
    /// Always false for this document type.
    #[serde(default, skip_serializing_if = "is_false")]
    pub ordered: bool,
    /// First successful write.
    #[serde(default)]
    pub created_ms: i64,
    /// Latest successful write, remove or purge.
    #[serde(default)]
    pub updated_ms: i64,
    /// Keys in canonical byte order.
    #[serde(default)]
    pub keys: BTreeMap<String, KeyRecord>,
}

impl DataStoreFile {
    /// A new empty file for a store identity.
    pub fn new(name: &str, scope: &str, now_ms: i64) -> Self {
        Self {
            format: DATASTORE_FORMAT,
            name: name.to_owned(),
            scope: scope.to_owned(),
            all_scopes: false,
            ordered: false,
            created_ms: now_ms,
            updated_ms: now_ms,
            keys: BTreeMap::new(),
        }
    }

    /// Checks the format and identity of a loaded file.
    pub fn validate(&self, name: &str, scope: &str) -> Result<(), ServiceError> {
        if self.format != DATASTORE_FORMAT || self.ordered || self.all_scopes {
            return Err(ServiceError::corrupt_backend());
        }
        if (!self.name.is_empty() && self.name != name)
            || (!self.scope.is_empty() && self.scope != scope)
        {
            return Err(ServiceError::corrupt_backend());
        }
        Ok(())
    }

    /// Prunes every key's expired versions.
    pub fn prune(&mut self, now_ms: i64) -> bool {
        let mut changed = false;
        for record in self.keys.values_mut() {
            changed |= record.prune(now_ms);
            record.refresh_expiries();
        }
        changed
    }

    /// Whether any key has a non-expired latest version.
    pub fn has_live_records(&self, now_ms: i64) -> bool {
        self.keys.values().any(|record| record.present(now_ms))
    }
}

/// A value recorded in an ordered store.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderedRecord {
    /// The integer value.
    pub value: i64,
    /// When the value was first written.
    #[serde(default)]
    pub created_ms: i64,
    /// When the value was last written.
    #[serde(default)]
    pub updated_ms: i64,
}

/// An ordered store file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderedFile {
    /// Format version.
    pub format: u32,
    /// Always true.
    #[serde(default)]
    pub ordered: bool,
    /// Store name.
    #[serde(default)]
    pub name: String,
    /// Store scope.
    #[serde(default)]
    pub scope: String,
    /// First successful write.
    #[serde(default)]
    pub created_ms: i64,
    /// Latest successful write or remove.
    #[serde(default)]
    pub updated_ms: i64,
    /// Live entries in canonical key order.
    #[serde(default)]
    pub keys: BTreeMap<String, OrderedRecord>,
}

impl OrderedFile {
    /// A new empty ordered store.
    pub fn new(name: &str, scope: &str, now_ms: i64) -> Self {
        Self {
            format: DATASTORE_FORMAT,
            ordered: true,
            name: name.to_owned(),
            scope: scope.to_owned(),
            created_ms: now_ms,
            updated_ms: now_ms,
            keys: BTreeMap::new(),
        }
    }

    /// Checks the format and identity.
    pub fn validate(&self, name: &str, scope: &str) -> Result<(), ServiceError> {
        if self.format != DATASTORE_FORMAT || !self.ordered {
            return Err(ServiceError::corrupt_backend());
        }
        if (!self.name.is_empty() && self.name != name)
            || (!self.scope.is_empty() && self.scope != scope)
        {
            return Err(ServiceError::corrupt_backend());
        }
        Ok(())
    }
}

/// The key info returned by versioned reads and writes.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyInfo {
    /// Opaque version identifier.
    pub version: String,
    /// First write in the version's UTC hour.
    pub created_ms: i64,
    /// Most recent write in the version's UTC hour.
    pub updated_ms: i64,
    /// User ids in the stored order.
    pub user_ids: Vec<u64>,
    /// Stored metadata.
    pub metadata: BTreeMap<String, MetadataValue>,
}

/// One entry in a sorted ordered-store page.
#[derive(Debug, Clone, PartialEq)]
pub struct SortedEntry {
    /// The key name.
    pub key: String,
    /// The integer value.
    pub value: i64,
}

/// One version listing entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionInfo {
    /// Opaque version identifier.
    pub version: String,
    /// Version creation time.
    pub created_ms: i64,
    /// Whether the version is a tombstone.
    pub is_deleted: bool,
}

/// One `ListDataStoresAsync` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreInfo {
    /// Store name.
    pub name: String,
    /// Scope.
    pub scope: String,
    /// First successful write.
    pub created_ms: i64,
    /// Latest successful write.
    pub updated_ms: i64,
}

/// The maximum metadata characters across keys and values.
pub const METADATA_TOTAL_LIMIT: usize = 300;
/// The maximum metadata key length.
pub const METADATA_KEY_LIMIT: usize = 50;
/// The maximum metadata value length.
pub const METADATA_VALUE_LIMIT: usize = 250;
/// The maximum number of user ids.
pub const USER_ID_LIMIT: usize = 1_000;
/// The largest exactly-representable integer magnitude.
pub const MAX_EXACT_INTEGER: f64 = 9_007_199_254_740_992.0;

/// Validates a metadata map against the public limits.
pub fn validate_metadata(metadata: &BTreeMap<String, MetadataValue>) -> Result<(), ServiceError> {
    let mut total = 0usize;
    for (key, value) in metadata {
        let key_len = key.chars().count();
        let value_len = value.character_count();
        if key_len > METADATA_KEY_LIMIT || value_len > METADATA_VALUE_LIMIT {
            return Err(metadata_size_error());
        }
        total = total.saturating_add(key_len).saturating_add(value_len);
    }
    if total > METADATA_TOTAL_LIMIT {
        return Err(metadata_size_error());
    }
    Ok(())
}

fn metadata_size_error() -> ServiceError {
    ServiceError::numeric(511, "Metadata attribute size exceeds 300 character limit.")
}

/// Validates a user-id list.
pub fn validate_user_ids(user_ids: &[u64]) -> Result<(), ServiceError> {
    if user_ids.len() > USER_ID_LIMIT {
        return Err(ServiceError::numeric(
            512,
            "UserID size exceeds 1000 limit.",
        ));
    }
    Ok(())
}

/// Validates one script-supplied user id number.
pub fn validate_user_id_number(value: f64) -> Result<u64, ServiceError> {
    if value.is_finite() && value.fract() == 0.0 && value >= 0.0 && value <= u64::MAX as f64 {
        Ok(value as u64)
    } else {
        Err(ServiceError::numeric(
            513,
            "Attribute userId format is invalid.",
        ))
    }
}

/// Validates an ordered-store value.
pub fn validate_ordered_value(value: f64) -> Result<i64, ServiceError> {
    if value.is_finite()
        && value.fract() == 0.0
        && (-MAX_EXACT_INTEGER..=MAX_EXACT_INTEGER).contains(&value)
    {
        Ok(value as i64)
    } else {
        Err(ServiceError::numeric(
            104,
            "Can't store number in OrderedDataStore.",
        ))
    }
}

/// Converts an ordered integer to a model value.
pub fn ordered_value(value: i64) -> Value {
    Value::Number(value as f64)
}

/// Returns the UTC hour bucket of a timestamp.
pub fn utc_hour(timestamp_ms: i64) -> i64 {
    timestamp_ms.div_euclid(3_600_000)
}

/// Formats the deterministic version identifier.
pub fn version_id(sequence: u64, created_ms: i64) -> String {
    format!("v{sequence:016}-{created_ms:013}")
}

/// Encodes a model value as canonical JSON and enforces the 4 MiB limit.
pub fn encode_store_value(value: &Value) -> Result<String, ServiceError> {
    if let Value::Buffer(bytes) = value
        && bytes.len() > json::MAX_BUFFER_BYTES
    {
        return Err(ServiceError::numeric(
            104,
            "Can't store buffer in DataStore.",
        ));
    }
    let encoded = json::encode_value_or_null(value).map_err(|error| {
        let kind = type_name_for_encode_error(value, &error);
        if matches!(
            error,
            json::EncodeError::UnsupportedType(_) | json::EncodeError::TopLevelNil
        ) {
            ServiceError::numeric(103, format!("Can't allow {kind} in DataStore."))
        } else {
            ServiceError::numeric(104, format!("Can't store {kind} in DataStore."))
        }
    })?;
    if encoded.len() > VALUE_LIMIT {
        return Err(ServiceError::numeric(
            105,
            format!("Serialized value exceeds {VALUE_LIMIT} byte limit."),
        ));
    }
    Ok(encoded)
}

fn type_name_for_encode_error(value: &Value, error: &json::EncodeError) -> &'static str {
    match error {
        json::EncodeError::UnsupportedType(kind) => kind.as_str(),
        json::EncodeError::BufferTooLarge => "buffer",
        _ => value.type_name(),
    }
}

/// Converts a model value to metadata.
pub fn metadata_from_table(table: &Table) -> Result<BTreeMap<String, MetadataValue>, ServiceError> {
    let mut metadata = BTreeMap::new();
    for (key, value) in table.entries() {
        let TableKey::String(bytes) = key else {
            return Err(metadata_format_error());
        };
        let key = std::str::from_utf8(bytes).map_err(|_| metadata_format_error())?;
        metadata.insert(key.to_owned(), MetadataValue::from_value(value)?);
    }
    validate_metadata(&metadata)?;
    Ok(metadata)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_ids_are_fixed_width() {
        assert_eq!(
            version_id(1, 1_735_689_600_000),
            "v0000000000000001-1735689600000"
        );
    }

    #[test]
    fn metadata_limits_count_scalars() {
        let mut metadata = BTreeMap::new();
        metadata.insert("é".repeat(50), MetadataValue::String(String::new()));
        assert!(validate_metadata(&metadata).is_ok());
        let mut too_long = BTreeMap::new();
        too_long.insert("a".repeat(51), MetadataValue::Number(1.0));
        assert!(validate_metadata(&too_long).is_err());
    }

    #[test]
    fn user_id_numbers_must_be_non_negative_integers() {
        assert_eq!(validate_user_id_number(1.0).expect("one"), 1);
        assert!(validate_user_id_number(1.5).is_err());
        assert!(validate_user_id_number(-1.0).is_err());
        assert!(validate_user_id_number(f64::NAN).is_err());
    }

    #[test]
    fn tombstone_expiry_purges_the_whole_key() {
        let mut record = KeyRecord {
            next_version_seq: 2,
            latest_version: Some("v1".to_owned()),
            versions: vec![VersionRecord {
                version: "v1".to_owned(),
                created_ms: 0,
                updated_ms: 0,
                superseded_ms: None,
                deleted: true,
                value_json: "null".to_owned(),
                user_ids: Vec::new(),
                metadata: BTreeMap::new(),
                expires_ms: Some(100),
            }],
        };
        assert!(!record.prune(99));
        assert!(record.prune(100));
        assert!(record.versions.is_empty());
    }
}
