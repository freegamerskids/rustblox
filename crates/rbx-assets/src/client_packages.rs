//! The official client package source: pinned client version, setup-CDN
//! manifest, verified downloads and the unpacked client content roots.
//!
//! The source serves `rbxasset://` references that the user's content
//! directory does not provide. Packages are downloaded only when a reference
//! needs one, checked against the deploy manifest's MD5 and exact sizes, and
//! unpacked under `<cache>/<version>/`. Every network operation goes through
//! the caller-supplied [`PackageTransport`], so no default test touches the
//! network.
//!
//! The observable contract is `docs/spec/client-content.md`.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Deserialize;

/// The Roblox client version this build targets.
pub const PINNED_CLIENT_VERSION: &str = "0.750.0.7502041";

/// The Windows deploy hash of [`PINNED_CLIENT_VERSION`].
pub const PINNED_CLIENT_VERSION_UPLOAD: &str = "version-70bb79661b974de9";

/// The endpoint that resolves a platform's current deploy hash.
pub const CLIENT_VERSION_ENDPOINT: &str =
    "https://clientsettingscdn.roblox.com/v2/client-version/WindowsPlayer";

/// The base URL every deploy package and the deploy manifest live under.
pub const SETUP_CDN_BASE: &str = "https://setup.rbxcdn.com";

/// The user agent sent by the production transport.
pub const CLIENT_PACKAGE_USER_AGENT: &str =
    "rustblox/0.1 (+https://github.com/freegamerskids/rustblox)";

/// The largest deploy manifest accepted, in bytes.
pub const MAX_MANIFEST_BYTES: u64 = 1 << 20;

/// The largest single package accepted, in bytes.
pub const MAX_PACKAGE_BYTES: u64 = 512 << 20;

/// The number of transport requests one source may make.
pub const MAX_PACKAGE_REQUESTS: usize = 32;

/// Where a package's entries are unpacked relative to the version root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PackageRoot {
    /// `<version>/content`.
    Content,
    /// `<version>/PlatformContent/pc`.
    PlatformContent,
    /// `<version>/ExtraContent`.
    ExtraContent,
}

impl PackageRoot {
    /// The relative directory, using forward slashes.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Content => "content",
            Self::PlatformContent => "PlatformContent/pc",
            Self::ExtraContent => "ExtraContent",
        }
    }
}

/// One package of the pinned deploy and the root its entries unpack into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientPackage {
    /// The package file name in the manifest.
    pub name: &'static str,
    /// The top-level unpack root.
    pub root: PackageRoot,
    /// The directory below the version root that the archive's entries fill.
    ///
    /// The entries of `content-fonts.zip` are the contents of `content/fonts`,
    /// not of `content`, so the directory is part of the mapping.
    pub directory: &'static str,
}

/// Every package the client content path uses, in manifest order.
///
/// The mapping is observable in the pinned archives: `content-*` packages
/// hold entries below `content/`, `content-textures3.zip` and the other
/// platform archives hold entries below `PlatformContent/pc/`, and
/// `extracontent-*` packages hold entries below `ExtraContent/`.
pub const CLIENT_PACKAGES: &[ClientPackage] = &[
    ClientPackage {
        name: "content-avatar.zip",
        root: PackageRoot::Content,
        directory: "content/avatar",
    },
    ClientPackage {
        name: "content-configs.zip",
        root: PackageRoot::Content,
        directory: "content/configs",
    },
    ClientPackage {
        name: "content-fonts.zip",
        root: PackageRoot::Content,
        directory: "content/fonts",
    },
    ClientPackage {
        name: "content-models.zip",
        root: PackageRoot::Content,
        directory: "content/models",
    },
    ClientPackage {
        name: "content-sky.zip",
        root: PackageRoot::Content,
        directory: "content/sky",
    },
    ClientPackage {
        name: "content-sounds.zip",
        root: PackageRoot::Content,
        directory: "content/sounds",
    },
    ClientPackage {
        name: "content-textures2.zip",
        root: PackageRoot::Content,
        directory: "content/textures",
    },
    ClientPackage {
        name: "content-textures3.zip",
        root: PackageRoot::PlatformContent,
        directory: "PlatformContent/pc/textures",
    },
    ClientPackage {
        name: "extracontent-luapackages.zip",
        root: PackageRoot::ExtraContent,
        directory: "ExtraContent/LuaPackages",
    },
    ClientPackage {
        name: "extracontent-translations.zip",
        root: PackageRoot::ExtraContent,
        directory: "ExtraContent/translations",
    },
    ClientPackage {
        name: "extracontent-models.zip",
        root: PackageRoot::ExtraContent,
        directory: "ExtraContent/models",
    },
    ClientPackage {
        name: "extracontent-places.zip",
        root: PackageRoot::ExtraContent,
        directory: "ExtraContent/places",
    },
    ClientPackage {
        name: "extracontent-textures.zip",
        root: PackageRoot::ExtraContent,
        directory: "ExtraContent/textures",
    },
];

/// Looks up a known package by file name.
pub fn client_package(name: &str) -> Option<&'static ClientPackage> {
    CLIENT_PACKAGES.iter().find(|package| package.name == name)
}

/// A failure in version resolution, manifest reading, download or unpacking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientPackageError {
    /// The transport failed before producing an HTTP response.
    Transport(String),
    /// The server answered a request with a non-success status.
    HttpStatus {
        /// The request URL.
        url: String,
        /// The HTTP status.
        status: u16,
    },
    /// A response body exceeded its requested limit.
    TooLarge {
        /// The request URL.
        url: String,
        /// The accepted byte count.
        limit: u64,
    },
    /// The deploy manifest is malformed.
    Manifest(String),
    /// The client-version response is malformed.
    Version(String),
    /// A package is absent from the deploy manifest.
    UnknownPackage(String),
    /// Downloading or unpacking is disabled and no cached copy exists.
    FetchDisabled(String),
    /// The package bytes do not match the manifest MD5.
    Md5Mismatch {
        /// The package file name.
        package: String,
        /// The manifest digest, lowercase hex.
        expected: String,
        /// The observed digest, lowercase hex.
        actual: String,
    },
    /// A package size does not match the manifest.
    SizeMismatch {
        /// The package file name.
        package: String,
        /// The manifest size.
        expected: u64,
        /// The observed size.
        actual: u64,
    },
    /// The sum of unpacked entry sizes does not match the manifest.
    UnpackedSizeMismatch {
        /// The package file name.
        package: String,
        /// The manifest unpacked size.
        expected: u64,
        /// The observed sum.
        actual: u64,
    },
    /// A ZIP entry would escape its unpack root or is otherwise unsafe.
    UnsafeEntry {
        /// The package file name.
        package: String,
        /// The offending entry name.
        entry: String,
    },
    /// The package bytes are not a readable ZIP archive.
    Archive(String),
    /// The request budget for this source is exhausted.
    BudgetExhausted,
    /// A filesystem operation failed.
    Io {
        /// The path involved.
        path: PathBuf,
        /// The operating-system reason.
        reason: String,
    },
    /// A reference path is unsafe or malformed.
    InvalidPath(String),
}

impl fmt::Display for ClientPackageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(detail) => write!(formatter, "package transport: {detail}"),
            Self::HttpStatus { url, status } => {
                write!(formatter, "{url} answered HTTP {status}")
            }
            Self::TooLarge { url, limit } => {
                write!(formatter, "{url} returned more than {limit} bytes")
            }
            Self::Manifest(detail) => write!(formatter, "deploy manifest: {detail}"),
            Self::Version(detail) => write!(formatter, "client version: {detail}"),
            Self::UnknownPackage(package) => {
                write!(formatter, "the deploy manifest has no {package}")
            }
            Self::FetchDisabled(detail) => {
                write!(formatter, "package fetching is disabled: {detail}")
            }
            Self::Md5Mismatch {
                package,
                expected,
                actual,
            } => write!(
                formatter,
                "{package} MD5 is {actual}, manifest says {expected}"
            ),
            Self::SizeMismatch {
                package,
                expected,
                actual,
            } => write!(
                formatter,
                "{package} is {actual} bytes, manifest says {expected}"
            ),
            Self::UnpackedSizeMismatch {
                package,
                expected,
                actual,
            } => write!(
                formatter,
                "{package} unpacks to {actual} bytes, manifest says {expected}"
            ),
            Self::UnsafeEntry { package, entry } => {
                write!(formatter, "{package} entry {entry:?} is unsafe")
            }
            Self::Archive(detail) => write!(formatter, "package archive: {detail}"),
            Self::BudgetExhausted => write!(formatter, "the package request budget is exhausted"),
            Self::Io { path, reason } => write!(formatter, "{}: {reason}", path.display()),
            Self::InvalidPath(path) => write!(formatter, "unsafe content path {path:?}"),
        }
    }
}

impl std::error::Error for ClientPackageError {}

impl ClientPackageError {
    /// The asset-load category this failure maps onto.
    pub fn load_kind(&self) -> crate::error::LoadErrorKind {
        use crate::error::LoadErrorKind;
        match self {
            Self::Transport(_) => LoadErrorKind::Network,
            Self::HttpStatus { status: 401, .. } => LoadErrorKind::Unauthorized,
            Self::HttpStatus { status: 403, .. } => LoadErrorKind::Forbidden,
            Self::HttpStatus { status: 429, .. } => LoadErrorKind::RateLimited,
            Self::HttpStatus {
                status: 500..=599, ..
            } => LoadErrorKind::ServerError,
            Self::HttpStatus { .. } => LoadErrorKind::HttpStatus,
            Self::TooLarge { .. } => LoadErrorKind::TooLarge,
            Self::Manifest(_) | Self::Version(_) | Self::Archive(_) => LoadErrorKind::Decode,
            Self::UnknownPackage(_) => LoadErrorKind::Missing,
            Self::FetchDisabled(_) => LoadErrorKind::FetchDisabled,
            Self::Md5Mismatch { .. } => LoadErrorKind::HashMismatch,
            Self::SizeMismatch { .. } | Self::UnpackedSizeMismatch { .. } => {
                LoadErrorKind::SizeMismatch
            }
            Self::UnsafeEntry { .. } | Self::InvalidPath(_) => LoadErrorKind::InvalidReference,
            Self::BudgetExhausted => LoadErrorKind::BudgetExhausted,
            Self::Io { .. } => LoadErrorKind::Io,
        }
    }
}

/// One request the package source makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackageRequest<'a> {
    /// The absolute HTTPS URL.
    pub url: &'a str,
    /// The largest body the transport may return.
    pub max_bytes: u64,
}

/// One response from the package source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageResponse {
    /// The HTTP status.
    pub status: u16,
    /// The body.
    pub bytes: Vec<u8>,
}

/// The injectable HTTP transport for deploy packages.
///
/// The player installs its own client; tests install a fake. The source never
/// opens a socket itself.
pub trait PackageTransport: Send + Sync {
    /// Fetches one URL.
    fn fetch(&self, request: PackageRequest<'_>) -> Result<PackageResponse, ClientPackageError>;
}

/// A resolved client version and its deploy hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientVersion {
    version: String,
    upload: String,
}

#[derive(Deserialize)]
struct VersionResponse {
    #[serde(default)]
    version: String,
    #[serde(rename = "clientVersionUpload", default)]
    client_version_upload: String,
}

impl ClientVersion {
    /// The recorded pin of this build.
    pub fn pinned() -> Self {
        Self {
            version: PINNED_CLIENT_VERSION.to_owned(),
            upload: PINNED_CLIENT_VERSION_UPLOAD.to_owned(),
        }
    }

    /// Builds a version from a deploy hash, accepting a missing `version-`
    /// prefix.
    ///
    /// A hash different from the pin uses the hash as its cache key, because
    /// the human-readable version is unknown.
    pub fn from_upload(upload: &str) -> Result<Self, ClientPackageError> {
        let upload = normalise_upload(upload).ok_or_else(|| {
            ClientPackageError::Version(format!("invalid deploy hash {upload:?}"))
        })?;
        let version = if upload == PINNED_CLIENT_VERSION_UPLOAD {
            PINNED_CLIENT_VERSION.to_owned()
        } else {
            upload.clone()
        };
        Ok(Self { version, upload })
    }

    /// Queries the desktop client-version endpoint.
    pub fn resolve(transport: &dyn PackageTransport) -> Result<Self, ClientPackageError> {
        let response = transport.fetch(PackageRequest {
            url: CLIENT_VERSION_ENDPOINT,
            max_bytes: MAX_MANIFEST_BYTES,
        })?;
        if response.status != 200 {
            return Err(ClientPackageError::HttpStatus {
                url: CLIENT_VERSION_ENDPOINT.to_owned(),
                status: response.status,
            });
        }
        let parsed: VersionResponse = serde_json::from_slice(&response.bytes)
            .map_err(|error| ClientPackageError::Version(error.to_string()))?;
        let resolved = Self::from_upload(&parsed.client_version_upload)?;
        if parsed.version.is_empty() {
            return Ok(resolved);
        }
        Ok(Self {
            version: parsed.version,
            upload: resolved.upload,
        })
    }

    /// The human-readable client version, or the deploy hash for an override.
    pub fn version(&self) -> &str {
        &self.version
    }

    /// The deploy hash, with its `version-` prefix.
    pub fn upload(&self) -> &str {
        &self.upload
    }

    /// The cache directory name.
    pub fn cache_key(&self) -> &str {
        &self.version
    }

    /// The deploy manifest URL.
    pub fn manifest_url(&self) -> String {
        format!("{SETUP_CDN_BASE}/{}-rbxPkgManifest.txt", self.upload)
    }

    /// The URL of one package.
    pub fn package_url(&self, package: &str) -> String {
        format!("{SETUP_CDN_BASE}/{}-{package}", self.upload)
    }
}

fn normalise_upload(upload: &str) -> Option<String> {
    let trimmed = upload.trim();
    let hash = trimmed.strip_prefix("version-").unwrap_or(trimmed);
    if hash.len() < 8 || hash.len() > 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("version-{}", hash.to_ascii_lowercase()))
}

/// One entry of the deploy manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageEntry {
    /// The package file name.
    pub name: String,
    /// The MD5 digest.
    pub md5: [u8; 16],
    /// The compressed (download) size.
    pub packed_size: u64,
    /// The sum of the unpacked file sizes.
    pub unpacked_size: u64,
}

impl PackageEntry {
    /// The lowercase hexadecimal MD5.
    pub fn md5_hex(&self) -> String {
        hex(&self.md5)
    }
}

/// The deploy manifest: a version line and four lines per package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageManifest {
    entries: BTreeMap<String, PackageEntry>,
}

impl PackageManifest {
    /// Parses the CRLF manifest served by the setup CDN.
    ///
    /// The format is `v0` followed by repeating groups of package name, MD5,
    /// packed size and unpacked size. A trailing empty line is allowed.
    pub fn parse(bytes: &[u8]) -> Result<Self, ClientPackageError> {
        let text = std::str::from_utf8(bytes)
            .map_err(|error| ClientPackageError::Manifest(error.to_string()))?;
        let mut lines = text.lines();
        let Some(version) = lines.next() else {
            return Err(ClientPackageError::Manifest("empty manifest".to_owned()));
        };
        if version.trim() != "v0" {
            return Err(ClientPackageError::Manifest(format!(
                "unsupported manifest version {:?}",
                version.trim()
            )));
        }
        let mut entries = BTreeMap::new();
        while let Some(name) = lines.next() {
            let name = name.trim();
            if name.is_empty() {
                break;
            }
            if name.contains(['/', '\\', '\0']) || name == "." || name == ".." {
                return Err(ClientPackageError::Manifest(format!(
                    "invalid package name {name:?}"
                )));
            }
            let Some(md5_line) = lines.next() else {
                return Err(ClientPackageError::Manifest(format!("{name}: missing MD5")));
            };
            let Some(packed_line) = lines.next() else {
                return Err(ClientPackageError::Manifest(format!(
                    "{name}: missing packed size"
                )));
            };
            let Some(unpacked_line) = lines.next() else {
                return Err(ClientPackageError::Manifest(format!(
                    "{name}: missing unpacked size"
                )));
            };
            let md5 = parse_md5(md5_line.trim())
                .ok_or_else(|| ClientPackageError::Manifest(format!("{name}: invalid MD5")))?;
            let packed_size = parse_size(name, "packed", packed_line.trim())?;
            let unpacked_size = parse_size(name, "unpacked", unpacked_line.trim())?;
            if packed_size > MAX_PACKAGE_BYTES {
                return Err(ClientPackageError::Manifest(format!(
                    "{name}: packed size {packed_size} exceeds {MAX_PACKAGE_BYTES}"
                )));
            }
            let entry = PackageEntry {
                name: name.to_owned(),
                md5,
                packed_size,
                unpacked_size,
            };
            if entries.insert(name.to_owned(), entry).is_some() {
                return Err(ClientPackageError::Manifest(format!(
                    "duplicate package {name}"
                )));
            }
        }
        Ok(Self { entries })
    }

    /// The entry for `name`.
    pub fn get(&self, name: &str) -> Option<&PackageEntry> {
        self.entries.get(name)
    }

    /// Every entry, in package-name order.
    pub fn entries(&self) -> impl Iterator<Item = &PackageEntry> {
        self.entries.values()
    }
}

fn parse_md5(text: &str) -> Option<[u8; 16]> {
    if text.len() != 32 {
        return None;
    }
    let mut digest = [0_u8; 16];
    for (index, pair) in text.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        let high = (pair[0] as char).to_digit(16)?;
        let low = (pair[1] as char).to_digit(16)?;
        digest[index] = ((high << 4) | low) as u8;
    }
    Some(digest)
}

fn parse_size(name: &str, field: &str, text: &str) -> Result<u64, ClientPackageError> {
    text.parse::<u64>()
        .map_err(|_| ClientPackageError::Manifest(format!("{name}: invalid {field} size")))
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(text, "{byte:02x}");
    }
    text
}

/// The on-disk layout of one client version's package cache.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageCache {
    root: PathBuf,
}

impl PackageCache {
    /// Builds the cache for `cache_root/<version>`.
    pub fn new(cache_root: impl Into<PathBuf>, version: &ClientVersion) -> Self {
        Self {
            root: cache_root.into().join(version.cache_key()),
        }
    }

    /// Builds the cache over an explicit version root.
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The version root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `<version>/content`.
    pub fn content_root(&self) -> PathBuf {
        self.root.join(PackageRoot::Content.as_str())
    }

    /// `<version>/PlatformContent/pc`.
    pub fn platform_content_root(&self) -> PathBuf {
        self.root.join(PackageRoot::PlatformContent.as_str())
    }

    /// `<version>/ExtraContent`.
    pub fn extra_content_root(&self) -> PathBuf {
        self.root.join(PackageRoot::ExtraContent.as_str())
    }

    /// The unpack directory for one package.
    pub fn package_root(&self, package: &ClientPackage) -> PathBuf {
        self.root.join(package.directory)
    }

    /// `<version>/dl/<package>`: the downloaded archive cache.
    pub fn archive_path(&self, package: &str) -> PathBuf {
        self.root.join("dl").join(package)
    }

    /// `<version>/dl/rbxPkgManifest.txt`: the cached deploy manifest.
    pub fn manifest_path(&self) -> PathBuf {
        self.root.join("dl").join("rbxPkgManifest.txt")
    }

    /// `<version>/.packages/<package>.ok`: the unpack completion marker.
    pub fn marker_path(&self, package: &str) -> PathBuf {
        self.root.join(".packages").join(format!("{package}.ok"))
    }
}

/// The authoritative content source for `rbxasset://` cache misses.
pub struct ClientPackages {
    cache: PackageCache,
    version: ClientVersion,
    transport: Option<Box<dyn PackageTransport>>,
    state: Mutex<State>,
}

impl fmt::Debug for ClientPackages {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClientPackages")
            .field("version", &self.version)
            .field("cache", &self.cache)
            .field("fetching", &self.transport.is_some())
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Default)]
struct State {
    manifest: Option<PackageManifest>,
    installed: HashMap<String, bool>,
    requests: usize,
}

impl ClientPackages {
    /// Builds an offline source over one version cache.
    pub fn offline(cache_root: impl Into<PathBuf>, version: ClientVersion) -> Self {
        Self {
            cache: PackageCache::new(cache_root, &version),
            version,
            transport: None,
            state: Mutex::new(State::default()),
        }
    }

    /// Builds an offline source over an explicit version root.
    pub fn offline_at(root: impl Into<PathBuf>, version: ClientVersion) -> Self {
        Self {
            cache: PackageCache::at(root),
            version,
            transport: None,
            state: Mutex::new(State::default()),
        }
    }

    /// Builds a source that fetches missing packages through `transport`.
    pub fn online(
        cache_root: impl Into<PathBuf>,
        version: ClientVersion,
        transport: Box<dyn PackageTransport>,
    ) -> Self {
        let mut source = Self::offline(cache_root, version);
        source.transport = Some(transport);
        source
    }

    /// Installs or replaces the transport.
    pub fn set_transport(&mut self, transport: Box<dyn PackageTransport>) {
        self.transport = Some(transport);
    }

    /// Whether fetching is enabled.
    pub fn fetching_enabled(&self) -> bool {
        self.transport.is_some()
    }

    /// The resolved version.
    pub fn version(&self) -> &ClientVersion {
        &self.version
    }

    /// The package cache layout.
    pub fn cache(&self) -> &PackageCache {
        &self.cache
    }

    /// The unpacked client content root.
    pub fn content_root(&self) -> PathBuf {
        self.cache.content_root()
    }

    /// The unpacked platform content root.
    pub fn platform_content_root(&self) -> PathBuf {
        self.cache.platform_content_root()
    }

    /// The unpacked `ExtraContent` root, including `LuaPackages`.
    pub fn extra_content_root(&self) -> PathBuf {
        self.cache.extra_content_root()
    }

    /// Resolves one normalized `rbxasset://` path against the unpacked cache,
    /// fetching the package that can contain it when necessary.
    ///
    /// `relative` uses forward slashes and has no leading slash. An unsafe
    /// path is rejected rather than normalized.
    pub fn resolve(&self, relative: &str) -> Result<Option<PathBuf>, ClientPackageError> {
        let relative = normalise_relative(relative)?;
        if let Some(path) = self.find(relative) {
            return Ok(Some(path));
        }
        for package in candidate_packages(relative) {
            self.ensure_package(package.name)?;
            if let Some(path) = self.find(relative) {
                return Ok(Some(path));
            }
        }
        Ok(None)
    }

    /// Ensures one package is unpacked and verified.
    pub fn ensure_package(&self, name: &str) -> Result<(), ClientPackageError> {
        let package = client_package(name)
            .ok_or_else(|| ClientPackageError::UnknownPackage(name.to_owned()))?;
        let mut state = self.lock_state();
        if state.installed.get(name).copied().unwrap_or(false)
            && marker_matches(&self.cache, package.name, None).is_some()
        {
            return Ok(());
        }
        let entry = self
            .manifest_locked(&mut state)?
            .get(name)
            .cloned()
            .ok_or_else(|| ClientPackageError::UnknownPackage(name.to_owned()))?;
        if marker_matches(&self.cache, package.name, Some(&entry)).is_some() {
            state.installed.insert(name.to_owned(), true);
            return Ok(());
        }
        let archive = self.load_archive_locked(&mut state, &entry)?;
        unpack_package(&self.cache, package, &entry, &archive)?;
        write_marker(&self.cache, package.name, &entry)?;
        state.installed.insert(name.to_owned(), true);
        Ok(())
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn manifest_locked(&self, state: &mut State) -> Result<PackageManifest, ClientPackageError> {
        if let Some(manifest) = &state.manifest {
            return Ok(manifest.clone());
        }
        let path = self.cache.manifest_path();
        if let Ok(bytes) = fs::read(&path)
            && let Ok(manifest) = PackageManifest::parse(&bytes)
        {
            state.manifest = Some(manifest.clone());
            return Ok(manifest);
        }
        let transport = self.transport.as_deref().ok_or_else(|| {
            ClientPackageError::FetchDisabled(format!("no cached manifest at {}", path.display()))
        })?;
        self.spend_request(state)?;
        let url = self.version.manifest_url();
        let response = transport.fetch(PackageRequest {
            url: &url,
            max_bytes: MAX_MANIFEST_BYTES,
        })?;
        if response.status != 200 {
            return Err(ClientPackageError::HttpStatus {
                url,
                status: response.status,
            });
        }
        let manifest = PackageManifest::parse(&response.bytes)?;
        write_atomic(&path, &response.bytes)?;
        state.manifest = Some(manifest.clone());
        Ok(manifest)
    }

    fn load_archive_locked(
        &self,
        state: &mut State,
        entry: &PackageEntry,
    ) -> Result<Vec<u8>, ClientPackageError> {
        let path = self.cache.archive_path(&entry.name);
        if let Ok(bytes) = fs::read(&path) {
            if bytes.len() as u64 == entry.packed_size && md5(&bytes) == entry.md5 {
                return Ok(bytes);
            }
            let _ = fs::remove_file(&path);
        }
        // `player corescripts fetch-source` keeps the Studio deploy packages
        // under `<version>/studio`. They are the same signed packages as the
        // player deploy, so using one here is a cache fallback, still checked
        // against the manifest MD5 and sizes.
        let studio = self.cache.root().join("studio").join(&entry.name);
        if let Ok(bytes) = fs::read(&studio)
            && bytes.len() as u64 == entry.packed_size
            && md5(&bytes) == entry.md5
        {
            return Ok(bytes);
        }
        let transport = self.transport.as_deref().ok_or_else(|| {
            ClientPackageError::FetchDisabled(format!(
                "{} is not cached and fetching is off",
                entry.name
            ))
        })?;
        self.spend_request(state)?;
        let url = self.version.package_url(&entry.name);
        let response = transport.fetch(PackageRequest {
            url: &url,
            max_bytes: entry.packed_size.saturating_add(1),
        })?;
        if response.status != 200 {
            return Err(ClientPackageError::HttpStatus {
                url,
                status: response.status,
            });
        }
        if response.bytes.len() as u64 != entry.packed_size {
            return Err(ClientPackageError::SizeMismatch {
                package: entry.name.clone(),
                expected: entry.packed_size,
                actual: response.bytes.len() as u64,
            });
        }
        let actual = md5(&response.bytes);
        if actual != entry.md5 {
            return Err(ClientPackageError::Md5Mismatch {
                package: entry.name.clone(),
                expected: entry.md5_hex(),
                actual: hex(&actual),
            });
        }
        write_atomic(&path, &response.bytes)?;
        Ok(response.bytes)
    }

    fn spend_request(&self, state: &mut State) -> Result<(), ClientPackageError> {
        if state.requests >= MAX_PACKAGE_REQUESTS {
            return Err(ClientPackageError::BudgetExhausted);
        }
        state.requests += 1;
        Ok(())
    }

    fn find(&self, relative: &str) -> Option<PathBuf> {
        for root in [
            self.cache.content_root(),
            self.cache.platform_content_root(),
            self.cache.extra_content_root(),
        ] {
            let candidate = root.join(relative);
            if !candidate.is_file() {
                continue;
            }
            let (Ok(root), Ok(candidate)) = (root.canonicalize(), candidate.canonicalize()) else {
                continue;
            };
            if candidate.starts_with(&root) {
                return Some(candidate);
            }
        }
        None
    }
}

fn marker_matches(
    cache: &PackageCache,
    package: &str,
    entry: Option<&PackageEntry>,
) -> Option<String> {
    let text = fs::read_to_string(cache.marker_path(package)).ok()?;
    let mut md5_line = None;
    let mut unpacked_line = None;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("md5=") {
            md5_line = Some(value.trim().to_owned());
        } else if let Some(value) = line.strip_prefix("unpacked=") {
            unpacked_line = Some(value.trim().to_owned());
        }
    }
    let md5_line = md5_line?;
    let unpacked_line = unpacked_line?;
    if let Some(entry) = entry
        && (md5_line != entry.md5_hex() || unpacked_line != entry.unpacked_size.to_string())
    {
        return None;
    }
    Some(md5_line)
}

fn write_marker(
    cache: &PackageCache,
    package: &str,
    entry: &PackageEntry,
) -> Result<(), ClientPackageError> {
    let path = cache.marker_path(package);
    let text = format!(
        "md5={}\nunpacked={}\n",
        entry.md5_hex(),
        entry.unpacked_size
    );
    write_atomic(&path, text.as_bytes())
}

/// The packages that may contain `relative`, in root search order.
pub fn candidate_packages(relative: &str) -> Vec<&'static ClientPackage> {
    let first = relative.split('/').next().unwrap_or_default();
    let names: &[&str] = if first.eq_ignore_ascii_case("fonts") {
        &["content-fonts.zip"]
    } else if first.eq_ignore_ascii_case("textures") {
        &[
            "content-textures2.zip",
            "content-textures3.zip",
            "extracontent-textures.zip",
        ]
    } else if first.eq_ignore_ascii_case("sounds") {
        &["content-sounds.zip"]
    } else if first.eq_ignore_ascii_case("sky") {
        &["content-sky.zip"]
    } else if first.eq_ignore_ascii_case("avatar") {
        &["content-avatar.zip"]
    } else if first.eq_ignore_ascii_case("configs") {
        &["content-configs.zip"]
    } else if first.eq_ignore_ascii_case("models") {
        &["content-models.zip", "extracontent-models.zip"]
    } else if first.eq_ignore_ascii_case("luapackages") {
        &["extracontent-luapackages.zip"]
    } else if first.eq_ignore_ascii_case("translations") {
        &["extracontent-translations.zip"]
    } else if first.eq_ignore_ascii_case("places") {
        &["extracontent-places.zip"]
    } else {
        &[]
    };
    names
        .iter()
        .filter_map(|name| client_package(name))
        .collect()
}

fn normalise_relative(path: &str) -> Result<&str, ClientPackageError> {
    if path.is_empty()
        || path.contains('\\')
        || path.contains('\0')
        || path.starts_with('/')
        || path.ends_with('/')
        || path
            .split('/')
            .any(|component| component.is_empty() || component == "." || component == "..")
    {
        return Err(ClientPackageError::InvalidPath(path.to_owned()));
    }
    Ok(path)
}

fn normalise_zip_entry(name: &str) -> Result<Option<String>, ClientPackageError> {
    let name = name.replace('\\', "/");
    let mut components = Vec::new();
    for component in name.split('/') {
        if component.is_empty() || component == "." {
            continue;
        }
        if component == ".."
            || component.contains('\0')
            || component.contains(':')
            || component.len() > 255
        {
            return Err(ClientPackageError::UnsafeEntry {
                package: String::new(),
                entry: name.clone(),
            });
        }
        components.push(component);
    }
    if components.is_empty() {
        return Ok(None);
    }
    Ok(Some(components.join("/")))
}

fn unpack_package(
    cache: &PackageCache,
    package: &ClientPackage,
    entry: &PackageEntry,
    bytes: &[u8],
) -> Result<(), ClientPackageError> {
    let root = cache.package_root(package);
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|error| ClientPackageError::Archive(error.to_string()))?;
    let mut total = 0_u64;
    for index in 0..archive.len() {
        let mut file = archive
            .by_index(index)
            .map_err(|error| ClientPackageError::Archive(error.to_string()))?;
        if file.is_dir() {
            continue;
        }
        if let Some(mode) = file.unix_mode()
            && mode & 0o170000 == 0o120000
        {
            return Err(ClientPackageError::UnsafeEntry {
                package: package.name.to_owned(),
                entry: file.name().to_owned(),
            });
        }
        let Some(relative) = normalise_zip_entry(file.name()).map_err(|error| match error {
            ClientPackageError::UnsafeEntry { entry, .. } => ClientPackageError::UnsafeEntry {
                package: package.name.to_owned(),
                entry,
            },
            other => other,
        })?
        else {
            continue;
        };
        total = total.saturating_add(file.size());
        if total > entry.unpacked_size {
            return Err(ClientPackageError::UnpackedSizeMismatch {
                package: entry.name.clone(),
                expected: entry.unpacked_size,
                actual: total,
            });
        }
        let destination = root.join(&relative);
        let mut contents = Vec::with_capacity(file.size() as usize);
        file.read_to_end(&mut contents)
            .map_err(|error| ClientPackageError::Archive(error.to_string()))?;
        if contents.len() as u64 != file.size() {
            return Err(ClientPackageError::Archive(format!(
                "{} has a truncated entry",
                file.name()
            )));
        }
        write_atomic(&destination, &contents)?;
    }
    if total != entry.unpacked_size {
        return Err(ClientPackageError::UnpackedSizeMismatch {
            package: entry.name.clone(),
            expected: entry.unpacked_size,
            actual: total,
        });
    }
    Ok(())
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), ClientPackageError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| ClientPackageError::Io {
            path: parent.to_path_buf(),
            reason: error.to_string(),
        })?;
    }
    let temporary = path.with_extension(format!("rustblox-tmp-{}", std::process::id()));
    {
        let mut file = fs::File::create(&temporary).map_err(|error| ClientPackageError::Io {
            path: temporary.clone(),
            reason: error.to_string(),
        })?;
        file.write_all(bytes)
            .map_err(|error| ClientPackageError::Io {
                path: temporary.clone(),
                reason: error.to_string(),
            })?;
        file.flush().map_err(|error| ClientPackageError::Io {
            path: temporary.clone(),
            reason: error.to_string(),
        })?;
    }
    match fs::rename(&temporary, path) {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = fs::remove_file(&temporary);
            if path.exists() && fs::remove_file(path).is_ok() {
                return fs::rename(&temporary, path).map_err(|error| ClientPackageError::Io {
                    path: path.to_path_buf(),
                    reason: error.to_string(),
                });
            }
            Err(ClientPackageError::Io {
                path: path.to_path_buf(),
                reason: error.to_string(),
            })
        }
    }
}

fn md5(bytes: &[u8]) -> [u8; 16] {
    md5::compute(bytes).0
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::test_support::TempDir;

    fn zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            for (name, bytes) in entries {
                writer
                    .start_file(
                        *name,
                        zip::write::SimpleFileOptions::default()
                            .compression_method(zip::CompressionMethod::Stored),
                    )
                    .expect("zip entry");
                writer.write_all(bytes).expect("zip write");
            }
            writer.finish().expect("zip finish");
        }
        cursor.into_inner()
    }

    fn manifest_for(packages: &[(&str, &[u8])]) -> String {
        let unpacked: Vec<u64> = packages
            .iter()
            .map(|(_, bytes)| bytes.len() as u64)
            .collect();
        manifest_with_unpacked(packages, &unpacked)
    }

    fn manifest_with_unpacked(packages: &[(&str, &[u8])], unpacked: &[u64]) -> String {
        let mut text = String::from("v0\r\n");
        for ((name, bytes), size) in packages.iter().zip(unpacked) {
            text.push_str(name);
            text.push_str("\r\n");
            text.push_str(&hex(&md5(bytes)));
            text.push_str("\r\n");
            text.push_str(&bytes.len().to_string());
            text.push_str("\r\n");
            text.push_str(&size.to_string());
            text.push_str("\r\n");
        }
        text
    }

    #[derive(Debug, Default)]
    struct FakeTransport {
        responses: Mutex<HashMap<String, PackageResponse>>,
        requests: Mutex<Vec<String>>,
    }

    impl FakeTransport {
        fn new(responses: impl IntoIterator<Item = (String, PackageResponse)>) -> Self {
            Self {
                responses: Mutex::new(responses.into_iter().collect()),
                requests: Mutex::new(Vec::new()),
            }
        }
    }

    impl PackageTransport for FakeTransport {
        fn fetch(
            &self,
            request: PackageRequest<'_>,
        ) -> Result<PackageResponse, ClientPackageError> {
            self.requests
                .lock()
                .expect("requests")
                .push(request.url.to_owned());
            self.responses
                .lock()
                .expect("responses")
                .get(request.url)
                .cloned()
                .ok_or_else(|| ClientPackageError::Transport("no fake response".to_owned()))
        }
    }

    fn ok(bytes: Vec<u8>) -> PackageResponse {
        PackageResponse { status: 200, bytes }
    }

    #[test]
    fn manifest_parses_the_deploy_format() {
        let zip = zip_bytes(&[("a.txt", b"hello")]);
        let text = manifest_for(&[("content-fonts.zip", &zip)]);
        let manifest = PackageManifest::parse(text.as_bytes()).expect("manifest");
        let entry = manifest.get("content-fonts.zip").expect("entry");
        assert_eq!(entry.packed_size, zip.len() as u64);
        assert_eq!(entry.md5, md5(&zip));
        assert_eq!(entry.unpacked_size, zip.len() as u64);
    }

    #[test]
    fn manifest_rejects_bad_md5_and_truncated_groups() {
        assert!(
            PackageManifest::parse(b"v0\r\ncontent-fonts.zip\r\nnot-hex\r\n1\r\n1\r\n").is_err()
        );
        assert!(PackageManifest::parse(b"v0\r\ncontent-fonts.zip\r\n").is_err());
        assert!(PackageManifest::parse(b"v1\r\n").is_err());
        let bad = b"v0\r\n../evil.zip\r\n00000000000000000000000000000000\r\n1\r\n1\r\n";
        assert!(PackageManifest::parse(bad).is_err());
    }

    #[test]
    fn zip_entries_use_backslashes_and_map_to_roots() {
        let package = zip_bytes(&[
            ("\\", b""),
            ("\\families\\", b""),
            ("families\\BuilderSans.json", b"{}"),
            ("BuilderSans-Regular.otf", b"font"),
        ]);
        let text = manifest_with_unpacked(&[("content-fonts.zip", &package)], &[6]);
        let directory = TempDir::new("client-packages-map");
        let version = ClientVersion::pinned();
        let manifest_url = version.manifest_url();
        let package_url = version.package_url("content-fonts.zip");
        let transport = FakeTransport::new([
            (manifest_url, ok(text.into_bytes())),
            (package_url, ok(package)),
        ]);
        let source = ClientPackages::online(directory.path(), version, Box::new(transport));
        let path = source
            .resolve("fonts/families/BuilderSans.json")
            .expect("resolve")
            .expect("unpacked");
        assert_eq!(
            path,
            directory
                .path()
                .join(PINNED_CLIENT_VERSION)
                .join("content/fonts/families/BuilderSans.json")
                .canonicalize()
                .expect("canonical")
        );
        assert_eq!(fs::read(&path).expect("read"), b"{}");
        // The platform and extra roots were not touched.
        assert!(
            !directory
                .path()
                .join(PINNED_CLIENT_VERSION)
                .join("ExtraContent")
                .exists()
        );
    }

    #[test]
    fn md5_mismatch_is_a_typed_failure_and_leaves_no_marker() {
        let package = zip_bytes(&[("families\\A.json", b"{}")]);
        let mut text = manifest_for(&[("content-fonts.zip", &package)]);
        // Change the manifest digest to a different value.
        let wrong = "0".repeat(32);
        text = text.replacen(&hex(&md5(&package)), &wrong, 1);
        let directory = TempDir::new("client-packages-md5");
        let version = ClientVersion::pinned();
        let transport = FakeTransport::new([
            (version.manifest_url(), ok(text.into_bytes())),
            (version.package_url("content-fonts.zip"), ok(package)),
        ]);
        let source = ClientPackages::online(directory.path(), version, Box::new(transport));
        let error = source
            .resolve("fonts/families/A.json")
            .expect_err("mismatch");
        assert!(matches!(error, ClientPackageError::Md5Mismatch { .. }));
        assert!(!source.cache().marker_path("content-fonts.zip").exists());
    }

    #[test]
    fn unpacked_size_mismatch_is_rejected() {
        let package = zip_bytes(&[("families\\A.json", b"{}")]);
        let mut text = manifest_for(&[("content-fonts.zip", &package)]);
        // Patch the unpacked size field (the last of the four lines).
        text = text.replacen("\r\n2\r\n2\r\n", "\r\n2\r\n3\r\n", 1);
        let directory = TempDir::new("client-packages-unpacked");
        let version = ClientVersion::pinned();
        let transport = FakeTransport::new([
            (version.manifest_url(), ok(text.into_bytes())),
            (version.package_url("content-fonts.zip"), ok(package)),
        ]);
        let source = ClientPackages::online(directory.path(), version, Box::new(transport));
        let error = source
            .resolve("fonts/families/A.json")
            .expect_err("size mismatch");
        assert!(matches!(
            error,
            ClientPackageError::UnpackedSizeMismatch { .. }
        ));
    }

    #[test]
    fn cache_wins_over_fetch_and_content_dir_is_not_consulted_here() {
        let package = zip_bytes(&[("families\\A.json", b"cached")]);
        let text = manifest_with_unpacked(&[("content-fonts.zip", &package)], &[6]);
        let directory = TempDir::new("client-packages-cache");
        let version = ClientVersion::pinned();
        let manifest_url = version.manifest_url();
        let package_url = version.package_url("content-fonts.zip");
        let transport = FakeTransport::new([
            (manifest_url.clone(), ok(text.into_bytes())),
            (package_url.clone(), ok(package)),
        ]);
        let source = ClientPackages::online(directory.path(), version.clone(), Box::new(transport));
        source
            .resolve("fonts/families/A.json")
            .expect("first")
            .expect("file");
        // Rebuild an offline source over the same cache: it must not need the
        // network at all.
        let offline = ClientPackages::offline(directory.path(), version);
        let path = offline
            .resolve("fonts/families/A.json")
            .expect("offline")
            .expect("cached");
        assert_eq!(fs::read(path).expect("read"), b"cached");
    }

    #[test]
    fn content_store_prefers_overlay_then_content_then_package() {
        let package = zip_bytes(&[("families\\package.json", b"package")]);
        let text = manifest_with_unpacked(&[("content-fonts.zip", &package)], &[7]);
        let directory = TempDir::new("client-packages-precedence");
        directory.write("content/rbxasset/fonts/families/overlay.json", b"overlay");
        directory.write("content/fonts/families/direct.json", b"direct");
        let version = ClientVersion::pinned();
        let manifest_url = version.manifest_url();
        let package_url = version.package_url("content-fonts.zip");
        let transport = std::sync::Arc::new(FakeTransport::new([
            (manifest_url, ok(text.into_bytes())),
            (package_url, ok(package)),
        ]));
        let source = ClientPackages::online(
            directory.path().join("cache"),
            version,
            Box::new(CountingTransport(transport.clone())),
        );
        let store = crate::ContentStore::open(
            Some(directory.path().join("content")),
            directory.path().to_path_buf(),
        )
        .expect("store")
        .with_client_packages(std::sync::Arc::new(source));
        assert_eq!(
            store
                .read_asset_path("fonts/families/overlay.json")
                .expect("overlay")
                .bytes,
            b"overlay"
        );
        assert_eq!(
            store
                .read_asset_path("fonts/families/direct.json")
                .expect("direct")
                .bytes,
            b"direct"
        );
        assert_eq!(
            store
                .read_asset_path("fonts/families/package.json")
                .expect("package")
                .bytes,
            b"package"
        );
        assert_eq!(
            transport.requests.lock().expect("requests").len(),
            2,
            "one manifest and one package request"
        );
    }

    /// Forwards to an `Arc` fake so the test can inspect request counts after
    /// the source takes ownership.
    #[derive(Debug)]
    struct CountingTransport(std::sync::Arc<FakeTransport>);

    impl PackageTransport for CountingTransport {
        fn fetch(
            &self,
            request: PackageRequest<'_>,
        ) -> Result<PackageResponse, ClientPackageError> {
            self.0.fetch(request)
        }
    }

    #[test]
    fn candidate_packages_follow_path_prefixes() {
        let fonts = candidate_packages("fonts/families/BuilderSans.json");
        assert_eq!(fonts.len(), 1);
        assert_eq!(fonts[0].name, "content-fonts.zip");
        let textures = candidate_packages("textures/studs.dds");
        assert_eq!(
            textures.iter().map(|p| p.name).collect::<Vec<_>>(),
            [
                "content-textures2.zip",
                "content-textures3.zip",
                "extracontent-textures.zip"
            ]
        );
        assert_eq!(
            candidate_packages("LuaPackages/Packages/x.ttf")[0].name,
            "extracontent-luapackages.zip"
        );
        assert_eq!(
            candidate_packages("translations/CoreScriptLocalization.csv")[0].name,
            "extracontent-translations.zip"
        );
        assert!(candidate_packages("unknown/file").is_empty());
    }

    #[test]
    fn unsafe_paths_and_zip_entries_are_rejected() {
        assert!(normalise_relative("../fonts/x").is_err());
        assert!(normalise_relative("fonts/../x").is_err());
        assert!(normalise_relative("/fonts/x").is_err());
        assert!(normalise_relative("fonts\\x").is_err());
        assert!(normalise_zip_entry("..\\evil").is_err());
        assert_eq!(
            normalise_zip_entry("\\families\\A.json").expect("safe"),
            Some("families/A.json".to_owned())
        );
    }

    #[test]
    fn version_resolution_reads_the_endpoint() {
        let body =
            br#"{"version":"0.750.0.7502041","clientVersionUpload":"version-70bb79661b974de9"}"#;
        let transport =
            FakeTransport::new([(CLIENT_VERSION_ENDPOINT.to_owned(), ok(body.to_vec()))]);
        let version = ClientVersion::resolve(&transport).expect("version");
        assert_eq!(version, ClientVersion::pinned());
        assert_eq!(
            ClientVersion::from_upload("70bb79661b974de9").expect("upload"),
            ClientVersion::pinned()
        );
        assert!(ClientVersion::from_upload("not a hash").is_err());
    }
}
