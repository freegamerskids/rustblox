//! Local emulation backends for server services: DataStore, MemoryStore, Messaging, teleport and marketplace policy (dom-independent).
//!
//! The crate implements the observable behaviour of
//! `docs/spec/server-services.md` below the script host. It has no dependency
//! on the dom, Luau or the network. [`json`] owns the canonical value codec,
//! [`datastore`] the file-backed data-store backend and its budgets,
//! [`memorystore`], [`messaging`], [`teleport`], [`marketplace`] and [`http`]
//! the remaining local services.

pub mod clock;
pub mod datastore;
pub mod error;
pub mod http;
pub mod json;
pub mod localization;
pub mod marketplace;
pub mod memorystore;
pub mod messaging;
pub mod path;
pub mod place_settings;
pub mod rng;
pub mod root;
pub mod settings;
pub mod teleport;
pub mod value;

pub use datastore::budget::{BudgetPolicy, CallResult, RequestType};
pub use datastore::{Charge, DataStoreService};
pub use error::ServiceError;
pub use http::{Context, HttpService, HttpTransport};
pub use http::{url_encode, url_encode_bytes};
pub use localization::{
    CsvError, FormatArgs, LocalizationEntry, LocalizationTableData, Translator,
    contents_from_entries, core_tables_from_csv, entries_from_contents, entries_from_csv,
    normalize_locale,
};
pub use marketplace::{MarketplacePolicy, MarketplaceService};
pub use memorystore::MemoryStoreService;
pub use messaging::MessagingService;
pub use rng::{DeterministicRng, GuidGenerator, uuid_from_bytes};
pub use place_settings::{PlaceSettingValue, PlaceSettingsLoad, PlaceSettingsStore};
pub use settings::{SettingsError, SettingsProperty, SettingsStore, SettingsValue};
pub use teleport::{TeleportPolicy, TeleportService};
pub use value::{Table, TableKey, UnsupportedType, Value};
