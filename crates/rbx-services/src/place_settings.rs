//! The per-place settings document behind `PlaceSettings`.
//!
//! The service keeps one typed value per setting name for the place the
//! session belongs to. Values are persisted in a small JSON document that may
//! hold several places side by side, so a client that opens two places keeps
//! their settings apart:
//!
//! ```json
//! {
//!   "version": 1,
//!   "places": {
//!     "place-0": {
//!       "AvatarType": { "kind": "enum", "name": "GameAvatarType", "value": 2 }
//!     }
//!   }
//! }
//! ```
//!
//! The store is dom-independent and never talks to the script host. A write
//! updates the in-memory value and rewrites the document immediately, the same
//! rule `docs/spec/settings.md` records for the client settings document; a
//! write failure is kept in [`PlaceSettingsStore::last_error`] and does not
//! roll the value back.
//!
//! Defaults are not baked into the store: the script layer owns the accessor
//! table and supplies the value a setting reads before it was ever written.
//! The public documentation for the avatar accessors does not state stored
//! defaults for the scale ranges, so the host documents the neutral range it
//! starts from instead of pretending it observed one.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

/// One typed place setting value.
#[derive(Debug, Clone, PartialEq)]
pub enum PlaceSettingValue {
    /// A boolean setting.
    Bool(bool),
    /// A signed 64-bit integer setting, such as an asset id.
    Int(i64),
    /// An enum item of the named enumeration.
    Enum {
        /// The enumeration's name, for example `GameAvatarType`.
        enum_name: String,
        /// The item's numeric value.
        value: u32,
    },
    /// A two-ended numeric range.
    NumberRange {
        /// The lower bound.
        min: f32,
        /// The upper bound.
        max: f32,
    },
}

impl PlaceSettingValue {
    /// Builds an enum value from an enumeration name and item value.
    pub fn enumeration(enum_name: impl Into<String>, value: u32) -> Self {
        Self::Enum {
            enum_name: enum_name.into(),
            value,
        }
    }

    /// The enum item value, when this is one.
    pub const fn as_enum(&self) -> Option<(/* name */ &str, u32)> {
        match self {
            Self::Enum { enum_name, value } => Some((enum_name.as_str(), *value)),
            _ => None,
        }
    }

    /// The boolean, when this is one.
    pub const fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    /// The integer, when this is one.
    pub const fn as_int(&self) -> Option<i64> {
        match self {
            Self::Int(value) => Some(*value),
            _ => None,
        }
    }

    /// The range bounds, when this is a range.
    pub const fn as_number_range(&self) -> Option<(f32, f32)> {
        match self {
            Self::NumberRange { min, max } => Some((*min, *max)),
            _ => None,
        }
    }

    fn to_json(&self) -> serde_json::Value {
        match self {
            Self::Bool(value) => serde_json::json!({ "kind": "bool", "value": value }),
            Self::Int(value) => serde_json::json!({ "kind": "int", "value": value }),
            Self::Enum { enum_name, value } => {
                serde_json::json!({ "kind": "enum", "name": enum_name, "value": value })
            }
            Self::NumberRange { min, max } => serde_json::json!({
                "kind": "number_range",
                "min": min,
                "max": max,
            }),
        }
    }

    fn from_json(value: &serde_json::Value) -> Option<Self> {
        let object = value.as_object()?;
        match object.get("kind")?.as_str()? {
            "bool" => Some(Self::Bool(object.get("value")?.as_bool()?)),
            "int" => Some(Self::Int(object.get("value")?.as_i64()?)),
            "enum" => Some(Self::Enum {
                enum_name: object.get("name")?.as_str()?.to_owned(),
                value: u32::try_from(object.get("value")?.as_u64()?).ok()?,
            }),
            "number_range" => Some(Self::NumberRange {
                min: object.get("min")?.as_f64()? as f32,
                max: object.get("max")?.as_f64()? as f32,
            }),
            _ => None,
        }
    }
}

/// A loaded place-settings document and the warnings produced while reading.
#[derive(Debug)]
pub struct PlaceSettingsLoad {
    /// The store for the requested place.
    pub store: PlaceSettingsStore,
    /// Recoverable problems in the document.
    pub warnings: Vec<String>,
}

/// The mutable settings one place keeps across sessions.
#[derive(Debug, Clone)]
pub struct PlaceSettingsStore {
    place_key: String,
    path: Option<PathBuf>,
    values: BTreeMap<String, PlaceSettingValue>,
    last_error: Option<String>,
}

impl Default for PlaceSettingsStore {
    fn default() -> Self {
        Self::new()
    }
}

impl PlaceSettingsStore {
    /// Creates an in-memory store for the local place.
    pub fn new() -> Self {
        Self::for_place("local")
    }

    /// Creates an in-memory store for the named place key.
    pub fn for_place(place_key: impl Into<String>) -> Self {
        Self {
            place_key: place_key.into(),
            path: None,
            values: BTreeMap::new(),
            last_error: None,
        }
    }

    /// Loads `path` for `place_key`, falling back to empty values when the
    /// file or the place's entry is absent.
    ///
    /// A missing file is a first run and produces no warning. A malformed
    /// document yields the empty store plus one warning, so a broken file
    /// never stops a session.
    pub fn load(path: impl Into<PathBuf>, place_key: impl Into<String>) -> PlaceSettingsLoad {
        let path = path.into();
        let mut store = Self::for_place(place_key);
        store.path = Some(path.clone());
        match fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<serde_json::Value>(&bytes) {
                Ok(document) => {
                    if let Some(places) = document.get("places").and_then(|p| p.as_object())
                        && let Some(entry) =
                            places.get(&store.place_key).and_then(|p| p.as_object())
                    {
                        for (name, value) in entry {
                            if let Some(value) = PlaceSettingValue::from_json(value) {
                                store.values.insert(name.clone(), value);
                            }
                        }
                    }
                    PlaceSettingsLoad {
                        store,
                        warnings: Vec::new(),
                    }
                }
                Err(error) => {
                    let message = format!(
                        "cannot parse place settings file {}: {error}",
                        path.display()
                    );
                    store.last_error = Some(message.clone());
                    PlaceSettingsLoad {
                        store,
                        warnings: vec![message],
                    }
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => PlaceSettingsLoad {
                store,
                warnings: Vec::new(),
            },
            Err(error) => {
                let message = format!(
                    "cannot read place settings file {}: {error}",
                    path.display()
                );
                store.last_error = Some(message.clone());
                PlaceSettingsLoad {
                    store,
                    warnings: vec![message],
                }
            }
        }
    }

    /// The place key this store reads and writes.
    pub fn place_key(&self) -> &str {
        &self.place_key
    }

    /// The path this store persists to, when it has one.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Attaches a persistence path without reading or writing it.
    pub fn with_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.path = Some(path.into());
        self
    }

    /// The last read or write failure, when there was one.
    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// The value stored for `name`, when the place has one.
    pub fn get(&self, name: &str) -> Option<&PlaceSettingValue> {
        self.values.get(name)
    }

    /// Stores `name` and rewrites the document.
    ///
    /// There is no fixed setting table in the store: the script layer decides
    /// which names and kinds the service exposes, and the store persists
    /// whatever it is given. The value is kept even when the write fails.
    pub fn set(&mut self, name: impl Into<String>, value: PlaceSettingValue) {
        self.values.insert(name.into(), value);
        self.persist();
    }

    /// Writes the document to the attached path with an atomic rename.
    ///
    /// A failure is recorded in [`Self::last_error`].
    pub fn persist(&mut self) {
        let Some(path) = self.path.clone() else {
            return;
        };
        match self.write_document(&path) {
            Ok(()) => self.last_error = None,
            Err(message) => self.last_error = Some(message),
        }
    }

    /// Every value the place has stored, in name order.
    pub fn values(&self) -> impl Iterator<Item = (&str, &PlaceSettingValue)> {
        self.values
            .iter()
            .map(|(name, value)| (name.as_str(), value))
    }

    /// Serialises every stored place and writes `path`.
    fn write_document(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
        }

        // Read the existing document so other places' entries survive.
        let mut places = match fs::read(path) {
            Ok(bytes) => serde_json::from_slice::<serde_json::Value>(&bytes)
                .ok()
                .and_then(|document| {
                    document
                        .get("places")
                        .and_then(|places| places.as_object())
                        .cloned()
                })
                .unwrap_or_default(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => serde_json::Map::new(),
            Err(error) => {
                return Err(format!("cannot read {}: {error}", path.display()));
            }
        };

        let mut entry = serde_json::Map::new();
        for (name, value) in &self.values {
            entry.insert(name.clone(), value.to_json());
        }
        places.insert(self.place_key.clone(), serde_json::Value::Object(entry));
        let document = serde_json::json!({ "version": 1, "places": places });
        let text = serde_json::to_string_pretty(&document)
            .map_err(|error| format!("cannot serialise place settings: {error}"))?;

        let temporary = path.with_extension("json.tmp");
        let mut file = fs::File::create(&temporary)
            .map_err(|error| format!("cannot write {}: {error}", temporary.display()))?;
        file.write_all(text.as_bytes())
            .map_err(|error| format!("cannot write {}: {error}", temporary.display()))?;
        file.write_all(b"\n")
            .map_err(|error| format!("cannot write {}: {error}", temporary.display()))?;
        file.sync_all()
            .map_err(|error| format!("cannot flush {}: {error}", temporary.display()))?;
        fs::rename(&temporary, path)
            .map_err(|error| format!("cannot replace {}: {error}", path.display()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "rustblox-place-settings-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("temp dir");
        path
    }

    #[test]
    fn round_trips_typed_values_and_places() {
        let directory = temporary("round-trip");
        let path = directory.join("PlaceSettings.json");
        let mut store = PlaceSettingsStore::load(&path, "place-1").store;
        store.set(
            "AvatarType",
            PlaceSettingValue::enumeration("GameAvatarType", 2),
        );
        store.set("CustomHeadId", PlaceSettingValue::Int(1234));
        store.set(
            "CustomHeight",
            PlaceSettingValue::NumberRange { min: 5.0, max: 6.5 },
        );

        let loaded = PlaceSettingsStore::load(&path, "place-1");
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        assert_eq!(
            loaded.store.get("AvatarType"),
            Some(&PlaceSettingValue::enumeration("GameAvatarType", 2))
        );
        assert_eq!(
            loaded.store.get("CustomHeadId"),
            Some(&PlaceSettingValue::Int(1234))
        );
        assert_eq!(
            loaded.store.get("CustomHeight"),
            Some(&PlaceSettingValue::NumberRange { min: 5.0, max: 6.5 })
        );

        let other = PlaceSettingsStore::load(&path, "place-2").store;
        assert_eq!(other.get("CustomHeadId"), None);
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn writing_one_place_keeps_the_others() {
        let directory = temporary("places");
        let path = directory.join("PlaceSettings.json");
        let mut first = PlaceSettingsStore::load(&path, "place-1").store;
        first.set(
            "AvatarType",
            PlaceSettingValue::enumeration("GameAvatarType", 1),
        );
        let mut second = PlaceSettingsStore::load(&path, "place-2").store;
        second.set(
            "AvatarType",
            PlaceSettingValue::enumeration("GameAvatarType", 0),
        );

        assert_eq!(
            PlaceSettingsStore::load(&path, "place-1")
                .store
                .get("AvatarType")
                .cloned(),
            Some(PlaceSettingValue::enumeration("GameAvatarType", 1))
        );
        assert_eq!(
            PlaceSettingsStore::load(&path, "place-2")
                .store
                .get("AvatarType")
                .cloned(),
            Some(PlaceSettingValue::enumeration("GameAvatarType", 0))
        );
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn malformed_document_yields_empty_store_and_a_warning() {
        let directory = temporary("malformed");
        let path = directory.join("PlaceSettings.json");
        fs::write(&path, b"not json").expect("write");
        let loaded = PlaceSettingsStore::load(&path, "place-1");
        assert_eq!(loaded.warnings.len(), 1);
        assert_eq!(loaded.store.get("AvatarType"), None);
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn missing_document_is_a_first_run() {
        let directory = temporary("missing");
        let loaded = PlaceSettingsStore::load(directory.join("none.json"), "place-1");
        assert!(loaded.warnings.is_empty());
        assert_eq!(loaded.store.get("AvatarType"), None);
        let _ = fs::remove_dir_all(directory);
    }
}
