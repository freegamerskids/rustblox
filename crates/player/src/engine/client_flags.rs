//! Loads the desktop client's application settings into each client host.
//!
//! The pinned desktop client reads its fast flags from
//! `clientsettingscdn.roblox.com/v2/settings/application/PCDesktopClient` and
//! keeps a version-scoped cache. [`load_client_flags`] reproduces that source
//! for the Roblox CoreScripts path: it consults the local
//! `ClientAppSettings.json`, the cached or fetched document and the
//! `--fflag` overrides, and returns one merged [`rbx_script::ClientSettings`]
//! that a client applies before its first script runs.
//!
//! Nothing here touches the network in a test: the transport is installed only
//! when the host allows fetching, and every test uses a fake transport through
//! [`rbx_script::ClientSettings::load`].

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rbx_assets::{ClientVersion, PackageCache};
use rbx_script::{
    ClientSettings, PC_DESKTOP_CLIENT, SettingsOptions, SettingsResponse, SettingsTransport,
    unix_now_secs,
};

/// Everything one client-settings load needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientFlagOptions {
    /// The place file, used to resolve the implicit content directory.
    pub place: PathBuf,
    /// The explicit `--content-dir`, when one was supplied.
    pub content_dir: Option<PathBuf>,
    /// The root that holds one directory per client version.
    pub content_cache_dir: PathBuf,
    /// The client version whose cache is used.
    pub client_version: ClientVersion,
    /// Whether the network fetch is allowed.
    pub fetch: bool,
    /// `--fflag Name=Value` overrides.
    pub command_line: Vec<(String, String)>,
}

impl ClientFlagOptions {
    /// The settings cache directory for this client version.
    pub fn cache_dir(&self) -> PathBuf {
        PackageCache::new(&self.content_cache_dir, &self.client_version)
            .root()
            .join("cache")
            .join("client-settings")
    }

    /// The resolved content directory searched for `ClientAppSettings.json`.
    pub fn resolved_content_dir(&self) -> Option<PathBuf> {
        if let Some(directory) = &self.content_dir {
            return directory.is_dir().then(|| directory.clone());
        }
        let directory = self
            .place
            .parent()
            .map(|parent| parent.join("content"))
            .unwrap_or_else(|| PathBuf::from("content"));
        directory.is_dir().then_some(directory)
    }
}

/// Loads the local, cached and command-line flag values.
pub fn load_client_flags(options: &ClientFlagOptions) -> ClientSettings {
    let settings = SettingsOptions::new(options.cache_dir(), PC_DESKTOP_CLIENT)
        .with_content_dir(options.resolved_content_dir())
        .with_now_unix_secs(unix_now_secs())
        .with_command_line(options.command_line.clone());
    let transport = options.fetch.then(UreqSettingsTransport::new);
    ClientSettings::load(
        &settings,
        transport.as_ref().map(|t| t as &dyn SettingsTransport),
    )
}

/// The production settings transport.
#[derive(Debug)]
struct UreqSettingsTransport {
    agent: ureq::Agent,
}

impl UreqSettingsTransport {
    fn new() -> Self {
        Self {
            agent: ureq::AgentBuilder::new()
                .timeout(Duration::from_secs(15))
                .build(),
        }
    }
}

impl SettingsTransport for UreqSettingsTransport {
    fn fetch(&self, url: &str, max_bytes: usize) -> Result<SettingsResponse, String> {
        let response = match self
            .agent
            .get(url)
            .set("User-Agent", rbx_assets::CLIENT_PACKAGE_USER_AGENT)
            .set("Accept", "application/json")
            .call()
        {
            Ok(response) => response,
            Err(ureq::Error::Status(status, _)) => {
                return Ok(SettingsResponse {
                    status,
                    body: Vec::new(),
                });
            }
            Err(ureq::Error::Transport(error)) => return Err(error.to_string()),
        };
        let status = response.status();
        if status != 200 {
            return Ok(SettingsResponse {
                status,
                body: Vec::new(),
            });
        }
        let mut body = Vec::new();
        response
            .into_reader()
            .take(u64::try_from(max_bytes.saturating_add(1)).unwrap_or(u64::MAX))
            .read_to_end(&mut body)
            .map_err(|error| error.to_string())?;
        if body.len() > max_bytes {
            return Err(format!("settings body is {} bytes, too large", body.len()));
        }
        Ok(SettingsResponse { status, body })
    }
}

/// The bytecode cache directory for a client version.
pub fn bytecode_cache_dir(content_cache_dir: &Path, version: &ClientVersion) -> PathBuf {
    PackageCache::new(content_cache_dir, version)
        .root()
        .join("cache")
        .join("bytecode")
}
