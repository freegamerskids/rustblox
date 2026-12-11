//! Studio source packages: version resolution, manifest verification and
//! unpacking.
//!
//! The player ships compiled patches, but the same client version's Studio
//! build ships the corresponding Luau **source** in two setup packages:
//! `extracontent-scripts.zip` (`CoreScripts/`, `PlayerScripts/`) and
//! `extracontent-luapackages.zip` (the rotriever `Packages/` layout). This
//! module resolves the Studio deploy hash, verifies the packages against the
//! deploy manifest's MD5, and turns their entries into files under the source
//! roots `CoreScripts`, `LuaPackages` and `PlayerScripts`.
//!
//! Every network request goes through the caller-supplied [`SourceTransport`],
//! so no default test touches the network. The crate does not write files; the
//! caller owns the cache directory.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::ZipArchive;

/// The Studio platform resolved by the version endpoint.
pub const STUDIO_VERSION_ENDPOINT: &str =
    "https://clientsettingscdn.roblox.com/v2/client-version/WindowsStudio64";
/// The setup CDN that hosts deploy manifests and packages.
pub const SETUP_CDN_BASE: &str = "https://setup.rbxcdn.com";
/// The Studio client version this checkout targets.
pub const PINNED_STUDIO_VERSION: &str = "0.750.0.7502041";
/// The Studio deploy hash of [`PINNED_STUDIO_VERSION`].
pub const PINNED_STUDIO_UPLOAD: &str = "version-1c723b482cbb4ba4";
/// The source package holding `CoreScripts/` and `PlayerScripts/`.
pub const STUDIO_SCRIPT_PACKAGE: &str = "extracontent-scripts.zip";
/// The source package holding the rotriever `Packages/` tree.
pub const STUDIO_LUAPACKAGES_PACKAGE: &str = "extracontent-luapackages.zip";
/// The source root directory for the scripts package.
pub const SCRIPT_SOURCE_ROOT: &str = "CoreScripts";
/// The source root directory for the second scripts package root.
pub const PLAYER_SCRIPT_SOURCE_ROOT: &str = "PlayerScripts";
/// The source root directory for the luapackages package.
pub const LUA_PACKAGES_SOURCE_ROOT: &str = "LuaPackages";

/// The largest version response accepted.
pub const MAX_VERSION_BYTES: u64 = 64 * 1024;
/// The largest deploy manifest accepted.
pub const MAX_MANIFEST_BYTES: u64 = 1 << 20;
/// The largest source package accepted.
pub const MAX_SOURCE_PACKAGE_BYTES: u64 = 64 << 20;

/// One request the source fetcher makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FetchRequest<'a> {
    /// The absolute HTTPS URL.
    pub url: &'a str,
    /// The largest body the transport may return.
    pub max_bytes: u64,
}

/// One response from the source fetcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchResponse {
    /// The HTTP status.
    pub status: u16,
    /// The body.
    pub bytes: Vec<u8>,
}

/// The injectable HTTPS transport for Studio source packages.
pub trait SourceTransport: Send + Sync {
    /// Fetches one URL.
    fn fetch(&self, request: FetchRequest<'_>) -> Result<FetchResponse, SourceError>;
}

/// A resolved Studio version and its deploy hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StudioVersion {
    version: String,
    upload: String,
}

impl StudioVersion {
    /// The recorded pin of this checkout.
    pub fn pinned() -> Self {
        Self {
            version: PINNED_STUDIO_VERSION.to_owned(),
            upload: PINNED_STUDIO_UPLOAD.to_owned(),
        }
    }

    /// Builds a version from a deploy hash, accepting a missing `version-`
    /// prefix.
    ///
    /// A hash different from the pin uses the hash as its cache key, because
    /// the human-readable version is unknown.
    pub fn from_upload(upload: &str) -> Result<Self, SourceError> {
        let upload = normalise_upload(upload)
            .ok_or_else(|| SourceError::Version(format!("invalid deploy hash {upload:?}")))?;
        let version = if upload == PINNED_STUDIO_UPLOAD {
            PINNED_STUDIO_VERSION.to_owned()
        } else {
            upload.clone()
        };
        Ok(Self { version, upload })
    }

    /// Queries the Studio version endpoint.
    pub fn resolve(transport: &dyn SourceTransport) -> Result<Self, SourceError> {
        let (version, upload) = query_version(transport)?;
        let version = if version.is_empty() {
            if upload == PINNED_STUDIO_UPLOAD {
                PINNED_STUDIO_VERSION.to_owned()
            } else {
                upload.clone()
            }
        } else {
            version
        };
        Ok(Self { version, upload })
    }

    /// Resolves an explicit version override.
    ///
    /// A deploy hash selects that build directly. A dotted version is checked
    /// against the version endpoint (the pinned dotted version is known
    /// locally and needs no request).
    pub fn resolve_override(
        transport: &dyn SourceTransport,
        value: &str,
    ) -> Result<Self, SourceError> {
        let value = value.trim();
        if is_dotted_version(value) {
            if value == PINNED_STUDIO_VERSION {
                return Ok(Self::pinned());
            }
            let (version, upload) = query_version(transport)?;
            if !version.is_empty() && version != value {
                return Err(SourceError::Version(format!(
                    "Studio endpoint reports {version}, not the requested {value}"
                )));
            }
            return Ok(Self {
                version: value.to_owned(),
                upload,
            });
        }
        Self::from_upload(value)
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

fn query_version(transport: &dyn SourceTransport) -> Result<(String, String), SourceError> {
    let response = transport.fetch(FetchRequest {
        url: STUDIO_VERSION_ENDPOINT,
        max_bytes: MAX_VERSION_BYTES,
    })?;
    if response.status != 200 {
        return Err(SourceError::HttpStatus {
            url: STUDIO_VERSION_ENDPOINT.to_owned(),
            status: response.status,
        });
    }
    let value: serde_json::Value = serde_json::from_slice(&response.bytes)
        .map_err(|error| SourceError::Version(error.to_string()))?;
    let upload = value
        .get("clientVersionUpload")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| SourceError::Version("response has no clientVersionUpload".to_owned()))?;
    let upload = normalise_upload(upload)
        .ok_or_else(|| SourceError::Version(format!("invalid deploy hash {upload:?}")))?;
    let version = value
        .get("version")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_owned();
    Ok((version, upload))
}

fn normalise_upload(upload: &str) -> Option<String> {
    let trimmed = upload.trim();
    let hash = trimmed.strip_prefix("version-").unwrap_or(trimmed);
    if hash.len() < 8 || hash.len() > 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("version-{}", hash.to_ascii_lowercase()))
}

fn is_dotted_version(value: &str) -> bool {
    let mut parts = value.split('.');
    let mut count = 0;
    for part in &mut parts {
        count += 1;
        if part.is_empty() || part.len() > 9 || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return false;
        }
    }
    count == 4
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
        self.md5.iter().map(|byte| format!("{byte:02x}")).collect()
    }
}

/// The deploy manifest: a version line and four lines per package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageManifest {
    entries: BTreeMap<String, PackageEntry>,
}

impl PackageManifest {
    /// Parses the CRLF manifest served by the setup CDN.
    pub fn parse(bytes: &[u8]) -> Result<Self, SourceError> {
        let text =
            std::str::from_utf8(bytes).map_err(|error| SourceError::Manifest(error.to_string()))?;
        let mut lines = text.lines();
        let Some(version) = lines.next() else {
            return Err(SourceError::Manifest("empty manifest".to_owned()));
        };
        if version.trim() != "v0" {
            return Err(SourceError::Manifest(format!(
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
                return Err(SourceError::Manifest(format!(
                    "invalid package name {name:?}"
                )));
            }
            let Some(md5_line) = lines.next() else {
                return Err(SourceError::Manifest(format!("{name}: missing MD5")));
            };
            let Some(packed_line) = lines.next() else {
                return Err(SourceError::Manifest(format!(
                    "{name}: missing packed size"
                )));
            };
            let Some(unpacked_line) = lines.next() else {
                return Err(SourceError::Manifest(format!(
                    "{name}: missing unpacked size"
                )));
            };
            let md5 = parse_md5(md5_line.trim())
                .ok_or_else(|| SourceError::Manifest(format!("{name}: invalid MD5")))?;
            let packed_size = parse_size(name, "packed", packed_line.trim())?;
            let unpacked_size = parse_size(name, "unpacked", unpacked_line.trim())?;
            let entry = PackageEntry {
                name: name.to_owned(),
                md5,
                packed_size,
                unpacked_size,
            };
            if entries.insert(name.to_owned(), entry).is_some() {
                return Err(SourceError::Manifest(format!("duplicate package {name}")));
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

/// Fetches and parses the deploy manifest for `version`.
pub fn fetch_manifest(
    transport: &dyn SourceTransport,
    version: &StudioVersion,
) -> Result<PackageManifest, SourceError> {
    let url = version.manifest_url();
    let response = transport.fetch(FetchRequest {
        url: &url,
        max_bytes: MAX_MANIFEST_BYTES,
    })?;
    if response.status != 200 {
        return Err(SourceError::HttpStatus {
            url,
            status: response.status,
        });
    }
    PackageManifest::parse(&response.bytes)
}

/// Verifies a package's MD5 and packed size against its manifest entry.
pub fn verify_package(bytes: &[u8], entry: &PackageEntry) -> Result<(), SourceError> {
    let digest = md5::compute(bytes);
    if digest.0 != entry.md5 {
        return Err(SourceError::Md5Mismatch {
            name: entry.name.clone(),
            expected: entry.md5_hex(),
            actual: hex(&digest.0),
        });
    }
    if bytes.len() as u64 != entry.packed_size {
        return Err(SourceError::SizeMismatch {
            name: entry.name.clone(),
            expected: entry.packed_size,
            actual: bytes.len() as u64,
        });
    }
    Ok(())
}

/// Downloads one package and verifies it against its manifest entry.
pub fn download_package(
    transport: &dyn SourceTransport,
    version: &StudioVersion,
    entry: &PackageEntry,
) -> Result<Vec<u8>, SourceError> {
    let url = version.package_url(&entry.name);
    let response = transport.fetch(FetchRequest {
        url: &url,
        max_bytes: MAX_SOURCE_PACKAGE_BYTES,
    })?;
    if response.status != 200 {
        return Err(SourceError::HttpStatus {
            url,
            status: response.status,
        });
    }
    verify_package(&response.bytes, entry)?;
    Ok(response.bytes)
}

/// One unpacked source file, with a `/`-separated path relative to `source/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFile {
    /// The path below the source root.
    pub path: String,
    /// The file bytes.
    pub bytes: Vec<u8>,
}

/// The files of one or more source packages.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceTree {
    files: Vec<SourceFile>,
}

impl SourceTree {
    /// Every file, in package order.
    pub fn files(&self) -> &[SourceFile] {
        &self.files
    }

    /// The number of files.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// Whether there are no files.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// The sum of the file sizes.
    pub fn total_bytes(&self) -> u64 {
        self.files.iter().map(|file| file.bytes.len() as u64).sum()
    }

    /// Appends another tree, rejecting duplicate paths.
    pub fn extend(&mut self, other: SourceTree) -> Result<(), SourceError> {
        let mut seen: BTreeSet<String> = self.files.iter().map(|file| file.path.clone()).collect();
        for file in other.files {
            if !seen.insert(file.path.clone()) {
                return Err(SourceError::DuplicateEntry { path: file.path });
            }
            self.files.push(file);
        }
        Ok(())
    }
}

/// Unpacks `extracontent-scripts.zip`.
///
/// Entries below `CoreScripts/` and `PlayerScripts/` keep their paths. Any
/// other top-level entry is rejected: the source contract has exactly those
/// two roots.
pub fn unpack_scripts(bytes: &[u8]) -> Result<SourceTree, SourceError> {
    let archive = ZipArchive::parse(bytes).map_err(SourceError::Zip)?;
    let mut files = Vec::new();
    for entry in archive.entries() {
        if entry.name().ends_with(['/', '\\']) {
            continue;
        }
        let path = normalise_entry(entry.name())?;
        if path.is_empty() {
            continue;
        }
        let root = path.split('/').next().unwrap_or("");
        if root != SCRIPT_SOURCE_ROOT && root != PLAYER_SCRIPT_SOURCE_ROOT {
            return Err(SourceError::UnexpectedEntry { path });
        }
        let bytes = archive.read(entry).map_err(SourceError::Zip)?;
        files.push(SourceFile {
            path,
            bytes: bytes.into_owned(),
        });
    }
    Ok(SourceTree { files })
}

/// Unpacks `extracontent-luapackages.zip` below `LuaPackages/`.
pub fn unpack_luapackages(bytes: &[u8]) -> Result<SourceTree, SourceError> {
    let archive = ZipArchive::parse(bytes).map_err(SourceError::Zip)?;
    let mut files = Vec::new();
    for entry in archive.entries() {
        if entry.name().ends_with(['/', '\\']) {
            continue;
        }
        let path = normalise_entry(entry.name())?;
        if path.is_empty() {
            continue;
        }
        let bytes = archive.read(entry).map_err(SourceError::Zip)?;
        files.push(SourceFile {
            path: format!("{LUA_PACKAGES_SOURCE_ROOT}/{path}"),
            bytes: bytes.into_owned(),
        });
    }
    Ok(SourceTree { files })
}

fn normalise_entry(name: &str) -> Result<String, SourceError> {
    let name = name.replace('\\', "/");
    if name.starts_with('/') {
        return Err(SourceError::UnsafeEntry { path: name });
    }
    let mut parts = Vec::new();
    for part in name.split('/') {
        if part.is_empty()
            || part == "."
            || part == ".."
            || part.contains('\0')
            || part.contains(':')
        {
            return Err(SourceError::UnsafeEntry { path: name });
        }
        parts.push(part);
    }
    Ok(parts.join("/"))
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

fn parse_size(name: &str, field: &str, text: &str) -> Result<u64, SourceError> {
    text.parse::<u64>()
        .map_err(|_| SourceError::Manifest(format!("{name}: invalid {field} size")))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A failure while resolving, verifying or unpacking Studio source packages.
#[derive(Debug)]
pub enum SourceError {
    /// The transport failed.
    Transport(String),
    /// The endpoint or package returned a non-200 status.
    HttpStatus {
        /// The request URL.
        url: String,
        /// The status.
        status: u16,
    },
    /// The version endpoint response is malformed or inconsistent.
    Version(String),
    /// The deploy manifest is malformed.
    Manifest(String),
    /// The manifest does not list a required package.
    MissingPackage(String),
    /// The package body does not match the manifest MD5.
    Md5Mismatch {
        /// The package name.
        name: String,
        /// The manifest digest.
        expected: String,
        /// The body digest.
        actual: String,
    },
    /// The package body does not match the manifest size.
    SizeMismatch {
        /// The package name.
        name: String,
        /// The manifest size.
        expected: u64,
        /// The actual size.
        actual: u64,
    },
    /// A package archive is malformed.
    Zip(crate::ZipError),
    /// A zip entry path is absolute or escapes the root.
    UnsafeEntry {
        /// The rejected path.
        path: String,
    },
    /// The scripts package contains an entry outside its two source roots.
    UnexpectedEntry {
        /// The rejected path.
        path: String,
    },
    /// Two packages produced the same destination path.
    DuplicateEntry {
        /// The duplicate path.
        path: String,
    },
}

impl fmt::Display for SourceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(message) => write!(formatter, "transport: {message}"),
            Self::HttpStatus { url, status } => write!(formatter, "{url} returned HTTP {status}"),
            Self::Version(message) => write!(formatter, "Studio version: {message}"),
            Self::Manifest(message) => write!(formatter, "deploy manifest: {message}"),
            Self::MissingPackage(name) => write!(formatter, "deploy manifest has no {name}"),
            Self::Md5Mismatch {
                name,
                expected,
                actual,
            } => write!(
                formatter,
                "{name} MD5 mismatch: manifest {expected}, download {actual}"
            ),
            Self::SizeMismatch {
                name,
                expected,
                actual,
            } => write!(
                formatter,
                "{name} size mismatch: manifest {expected}, download {actual}"
            ),
            Self::Zip(error) => write!(formatter, "source package: {error}"),
            Self::UnsafeEntry { path } => write!(formatter, "unsafe source entry {path:?}"),
            Self::UnexpectedEntry { path } => write!(
                formatter,
                "source scripts entry {path:?} is outside CoreScripts/ and PlayerScripts/"
            ),
            Self::DuplicateEntry { path } => write!(formatter, "duplicate source entry {path:?}"),
        }
    }
}

impl std::error::Error for SourceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Zip(error) => Some(error),
            _ => None,
        }
    }
}

impl From<crate::ZipError> for SourceError {
    fn from(error: crate::ZipError) -> Self {
        Self::Zip(error)
    }
}
