//! The desktop client's application settings: fetch, cache and typed parsing.
//!
//! The official client reads its fast flags from the client settings service
//! at startup and keeps a local copy so a later launch starts without the
//! network. This module reproduces that value source: one JSON document per
//! application bucket, a version-scoped cache with a TTL, and the typed
//! `FFlag`/`DFFlag`/`FInt`/`DFInt`/`FString`/`DFString`/`FLog`/`SFFlag`
//! prefixes. Command-line and local-file overrides are part of the same
//! resolution order; the flag store in [`crate::flags`] applies it.
//!
//! No default test touches the network: the caller supplies a
//! [`SettingsTransport`], and the fetch tests use a fake.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;

use crate::flags::{FastFlags, FlagFamily, FlagSource, FlagValue};

/// The client-settings application bucket the desktop client uses.
pub const PC_DESKTOP_CLIENT: &str = "PCDesktopClient";

/// The host every application-settings request is resolved against.
pub const CLIENT_SETTINGS_BASE: &str =
    "https://clientsettingscdn.roblox.com/v2/settings/application/";

/// How long a cached settings document is used without a network request.
///
/// Six hours keeps a developer's flag changes fresh across a working day while
/// a normal launch never waits on the service. An expired document is still
/// used when the fetch fails.
pub const DEFAULT_SETTINGS_TTL_SECS: u64 = 6 * 60 * 60;

/// The largest settings document accepted, in bytes.
pub const MAX_SETTINGS_BYTES: usize = 8 << 20;

/// The cache file name inside the settings cache directory.
const CACHE_FILE_SUFFIX: &str = ".json";

/// One flag value and the source that supplied it.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingEntry {
    /// The bare flag name: the key without its typed prefix and without an
    /// `_IXP` experiment suffix.
    pub name: String,
    /// The typed value.
    pub value: FlagValue,
    /// Where the value came from.
    pub source: FlagSource,
}

/// One transport response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsResponse {
    /// The HTTP status.
    pub status: u16,
    /// The response body.
    pub body: Vec<u8>,
}

/// The network boundary for the client-settings fetch.
///
/// The player supplies the production implementation; every test supplies a
/// fake. The settings module never opens a socket itself.
pub trait SettingsTransport: fmt::Debug {
    /// Fetches `url`, accepting at most `max_bytes` of body.
    fn fetch(&self, url: &str, max_bytes: usize) -> Result<SettingsResponse, String>;
}

/// A failure to read, parse or write settings.
#[derive(Debug)]
pub enum SettingsError {
    /// A file operation failed.
    Io {
        /// The path involved.
        path: PathBuf,
        /// The operating-system reason.
        message: String,
    },
    /// The document is not valid JSON or has the wrong shape.
    Json(String),
    /// The service answered with a non-success status.
    Status(u16),
    /// The transport could not complete the request.
    Transport(String),
    /// The document is larger than [`MAX_SETTINGS_BYTES`].
    TooLarge(usize),
}

impl fmt::Display for SettingsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, message } => {
                write!(formatter, "client settings {}: {message}", path.display())
            }
            Self::Json(message) => write!(formatter, "client settings JSON: {message}"),
            Self::Status(status) => write!(formatter, "client settings HTTP status {status}"),
            Self::Transport(message) => {
                write!(formatter, "client settings transport: {message}")
            }
            Self::TooLarge(bytes) => {
                write!(
                    formatter,
                    "client settings document is {bytes} bytes, too large"
                )
            }
        }
    }
}

impl std::error::Error for SettingsError {}

/// Everything one settings load needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsOptions {
    /// The cache directory for this client version, normally
    /// `<version-root>/cache/client-settings`.
    pub cache_dir: PathBuf,
    /// The user's content directory, searched for `ClientAppSettings.json`.
    pub content_dir: Option<PathBuf>,
    /// The application bucket, normally [`PC_DESKTOP_CLIENT`].
    pub application: String,
    /// How long a cached document stays fresh.
    pub ttl_secs: u64,
    /// The current Unix time in seconds. The caller supplies it so tests are
    /// deterministic; production uses [`unix_now_secs`].
    pub now_unix_secs: u64,
    /// `--fflag Name=Value` overrides, in command-line order.
    pub command_line: Vec<(String, String)>,
}

impl SettingsOptions {
    /// Builds options for one cache directory and application bucket.
    pub fn new(cache_dir: impl Into<PathBuf>, application: &str) -> Self {
        Self {
            cache_dir: cache_dir.into(),
            content_dir: None,
            application: application.to_owned(),
            ttl_secs: DEFAULT_SETTINGS_TTL_SECS,
            now_unix_secs: unix_now_secs(),
            command_line: Vec::new(),
        }
    }

    /// Adds the user's content directory.
    #[must_use]
    pub fn with_content_dir(mut self, directory: Option<PathBuf>) -> Self {
        self.content_dir = directory;
        self
    }

    /// Replaces the cache TTL.
    #[must_use]
    pub fn with_ttl_secs(mut self, ttl_secs: u64) -> Self {
        self.ttl_secs = ttl_secs;
        self
    }

    /// Replaces the clock reading.
    #[must_use]
    pub fn with_now_unix_secs(mut self, now_unix_secs: u64) -> Self {
        self.now_unix_secs = now_unix_secs;
        self
    }

    /// Adds one command-line override.
    #[must_use]
    pub fn with_command_line(
        mut self,
        overrides: impl IntoIterator<Item = (String, String)>,
    ) -> Self {
        self.command_line.extend(overrides);
        self
    }
}

/// A merged view of the local file, the cached/fetched settings and the
/// command line.
#[derive(Debug, Clone, Default)]
pub struct ClientSettings {
    entries: Vec<SettingEntry>,
    command_line: Vec<(String, String)>,
    loaded: bool,
    notes: Vec<String>,
}

impl ClientSettings {
    /// Loads the local file, then the cached or fetched document.
    ///
    /// `transport` is consulted only when the cache is absent or stale, and a
    /// transport failure falls back to a stale cache. The returned value is
    /// always usable: an offline launch with no cache simply has no server
    /// values, and the Lua definitions remain in effect.
    pub fn load(options: &SettingsOptions, transport: Option<&dyn SettingsTransport>) -> Self {
        let mut settings = Self {
            entries: Vec::new(),
            command_line: Vec::new(),
            loaded: true,
            notes: Vec::new(),
        };
        if let Some(directory) = &options.content_dir
            && find_local_settings(directory).is_some()
        {
            match load_local_settings(directory) {
                Ok((path, entries)) => {
                    settings
                        .notes
                        .push(format!("client settings local file {}", path.display()));
                    settings.entries.extend(entries);
                }
                Err(error) => settings.notes.push(error.to_string()),
            }
        }
        match load_remote(options, transport) {
            Ok((entries, note)) => {
                if let Some(note) = note {
                    settings.notes.push(note);
                }
                settings.entries.extend(entries);
            }
            Err(error) => settings.notes.push(error.to_string()),
        }
        settings.command_line = options.command_line.clone();
        settings
    }

    /// The merged entries in source precedence order (lowest first).
    pub fn entries(&self) -> &[SettingEntry] {
        &self.entries
    }

    /// Whether the settings layer is final; `DataModel.IsSFFlagsLoaded`
    /// answers this value.
    pub fn loaded(&self) -> bool {
        self.loaded
    }

    /// Human-readable notes about cache use, fallbacks and local files.
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    /// Applies every entry and the command line to a flag store.
    pub(crate) fn apply_to(&self, flags: &mut FastFlags) {
        for entry in &self.entries {
            flags.set_supplied(entry.name.clone(), entry.value.clone(), entry.source);
        }
        for (name, value) in &self.command_line {
            flags.set_command_line(name, value);
        }
        flags.set_loaded(self.loaded);
    }
}

/// Loads the user's local `ClientAppSettings.json` from `content_dir`.
///
/// The official layout puts the file in `ClientSettings/` beside `content`.
/// The search therefore tries the content directory itself, its
/// `ClientSettings` child and its parent's `ClientSettings` child, in that
/// order. A missing file is not an error.
pub fn load_local_settings(
    content_dir: &Path,
) -> Result<(PathBuf, Vec<SettingEntry>), SettingsError> {
    let Some(path) = find_local_settings(content_dir) else {
        return Ok((content_dir.to_path_buf(), Vec::new()));
    };
    let bytes = fs::read(&path).map_err(|error| SettingsError::Io {
        path: path.clone(),
        message: error.to_string(),
    })?;
    if bytes.len() > MAX_SETTINGS_BYTES {
        return Err(SettingsError::TooLarge(bytes.len()));
    }
    let entries = parse_local_settings(&bytes)?;
    Ok((path, entries))
}

/// Finds `ClientAppSettings.json` for a content directory.
pub fn find_local_settings(content_dir: &Path) -> Option<PathBuf> {
    let candidates = [
        content_dir.join("ClientAppSettings.json"),
        content_dir
            .join("ClientSettings")
            .join("ClientAppSettings.json"),
        content_dir
            .parent()
            .map(|parent| parent.join("ClientSettings").join("ClientAppSettings.json"))
            .unwrap_or_default(),
    ];
    candidates.into_iter().find(|path| path.is_file())
}

/// Parses the local override file.
///
/// Keys may carry the same typed prefix as the service (`FFlagX`) or be a bare
/// flag name; a bare name is typed from the JSON value.
pub fn parse_local_settings(bytes: &[u8]) -> Result<Vec<SettingEntry>, SettingsError> {
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|error| SettingsError::Json(error.to_string()))?;
    let map = value
        .as_object()
        .ok_or_else(|| SettingsError::Json("expected a JSON object".to_owned()))?;
    let mut entries = Vec::new();
    for (key, value) in map {
        let Some(text) = local_value_text(value) else {
            continue;
        };
        if let Some(mut entry) = parse_setting(key, &text) {
            entry.source = FlagSource::LocalFile;
            entries.push(entry);
            continue;
        }
        if key.ends_with("_PlaceFilter") || key.ends_with("_UniverseFilter") {
            continue;
        }
        let name = key.strip_suffix("_IXP").unwrap_or(key);
        if name.is_empty() {
            continue;
        }
        let value = match value {
            serde_json::Value::Bool(value) => FlagValue::Bool(*value),
            serde_json::Value::Number(number) => number
                .as_i64()
                .map_or_else(|| FlagValue::String(number.to_string()), FlagValue::Int),
            _ => FlagValue::String(text),
        };
        entries.push(SettingEntry {
            name: name.to_owned(),
            value,
            source: FlagSource::LocalFile,
        });
    }
    entries.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(entries)
}

fn local_value_text(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Bool(value) => Some(value.to_string()),
        serde_json::Value::Number(value) => Some(value.to_string()),
        serde_json::Value::Null => None,
        other => Some(other.to_string()),
    }
}

/// The URL of one application bucket.
pub fn application_url(application: &str) -> String {
    format!("{CLIENT_SETTINGS_BASE}{application}")
}

/// The cache file for one application bucket.
pub fn cache_path(cache_dir: &Path, application: &str) -> PathBuf {
    cache_dir.join(format!("{application}{CACHE_FILE_SUFFIX}"))
}

/// The current Unix time in seconds.
pub fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

/// Parses one application-settings payload.
pub fn parse_settings_payload(bytes: &[u8]) -> Result<Vec<SettingEntry>, SettingsError> {
    let payload: ApplicationPayload =
        serde_json::from_slice(bytes).map_err(|error| SettingsError::Json(error.to_string()))?;
    Ok(parse_settings_map(&payload.application_settings))
}

#[derive(Debug, Deserialize)]
struct ApplicationPayload {
    #[serde(default, rename = "applicationSettings")]
    application_settings: BTreeMap<String, serde_json::Value>,
}

/// Parses a raw key/value settings map into typed entries.
///
/// Keys without a recognised prefix are engine settings, not fast flags, and
/// are ignored. `_PlaceFilter`/`_UniverseFilter` variants are per-place
/// filters, and `_IXP` variants are experiment-linked values; both keep their
/// base flag name.
pub fn parse_settings_map(settings: &BTreeMap<String, serde_json::Value>) -> Vec<SettingEntry> {
    let mut entries = Vec::new();
    for (key, value) in settings {
        let Some(text) = local_value_text(value) else {
            continue;
        };
        if let Some(entry) = parse_setting(key, &text) {
            entries.push(entry);
        }
    }
    entries.sort_by(|left, right| left.name.cmp(&right.name));
    entries
}

fn parse_setting(key: &str, text: &str) -> Option<SettingEntry> {
    let (family, rest) = FlagFamily::parse(key)?;
    if rest.ends_with("_PlaceFilter") || rest.ends_with("_UniverseFilter") {
        return None;
    }
    let (name, is_ixp) = match rest.strip_suffix("_IXP") {
        Some(name) => (name, true),
        None => (rest, false),
    };
    if name.is_empty() {
        return None;
    }
    let text = if is_ixp {
        text.split(';').next()?
    } else {
        text
    };
    let value = family.parse_value(text)?;
    let source = if is_ixp {
        FlagSource::Ixp
    } else if family.is_dynamic() {
        FlagSource::DynamicSettings
    } else {
        FlagSource::Settings
    };
    Some(SettingEntry {
        name: name.to_owned(),
        value,
        source,
    })
}

#[derive(Debug, Deserialize, serde::Serialize)]
struct CachedSettings {
    application: String,
    fetched_unix_secs: u64,
    settings: BTreeMap<String, serde_json::Value>,
}

fn load_remote(
    options: &SettingsOptions,
    transport: Option<&dyn SettingsTransport>,
) -> Result<(Vec<SettingEntry>, Option<String>), SettingsError> {
    let path = cache_path(&options.cache_dir, &options.application);
    let (cached, cache_error) = match read_cache(&path, &options.application) {
        Ok(cached) => (cached, None),
        Err(error) => (None, Some(error.to_string())),
    };
    let fresh = cached.as_ref().is_some_and(|cached| {
        options.now_unix_secs >= cached.fetched_unix_secs
            && options.now_unix_secs - cached.fetched_unix_secs <= options.ttl_secs
    });
    if fresh {
        let cached = cached.expect("fresh cache");
        let suffix = cache_error
            .as_deref()
            .map(|error| format!(" after {error}"))
            .unwrap_or_default();
        return Ok((
            parse_settings_map(&cached.settings),
            Some(format!(
                "client settings {app}: cache hit{suffix}",
                app = options.application
            )),
        ));
    }
    let Some(transport) = transport else {
        let suffix = cache_error
            .as_deref()
            .map(|error| format!("; {error}"))
            .unwrap_or_default();
        return match cached {
            Some(cached) => Ok((
                parse_settings_map(&cached.settings),
                Some(format!(
                    "client settings {app}: using expired cache (fetching disabled){suffix}",
                    app = options.application
                )),
            )),
            None => Ok((
                Vec::new(),
                Some(format!(
                    "client settings {app}: no cache and fetching disabled{suffix}",
                    app = options.application
                )),
            )),
        };
    };
    let url = application_url(&options.application);
    match transport.fetch(&url, MAX_SETTINGS_BYTES) {
        Ok(response) if response.status == 200 => {
            if response.body.len() > MAX_SETTINGS_BYTES {
                return Err(SettingsError::TooLarge(response.body.len()));
            }
            let document: ApplicationPayload = serde_json::from_slice(&response.body)
                .map_err(|error| SettingsError::Json(error.to_string()))?;
            if let Err(error) = write_cache(
                &path,
                &options.application,
                options.now_unix_secs,
                &document.application_settings,
            ) {
                // A read-only cache must not fail the launch.
                let _ = error;
            }
            let suffix = cache_error
                .as_deref()
                .map(|error| format!(" after {error}"))
                .unwrap_or_default();
            Ok((
                parse_settings_map(&document.application_settings),
                Some(format!(
                    "client settings {app}: fetched {url}{suffix}",
                    app = options.application
                )),
            ))
        }
        Ok(response) => {
            if let Some(cached) = cached {
                Ok((
                    parse_settings_map(&cached.settings),
                    Some(format!(
                        "client settings {app}: HTTP {}; using expired cache",
                        response.status,
                        app = options.application
                    )),
                ))
            } else {
                Err(SettingsError::Status(response.status))
            }
        }
        Err(message) => {
            if let Some(cached) = cached {
                Ok((
                    parse_settings_map(&cached.settings),
                    Some(format!(
                        "client settings {app}: fetch failed ({message}); using expired cache",
                        app = options.application
                    )),
                ))
            } else if let Some(error) = cache_error {
                Err(SettingsError::Transport(format!("{message}; {error}")))
            } else {
                Err(SettingsError::Transport(message))
            }
        }
    }
}

fn read_cache(path: &Path, application: &str) -> Result<Option<CachedSettings>, SettingsError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(SettingsError::Io {
                path: path.to_path_buf(),
                message: error.to_string(),
            });
        }
    };
    let cached: CachedSettings = match serde_json::from_slice(&bytes) {
        Ok(cached) => cached,
        Err(error) => {
            return Err(SettingsError::Json(format!("{}: {error}", path.display())));
        }
    };
    if cached.application != application {
        return Ok(None);
    }
    Ok(Some(cached))
}

fn write_cache(
    path: &Path,
    application: &str,
    fetched_unix_secs: u64,
    settings: &BTreeMap<String, serde_json::Value>,
) -> Result<(), SettingsError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|error| SettingsError::Io {
        path: parent.to_path_buf(),
        message: error.to_string(),
    })?;
    let cached = CachedSettings {
        application: application.to_owned(),
        fetched_unix_secs,
        settings: settings.clone(),
    };
    let body =
        serde_json::to_vec(&cached).map_err(|error| SettingsError::Json(error.to_string()))?;
    let temporary = path.with_extension(format!("json.tmp-{}", std::process::id()));
    {
        let mut file = fs::File::create(&temporary).map_err(|error| SettingsError::Io {
            path: temporary.clone(),
            message: error.to_string(),
        })?;
        file.write_all(&body).map_err(|error| SettingsError::Io {
            path: temporary.clone(),
            message: error.to_string(),
        })?;
    }
    if let Err(first) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(path);
        fs::rename(&temporary, path).map_err(|_| SettingsError::Io {
            path: path.to_path_buf(),
            message: first.to_string(),
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::{
        ClientSettings, DEFAULT_SETTINGS_TTL_SECS, PC_DESKTOP_CLIENT, SettingsOptions,
        SettingsResponse, SettingsTransport, cache_path, find_local_settings, parse_local_settings,
        parse_settings_map, parse_settings_payload,
    };
    use crate::flags::{FastFlags, FlagSource, FlagValue};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "rbx-flags-{label}-{}-{sequence}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("temporary directory");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }

        fn write(&self, relative: &str, bytes: &[u8]) -> PathBuf {
            let path = self.path.join(relative);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("temporary parent");
            }
            fs::write(&path, bytes).expect("temporary file");
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[derive(Debug)]
    struct FakeTransport {
        body: Vec<u8>,
        calls: Mutex<usize>,
        fail: bool,
    }

    impl FakeTransport {
        fn new(body: &[u8]) -> Self {
            Self {
                body: body.to_vec(),
                calls: Mutex::new(0),
                fail: false,
            }
        }

        fn failing() -> Self {
            Self {
                body: Vec::new(),
                calls: Mutex::new(0),
                fail: true,
            }
        }

        fn calls(&self) -> usize {
            *self.calls.lock().expect("calls")
        }
    }

    impl SettingsTransport for FakeTransport {
        fn fetch(&self, _url: &str, _max_bytes: usize) -> Result<SettingsResponse, String> {
            *self.calls.lock().expect("calls") += 1;
            if self.fail {
                return Err("offline".to_owned());
            }
            Ok(SettingsResponse {
                status: 200,
                body: self.body.clone(),
            })
        }
    }

    fn payload() -> Vec<u8> {
        br#"{
            "applicationSettings": {
                "FFlagEnableInGameMenuChrome": "True",
                "DFFlagDynamicOnly": "False",
                "FIntChromeBetaFeatureRolloutPercent": "100",
                "DFIntDynamicCount": "7",
                "FStringAddUILessModeIxpLayer": "Experience.Menu.UILess.Exposure",
                "DFStringDynamicLabel": "dynamic",
                "FLogAdService": "True",
                "SFFlagAnimGraphValueNodes2": "False",
                "FFlagTopBarRefactor2_IXP": "1;Experience.Menu;TopBar.CodeModernization-v2;958608453;flagbank",
                "FFlagFiltered_PlaceFilter": "True;123",
                "FFlagFiltered_UniverseFilter": "False;9",
                "EngineSettingNotAFlag": "ignored"
            }
        }"#
        .to_vec()
    }

    fn options(cache: &TempDir, now: u64) -> SettingsOptions {
        SettingsOptions::new(cache.path(), PC_DESKTOP_CLIENT).with_now_unix_secs(now)
    }

    #[test]
    fn parses_every_typed_family_and_experiment_suffix() {
        let entries = parse_settings_payload(&payload()).expect("parse");
        let by_name = |name: &str| {
            entries
                .iter()
                .find(|entry| entry.name == name)
                .unwrap_or_else(|| panic!("missing {name}"))
        };
        assert_eq!(
            by_name("EnableInGameMenuChrome").value,
            FlagValue::Bool(true)
        );
        assert_eq!(
            by_name("EnableInGameMenuChrome").source,
            FlagSource::Settings
        );
        assert_eq!(by_name("DynamicOnly").value, FlagValue::Bool(false));
        assert_eq!(by_name("DynamicOnly").source, FlagSource::DynamicSettings);
        assert_eq!(
            by_name("ChromeBetaFeatureRolloutPercent").value,
            FlagValue::Int(100)
        );
        assert_eq!(by_name("DynamicCount").value, FlagValue::Int(7));
        assert_eq!(
            by_name("AddUILessModeIxpLayer").value,
            FlagValue::String("Experience.Menu.UILess.Exposure".to_owned())
        );
        assert_eq!(
            by_name("DynamicLabel").value,
            FlagValue::String("dynamic".to_owned())
        );
        assert_eq!(by_name("AdService").value, FlagValue::Bool(true));
        assert_eq!(
            by_name("AnimGraphValueNodes2").value,
            FlagValue::Bool(false)
        );
        assert_eq!(by_name("TopBarRefactor2").value, FlagValue::Bool(true));
        assert_eq!(by_name("TopBarRefactor2").source, FlagSource::Ixp);
        assert!(!entries.iter().any(|entry| entry.name == "Filtered"));
        assert!(
            !entries
                .iter()
                .any(|entry| entry.name == "EngineSettingNotAFlag")
        );
    }

    #[test]
    fn fetch_writes_a_cache_then_a_warm_load_skips_the_network() {
        let cache = TempDir::new("cache-warm");
        let transport = FakeTransport::new(&payload());
        let first = ClientSettings::load(&options(&cache, 1_000), Some(&transport));
        assert_eq!(transport.calls(), 1);
        assert!(first.loaded());
        assert!(cache_path(cache.path(), PC_DESKTOP_CLIENT).is_file());

        let transport = FakeTransport::new(b"not json");
        let second = ClientSettings::load(&options(&cache, 1_000 + 60), Some(&transport));
        assert_eq!(transport.calls(), 0);
        assert_eq!(first.entries(), second.entries());
        assert!(second.notes().iter().any(|note| note.contains("cache hit")));
    }

    #[test]
    fn an_expired_cache_is_refetched() {
        let cache = TempDir::new("cache-expired");
        let transport = FakeTransport::new(&payload());
        ClientSettings::load(&options(&cache, 1_000), Some(&transport));
        let later = 1_000 + DEFAULT_SETTINGS_TTL_SECS + 1;
        let refresh = FakeTransport::new(&payload());
        ClientSettings::load(&options(&cache, later), Some(&refresh));
        assert_eq!(refresh.calls(), 1);
    }

    #[test]
    fn a_failed_fetch_uses_the_expired_cache() {
        let cache = TempDir::new("cache-stale");
        let transport = FakeTransport::new(&payload());
        let first = ClientSettings::load(&options(&cache, 1_000), Some(&transport));
        let later = 1_000 + DEFAULT_SETTINGS_TTL_SECS + 1;
        let offline = FakeTransport::failing();
        let second = ClientSettings::load(&options(&cache, later), Some(&offline));
        assert_eq!(offline.calls(), 1);
        assert_eq!(first.entries(), second.entries());
        assert!(
            second
                .notes()
                .iter()
                .any(|note| note.contains("using expired cache"))
        );
    }

    #[test]
    fn a_missing_cache_with_no_transport_is_an_empty_loaded_set() {
        let cache = TempDir::new("cache-empty");
        let settings = ClientSettings::load(&options(&cache, 1_000), None);
        assert!(settings.entries().is_empty());
        assert!(settings.loaded());
        assert!(
            settings
                .notes()
                .iter()
                .any(|note| note.contains("fetching disabled"))
        );
    }

    #[test]
    fn local_file_entries_override_every_server_source() {
        let cache = TempDir::new("local");
        let content = TempDir::new("content");
        content.write(
            "ClientAppSettings.json",
            br#"{
                "FFlagEnableInGameMenuChrome": "False",
                "FIntChromeBetaFeatureRolloutPercent": "5",
                "BareEnabled": true,
                "BareCount": 12,
                "BareLabel": "hello"
            }"#,
        );
        assert_eq!(
            find_local_settings(content.path()),
            Some(content.path().join("ClientAppSettings.json"))
        );
        let entries = parse_local_settings(
            &fs::read(content.path().join("ClientAppSettings.json")).expect("file"),
        )
        .expect("parse");
        assert!(
            entries
                .iter()
                .all(|entry| entry.source == FlagSource::LocalFile)
        );
        let options = options(&cache, 1_000).with_content_dir(Some(content.path().to_path_buf()));
        let transport = FakeTransport::new(&payload());
        let settings = ClientSettings::load(&options, Some(&transport));
        let mut flags = FastFlags::default();
        flags.define("EnableInGameMenuChrome".to_owned(), FlagValue::Bool(true));
        settings.apply_to(&mut flags);
        assert_eq!(
            flags.effective("EnableInGameMenuChrome"),
            Some(FlagValue::Bool(false))
        );
        assert_eq!(
            flags.effective("ChromeBetaFeatureRolloutPercent"),
            Some(FlagValue::Int(5))
        );
        assert_eq!(flags.effective("BareEnabled"), Some(FlagValue::Bool(true)));
        assert_eq!(flags.effective("BareCount"), Some(FlagValue::Int(12)));
        assert_eq!(
            flags.effective("BareLabel"),
            Some(FlagValue::String("hello".to_owned()))
        );
    }

    #[test]
    fn the_cli_override_is_last() {
        let cache = TempDir::new("cli");
        let options = options(&cache, 1_000).with_command_line([
            ("FFlagEnableInGameMenuChrome".to_owned(), "False".to_owned()),
            ("NewFlag".to_owned(), "42".to_owned()),
        ]);
        let mut flags = FastFlags::default();
        flags.define("EnableInGameMenuChrome".to_owned(), FlagValue::Bool(true));
        // No transport and no cache: only the command line applies.
        ClientSettings::load(&options, None).apply_to(&mut flags);
        assert_eq!(
            flags.effective("EnableInGameMenuChrome"),
            Some(FlagValue::Bool(false))
        );
        assert_eq!(flags.effective("NewFlag"), Some(FlagValue::Int(42)));
        assert_eq!(flags.source("NewFlag"), Some(FlagSource::CommandLine));
    }

    #[test]
    fn a_corrupt_cache_is_replaced() {
        let cache = TempDir::new("corrupt");
        cache.write(
            &format!("{PC_DESKTOP_CLIENT}.json"),
            b"not a cache document",
        );
        let transport = FakeTransport::new(&payload());
        let settings = ClientSettings::load(&options(&cache, 1_000), Some(&transport));
        assert_eq!(transport.calls(), 1);
        assert!(!settings.entries().is_empty());
        assert!(
            settings
                .notes()
                .iter()
                .any(|note| note.contains("client settings JSON"))
        );
        let read: serde_json::Value = serde_json::from_slice(
            &fs::read(cache_path(cache.path(), PC_DESKTOP_CLIENT)).expect("cache"),
        )
        .expect("valid cache");
        assert!(read.get("settings").is_some());
    }

    #[test]
    fn value_maps_accept_mixed_json_types() {
        let mut map = BTreeMap::new();
        map.insert("FFlagMixed".to_owned(), serde_json::Value::Bool(true));
        map.insert("FIntMixed".to_owned(), serde_json::json!(9));
        let entries = parse_settings_map(&map);
        let mixed = entries
            .iter()
            .find(|entry| entry.name == "Mixed" && entry.source == FlagSource::Settings)
            .expect("flag");
        assert_eq!(mixed.value, FlagValue::Bool(true));
        let count = entries
            .iter()
            .find(|entry| entry.name == "Mixed" && matches!(entry.value, FlagValue::Int(9)))
            .expect("integer flag");
        assert_eq!(count.source, FlagSource::Settings);
        assert!(
            !entries
                .iter()
                .any(|entry| entry.name == "Mixed" && entry.source == FlagSource::DynamicSettings)
        );
    }
}
