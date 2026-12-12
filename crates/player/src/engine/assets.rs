//! Content-directory wiring: the local store, provider and decoded assets.
//!
//! [`ContentConfig`] resolves the `--content-dir` option (or the default
//! `<place-directory>/content`) and reports the startup errors of
//! `docs/spec/assets.md` section 11. [`ContentHost`] owns the read-only
//! [`rbx_assets::ContentProvider`] for one run or one shared session and adapts
//! it to the surfaces the script host, renderer and audio mixer consume:
//!
//! - [`rbx_script::ContentService`] for `ContentProvider` and `InsertService`;
//! - [`rbx_script::SoundAssetResolver`] for `Sound` and `AudioPlayer`;
//! - part-local [`rbx_render::MeshData`] and [`rbx_render::TextureData`] values
//!   for the frame snapshot and the canvas overlay;
//! - untracked animation containers for `Animator:LoadAnimation`.
//!
//! No network I/O happens here. `http` and `https` references are manifest
//! keys only, and the content directory is never created or modified.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::Duration;

use super::auth::FetchAuth;
use rbx_assets::{
    ACCEPT_ENCODING, AssetBytes, AssetContainer, AssetKind, CLIENT_PACKAGE_USER_AGENT,
    ClientPackageError, ClientPackages, ClientVersion, ContentProvider, ContentRef, ContentStore,
    DEFAULT_USER_AGENT, DiskCache, FetchManager, FetchPolicy, LoadError, LoadErrorKind,
    MAX_REMOTE_ASSET_BYTES, ManifestError, PackageRequest, PackageResponse, PackageTransport,
    RemoteError, RemoteErrorKind, RemoteRequest, RemoteResponse, RemoteSource, RemoteStatus,
    Sleeper, ThumbnailRequest, ThumbnailType,
};
use rbx_dom::{Dom, Instance};
use rbx_formats::Tree;
use rbx_formats::dom::tree_to_dom;
use rbx_formats::xml::XmlReader;
use rbx_math::{Vector2, Vector3};
use rbx_physics::{CollisionFidelity, PartCollision};
use rbx_render::{
    Material, MaterialTextures, MeshData, TERRAIN_MATERIALS, TerrainAxis, TextureData,
};
use rbx_script::{
    ContentEvent, ContentKind, ContentService, ContentStatus, SoundAsset, SoundAssetResolver,
};
use rbx_variant::{Content, Ref, Variant};

use crate::engine::PlaceFormat;
use crate::engine::audio::SoundAssetProbe;
use crate::engine::metadata::ReflectionMetadata;

/// A fatal content-directory or manifest problem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentError {
    /// An explicit `--content-dir` path does not exist.
    Missing(PathBuf),
    /// An explicit `--content-dir` path is not a directory.
    NotDirectory(PathBuf),
    /// `manifest.json` is malformed or one of its paths is invalid.
    Manifest {
        /// The manifest path.
        path: PathBuf,
        /// The reader's reason.
        reason: String,
    },
    /// The asset cache directory cannot be opened.
    Cache {
        /// The cache path.
        path: PathBuf,
        /// The reason.
        reason: String,
    },
    /// A model or animation container could not be parsed.
    Container(String),
}

impl fmt::Display for ContentError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(path) => {
                write!(
                    formatter,
                    "content directory {} does not exist",
                    path.display()
                )
            }
            Self::NotDirectory(path) => write!(
                formatter,
                "content directory {} is not a directory",
                path.display()
            ),
            Self::Manifest { path, reason } => {
                write!(formatter, "content manifest {}: {reason}", path.display())
            }
            Self::Cache { path, reason } => {
                write!(
                    formatter,
                    "asset cache directory {}: {reason}",
                    path.display()
                )
            }
            Self::Container(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for ContentError {}

impl From<ContentError> for rbx_script::ScriptError {
    fn from(error: ContentError) -> Self {
        Self::Lua(error.to_string())
    }
}

/// Official client package settings for one run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientPackageConfig {
    enabled: bool,
    cache_dir: PathBuf,
    version: ClientVersion,
}

impl ClientPackageConfig {
    /// Builds a configuration with an explicit version.
    pub fn new(enabled: bool, cache_dir: impl Into<PathBuf>, version: ClientVersion) -> Self {
        Self {
            enabled,
            cache_dir: cache_dir.into(),
            version,
        }
    }

    /// Builds the pinned version, optionally overridden by a deploy hash.
    pub fn pinned(
        enabled: bool,
        cache_dir: impl Into<PathBuf>,
        upload: Option<&str>,
    ) -> Result<Self, ClientPackageError> {
        let version = match upload {
            Some(upload) => ClientVersion::from_upload(upload)?,
            None => ClientVersion::pinned(),
        };
        Ok(Self::new(enabled, cache_dir, version))
    }

    /// Whether missing packages may be downloaded.
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// The root that holds one directory per client version.
    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    /// The resolved client version.
    pub fn version(&self) -> &ClientVersion {
        &self.version
    }

    /// The `ExtraContent` root for this version.
    pub fn extra_content_root(&self) -> PathBuf {
        rbx_assets::PackageCache::new(&self.cache_dir, &self.version).extra_content_root()
    }

    /// The client content root for this version.
    pub fn content_root(&self) -> PathBuf {
        rbx_assets::PackageCache::new(&self.cache_dir, &self.version).content_root()
    }
}

/// Remote fetching settings for one run.
#[derive(Debug, Clone)]
pub struct RemoteConfig {
    enabled: bool,
    cache_dir: PathBuf,
    policy: FetchPolicy,
    auth: Option<FetchAuth>,
}

impl RemoteConfig {
    /// Builds a remote config with the default policy.
    pub fn new(enabled: bool, cache_dir: impl Into<PathBuf>) -> Self {
        Self {
            enabled,
            cache_dir: cache_dir.into(),
            policy: FetchPolicy::default(),
            auth: None,
        }
    }

    /// Whether network fetching is enabled.
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// The cache directory.
    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    /// The fetch policy.
    pub fn policy(&self) -> &FetchPolicy {
        &self.policy
    }

    /// Replaces the policy.
    pub fn with_policy(mut self, policy: FetchPolicy) -> Self {
        self.policy = policy;
        self
    }

    /// Attaches the run's authenticated session, when one was supplied.
    pub fn with_auth(mut self, auth: Option<FetchAuth>) -> Self {
        self.auth = auth;
        self
    }

    /// The authenticated session used for Roblox-host requests.
    pub fn auth(&self) -> Option<&FetchAuth> {
        self.auth.as_ref()
    }
}

/// The resolved content directory and project root of one run.
#[derive(Debug, Clone)]
pub struct ContentConfig {
    directory: Option<PathBuf>,
    project_root: PathBuf,
    remote: Option<RemoteConfig>,
    client_packages: Option<ClientPackageConfig>,
    note: Option<String>,
}

impl ContentConfig {
    /// Resolves `--content-dir` against the place file.
    ///
    /// An explicit path is relative to the process working directory and must
    /// exist; the default is `<place-directory>/content`, which may be absent.
    pub fn resolve(place: &Path, explicit: Option<PathBuf>) -> Result<Self, ContentError> {
        let canonical_place = place.canonicalize().unwrap_or_else(|_| place.to_path_buf());
        let project_root = canonical_place
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        match explicit {
            Some(directory) => {
                if !directory.exists() {
                    return Err(ContentError::Missing(directory));
                }
                if !directory.is_dir() {
                    return Err(ContentError::NotDirectory(directory));
                }
                Ok(Self {
                    directory: Some(directory),
                    project_root,
                    remote: None,
                    client_packages: None,
                    note: None,
                })
            }
            None => {
                let directory = project_root.join("content");
                if directory.is_dir() {
                    Ok(Self {
                        directory: Some(directory),
                        project_root,
                        remote: None,
                        client_packages: None,
                        note: None,
                    })
                } else {
                    let note = directory.exists().then(|| {
                        format!(
                            "content directory {} is not a directory; using an empty store",
                            directory.display()
                        )
                    });
                    Ok(Self {
                        directory: None,
                        project_root,
                        remote: None,
                        client_packages: None,
                        note,
                    })
                }
            }
        }
    }

    /// A config with no content directory.
    pub fn empty(project_root: impl Into<PathBuf>) -> Self {
        Self {
            directory: None,
            project_root: project_root.into(),
            remote: None,
            client_packages: None,
            note: None,
        }
    }

    /// The content directory, when one was supplied.
    pub fn directory(&self) -> Option<&Path> {
        self.directory.as_deref()
    }

    /// The project root used by `rbxlocal://`.
    pub fn project_root(&self) -> &Path {
        &self.project_root
    }

    /// A non-fatal startup note for `--verbose`.
    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    /// Installs the remote fetching settings.
    pub fn with_remote(mut self, remote: RemoteConfig) -> Self {
        self.remote = Some(remote);
        self
    }

    /// The remote fetching settings, when installed.
    pub fn remote(&self) -> Option<&RemoteConfig> {
        self.remote.as_ref()
    }

    /// Installs the official client package source.
    pub fn with_client_packages(mut self, packages: ClientPackageConfig) -> Self {
        self.client_packages = Some(packages);
        self
    }

    /// The official client package settings, when installed.
    pub fn client_packages(&self) -> Option<&ClientPackageConfig> {
        self.client_packages.as_ref()
    }

    /// The `ExtraContent` root of the package cache, when packages are
    /// installed.
    pub fn extra_content_root(&self) -> Option<PathBuf> {
        self.client_packages
            .as_ref()
            .map(ClientPackageConfig::extra_content_root)
    }

    /// Opens the store this config describes.
    pub fn open(&self) -> Result<ContentStore, ContentError> {
        let path = self
            .directory
            .as_ref()
            .map(|directory| directory.join("manifest.json"));
        let store = ContentStore::open(self.directory.clone(), self.project_root.clone()).map_err(
            |error| ContentError::Manifest {
                path: path.unwrap_or_else(|| PathBuf::from("manifest.json")),
                reason: error.message().to_owned(),
            },
        )?;
        let Some(packages) = &self.client_packages else {
            return Ok(store);
        };
        let source = if packages.enabled {
            ClientPackages::online(
                packages.cache_dir.clone(),
                packages.version.clone(),
                Box::new(UreqPackageTransport::new()),
            )
        } else {
            ClientPackages::offline(packages.cache_dir.clone(), packages.version.clone())
        };
        Ok(store.with_client_packages(Arc::new(source)))
    }
}

/// The production HTTP transport for public asset delivery.
///
/// The agent has a 30 second request timeout, no cookie jar and no automatic
/// redirects: its `fetch` follows at most five redirects itself and only
/// to `https` URLs on `rbxcdn.com` or its subdomains.
pub struct UreqRemoteSource {
    agent: ureq::Agent,
    auth: Option<FetchAuth>,
}

impl fmt::Debug for UreqRemoteSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UreqRemoteSource")
            .field("endpoint", &ASSET_DELIVERY_ENDPOINT)
            .finish_non_exhaustive()
    }
}

impl Default for UreqRemoteSource {
    fn default() -> Self {
        Self::new()
    }
}

const ASSET_DELIVERY_ENDPOINT: &str = "https://assetdelivery.roblox.com/v1/asset?id=";
const MAX_REDIRECTS: usize = 5;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

impl UreqRemoteSource {
    /// Builds the production transport.
    pub fn new() -> Self {
        Self::with_auth(None)
    }

    /// Builds the production transport with an authenticated session.
    pub fn with_auth(auth: Option<FetchAuth>) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout(REQUEST_TIMEOUT)
            .redirects(0)
            .build();
        Self { agent, auth }
    }
}

impl RemoteSource for UreqRemoteSource {
    fn fetch(&self, request: &RemoteRequest) -> Result<RemoteResponse, RemoteError> {
        if let Some(thumbnail) = request.thumbnail() {
            return self.fetch_thumbnail(thumbnail);
        }
        let url = format!("{ASSET_DELIVERY_ENDPOINT}{}", request.asset_id());
        self.get(&url, request.user_agent(), request.if_none_match())
    }

    fn fetch_thumbnail(&self, request: &ThumbnailRequest) -> Result<RemoteResponse, RemoteError> {
        let api_url = thumbnail_api_url(request)?;
        // The JSON document is parsed here, so ask for it uncompressed.
        let api = self.get_encoded(&api_url, DEFAULT_USER_AGENT, None, "identity")?;
        if api.status != RemoteStatus::Ok {
            return Ok(api);
        }
        let image_url: String = serde_json::from_slice::<serde_json::Value>(&api.bytes)
            .ok()
            .and_then(|document| {
                document
                    .get("data")?
                    .as_array()?
                    .iter()
                    .find(|entry| {
                        entry.get("state").and_then(|state| state.as_str()) == Some("Completed")
                    })?
                    .get("imageUrl")?
                    .as_str()
                    .map(str::to_owned)
            })
            .ok_or_else(|| {
                RemoteError::new(
                    RemoteErrorKind::Transport,
                    format!("thumbnails API returned no completed image for {}", api_url),
                )
            })?;
        let image = self.get(&image_url, DEFAULT_USER_AGENT, None)?;
        Ok(image)
    }
}

impl UreqRemoteSource {
    /// Performs one GET, following at most [`MAX_REDIRECTS`] HTTPS redirects.
    fn get(
        &self,
        url: &str,
        user_agent: &str,
        etag: Option<&str>,
    ) -> Result<RemoteResponse, RemoteError> {
        self.get_encoded(url, user_agent, etag, ACCEPT_ENCODING)
    }

    fn get_encoded(
        &self,
        url: &str,
        user_agent: &str,
        etag: Option<&str>,
        accept_encoding: &str,
    ) -> Result<RemoteResponse, RemoteError> {
        let mut url = url.to_owned();
        for _ in 0..=MAX_REDIRECTS {
            let mut call = self
                .agent
                .get(&url)
                .set("User-Agent", user_agent)
                .set("Accept", "*/*")
                .set("Accept-Encoding", accept_encoding);
            if let Some(etag) = etag {
                call = call.set("If-None-Match", etag);
            }
            // The session cookie never leaves the roblox.com domain; a
            // redirect to the CDN or to another host is fetched anonymously.
            if let Some(cookie) = crate::engine::auth::request_cookie(&url, self.auth.as_ref()) {
                call = call.set("Cookie", &cookie);
            }
            let response = match call.call() {
                Ok(response) => response,
                Err(ureq::Error::Status(code, response)) => {
                    return Ok(remote_status_response(code, &response));
                }
                Err(ureq::Error::Transport(error)) => return Err(transport_error(error)),
            };
            if is_redirect(response.status()) {
                let Some(location) = response.header("Location") else {
                    return Err(RemoteError::new(
                        RemoteErrorKind::RedirectRefused,
                        "redirect response has no Location header",
                    ));
                };
                url = redirect_target(location)?;
                continue;
            }
            return read_response(response);
        }
        Err(RemoteError::new(
            RemoteErrorKind::TooManyRedirects,
            format!("more than {MAX_REDIRECTS} redirects"),
        ))
    }
}

/// The public thumbnails endpoint for one request.
///
/// The user thumbnail families are the desktop People/Gallery surfaces; the
/// asset family covers places that ask for an asset thumbnail by id. A type
/// the public API does not expose by id is refused rather than guessed.
fn thumbnail_api_url(request: &ThumbnailRequest) -> Result<String, RemoteError> {
    let id = request.id();
    let size = request.size();
    let url = match request.thumbnail_type() {
        ThumbnailType::AvatarHeadShot => format!(
            "https://thumbnails.roblox.com/v1/users/avatar-headshot?userIds={id}&size={size}&format=Png&isCircular=false"
        ),
        ThumbnailType::Avatar => format!(
            "https://thumbnails.roblox.com/v1/users/avatar?userIds={id}&size={size}&format=Png&isCircular=false"
        ),
        ThumbnailType::AvatarBust => format!(
            "https://thumbnails.roblox.com/v1/users/avatar-bust?userIds={id}&size={size}&format=Png&isCircular=false"
        ),
        ThumbnailType::Asset => {
            format!("https://thumbnails.roblox.com/v1/assets?assetIds={id}&size={size}&format=Png")
        }
        ThumbnailType::GameIcon => format!(
            "https://thumbnails.roblox.com/v1/games/icons?universeIds={id}&size={size}&format=Png&isCircular=false"
        ),
        other => {
            return Err(RemoteError::new(
                RemoteErrorKind::Transport,
                format!(
                    "the public thumbnails API has no {} request by id {id}",
                    other.as_str()
                ),
            ));
        }
    };
    Ok(url)
}

fn is_redirect(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

fn redirect_target(location: &str) -> Result<String, RemoteError> {
    let Some((scheme, rest)) = location.split_once("://") else {
        return Err(RemoteError::new(
            RemoteErrorKind::RedirectRefused,
            format!("redirect target `{location}` is not absolute"),
        ));
    };
    if !scheme.eq_ignore_ascii_case("https") {
        return Err(RemoteError::new(
            RemoteErrorKind::RedirectRefused,
            format!("redirect target `{location}` is not HTTPS"),
        ));
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return Err(RemoteError::new(
            RemoteErrorKind::RedirectRefused,
            format!("redirect target `{location}` has no plain host"),
        ));
    }
    let host = authority
        .strip_prefix('[')
        .and_then(|rest| rest.split_once(']'))
        .map(|(host, _)| host)
        .unwrap_or_else(|| authority.split(':').next().unwrap_or_default());
    let host = host.to_ascii_lowercase();
    let is_cdn = host == "rbxcdn.com" || host.ends_with(".rbxcdn.com");
    if !is_cdn {
        return Err(RemoteError::new(
            RemoteErrorKind::RedirectRefused,
            format!("redirect target `{location}` is not an rbxcdn.com host"),
        ));
    }
    Ok(location.to_owned())
}

fn remote_status_response(code: u16, response: &ureq::Response) -> RemoteResponse {
    RemoteResponse {
        status: RemoteStatus::from_code(code),
        bytes: Vec::new(),
        content_type: response.header("Content-Type").map(str::to_owned),
        content_encoding: response.header("Content-Encoding").map(str::to_owned),
        etag: response.header("ETag").map(str::to_owned),
    }
}

fn read_response(response: ureq::Response) -> Result<RemoteResponse, RemoteError> {
    let status = RemoteStatus::from_code(response.status());
    let content_type = response.header("Content-Type").map(str::to_owned);
    let content_encoding = response.header("Content-Encoding").map(str::to_owned);
    let etag = response.header("ETag").map(str::to_owned);
    if status == RemoteStatus::NotModified {
        return Ok(RemoteResponse {
            status,
            bytes: Vec::new(),
            content_type,
            content_encoding,
            etag,
        });
    }
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_REMOTE_ASSET_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| RemoteError::new(RemoteErrorKind::Transport, error.to_string()))?;
    if bytes.len() as u64 > MAX_REMOTE_ASSET_BYTES {
        return Err(RemoteError::new(
            RemoteErrorKind::TooLarge,
            format!("body is larger than {} bytes", MAX_REMOTE_ASSET_BYTES),
        ));
    }
    Ok(RemoteResponse {
        status,
        bytes,
        content_type,
        content_encoding,
        etag,
    })
}

fn transport_error(error: ureq::Transport) -> RemoteError {
    let message = error
        .message()
        .map(str::to_owned)
        .unwrap_or_else(|| error.to_string());
    let lowered = message.to_ascii_lowercase();
    let kind = if lowered.contains("timed out") || lowered.contains("timeout") {
        RemoteErrorKind::Timeout
    } else {
        RemoteErrorKind::Transport
    };
    RemoteError::new(kind, message)
}

/// The production HTTPS transport for official client packages.
///
/// The agent has a 60 second timeout and follows the CDN's redirects. It uses
/// the project user agent and never sends credentials.
pub struct UreqPackageTransport {
    agent: ureq::Agent,
}

impl fmt::Debug for UreqPackageTransport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UreqPackageTransport")
            .field("endpoint", &rbx_assets::SETUP_CDN_BASE)
            .finish_non_exhaustive()
    }
}

impl Default for UreqPackageTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl UreqPackageTransport {
    /// Builds the production transport.
    pub fn new() -> Self {
        Self {
            agent: ureq::AgentBuilder::new()
                .timeout(Duration::from_secs(60))
                .build(),
        }
    }
}

impl PackageTransport for UreqPackageTransport {
    fn fetch(&self, request: PackageRequest<'_>) -> Result<PackageResponse, ClientPackageError> {
        let response = match self
            .agent
            .get(request.url)
            .set("User-Agent", CLIENT_PACKAGE_USER_AGENT)
            .set("Accept", "*/*")
            .call()
        {
            Ok(response) => response,
            Err(ureq::Error::Status(status, _)) => {
                return Ok(PackageResponse {
                    status,
                    bytes: Vec::new(),
                });
            }
            Err(ureq::Error::Transport(error)) => {
                return Err(ClientPackageError::Transport(error.to_string()));
            }
        };
        let status = response.status();
        if status != 200 {
            return Ok(PackageResponse {
                status,
                bytes: Vec::new(),
            });
        }
        let mut bytes = Vec::new();
        response
            .into_reader()
            .take(request.max_bytes.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|error| ClientPackageError::Transport(error.to_string()))?;
        if bytes.len() as u64 > request.max_bytes {
            return Err(ClientPackageError::TooLarge {
                url: request.url.to_owned(),
                limit: request.max_bytes,
            });
        }
        Ok(PackageResponse { status, bytes })
    }
}

/// One official material texture pack's map asset ids.
///
/// Roblox publishes material maps as asset-delivery `TexturePack` assets. The
/// pinned client's `PartMaterialInfos2022` table references them by asset id;
/// the ids below are the public 2022/2023 texture pack maps for the same
/// material families (`MaximumADHD/Roblox-Materials` is the public snapshot
/// used to pair names with the ids, and the client's own 2026 re-uploads were
/// matched image-for-image where available). They are references only: the
/// maps are fetched at runtime into the git-ignored asset cache and are never
/// committed.
#[derive(Debug, Clone, Copy)]
struct OfficialMaterialMaps {
    material: Material,
    color: Option<u64>,
    normal: Option<u64>,
    roughness: Option<u64>,
    metalness: Option<u64>,
}

const OFFICIAL_MATERIAL_MAPS: &[OfficialMaterialMaps] = &[
    OfficialMaterialMaps {
        material: Material::Asphalt,
        color: Some(93760483062426),
        normal: Some(71222370436216),
        roughness: Some(127460315677368),
        metalness: None,
    },
    OfficialMaterialMaps {
        material: Material::Basalt,
        color: Some(131167826494038),
        normal: Some(102996046482757),
        roughness: Some(72747052710943),
        metalness: None,
    },
    OfficialMaterialMaps {
        material: Material::Brick,
        color: Some(105907702570155),
        normal: Some(95213713051668),
        roughness: Some(110687931552947),
        metalness: None,
    },
    OfficialMaterialMaps {
        material: Material::CeramicTiles,
        color: Some(17429425079),
        normal: Some(17429425915),
        roughness: Some(17429426861),
        metalness: Some(17429426100),
    },
    OfficialMaterialMaps {
        material: Material::ClayRoofTiles,
        color: Some(18147681935),
        normal: Some(18147683410),
        roughness: Some(18147684855),
        metalness: None,
    },
    OfficialMaterialMaps {
        material: Material::Cobblestone,
        color: Some(109233253581313),
        normal: Some(110426889496760),
        roughness: Some(123079738217401),
        metalness: None,
    },
    OfficialMaterialMaps {
        material: Material::Concrete,
        color: Some(94397632175722),
        normal: Some(137750621165234),
        roughness: Some(84678414820053),
        metalness: None,
    },
    OfficialMaterialMaps {
        material: Material::CorrodedMetal,
        color: Some(93432967062797),
        normal: Some(79556365947166),
        roughness: Some(119971623184180),
        metalness: Some(136935150640534),
    },
    OfficialMaterialMaps {
        material: Material::CrackedLava,
        color: Some(128637515301892),
        normal: Some(75628265850422),
        roughness: Some(102491078275449),
        metalness: None,
    },
    OfficialMaterialMaps {
        material: Material::DiamondPlate,
        color: Some(95903085020032),
        normal: Some(100666168561647),
        roughness: Some(97389960444754),
        metalness: Some(77782999269575),
    },
    OfficialMaterialMaps {
        material: Material::Fabric,
        color: Some(9920517696),
        normal: Some(9873280412),
        roughness: Some(9873282563),
        metalness: None,
    },
    OfficialMaterialMaps {
        material: Material::Foil,
        color: Some(120653673994996),
        normal: Some(89740061683493),
        roughness: Some(126792397501721),
        metalness: Some(9424786272),
    },
    OfficialMaterialMaps {
        material: Material::Glacier,
        color: Some(89957474648016),
        normal: Some(102830670878238),
        roughness: Some(99794383278188),
        metalness: None,
    },
    OfficialMaterialMaps {
        material: Material::Glass,
        color: Some(9438868521),
        normal: Some(7547304785),
        roughness: Some(7547304892),
        metalness: None,
    },
    OfficialMaterialMaps {
        material: Material::Granite,
        color: Some(92094901657909),
        normal: Some(72852823001993),
        roughness: Some(78702300616915),
        metalness: None,
    },
    OfficialMaterialMaps {
        material: Material::Grass,
        color: Some(135785243529195),
        normal: Some(125141052412328),
        roughness: Some(102189931454389),
        metalness: None,
    },
    OfficialMaterialMaps {
        material: Material::Ground,
        color: Some(99369780443350),
        normal: Some(118762838103482),
        roughness: Some(72785313750716),
        metalness: None,
    },
    OfficialMaterialMaps {
        material: Material::Ice,
        color: Some(86858312383681),
        normal: Some(118351132266496),
        roughness: Some(73692667264047),
        metalness: None,
    },
    OfficialMaterialMaps {
        material: Material::LeafyGrass,
        color: Some(134235782589747),
        normal: Some(74631298728768),
        roughness: Some(93255287985745),
        metalness: None,
    },
    OfficialMaterialMaps {
        material: Material::Limestone,
        color: Some(75149607824260),
        normal: Some(82212494843564),
        roughness: Some(129711949925452),
        metalness: None,
    },
    OfficialMaterialMaps {
        material: Material::Marble,
        color: Some(113384602784146),
        normal: Some(120223557836613),
        roughness: Some(106225584030787),
        metalness: None,
    },
    OfficialMaterialMaps {
        material: Material::Metal,
        color: Some(9920574687),
        normal: Some(9873295432),
        roughness: Some(9873318890),
        metalness: Some(9873318201),
    },
    OfficialMaterialMaps {
        material: Material::Mud,
        color: Some(82130076242912),
        normal: Some(112041271350774),
        roughness: Some(121260006493034),
        metalness: None,
    },
    OfficialMaterialMaps {
        material: Material::Pavement,
        color: Some(120209472751245),
        normal: Some(124047559416349),
        roughness: Some(77910665687263),
        metalness: None,
    },
    OfficialMaterialMaps {
        material: Material::Pebble,
        color: Some(104768367926186),
        normal: Some(99000704060990),
        roughness: Some(89182353472856),
        metalness: None,
    },
    OfficialMaterialMaps {
        material: Material::Plastic,
        color: None,
        normal: Some(9475362634),
        roughness: None,
        metalness: None,
    },
    OfficialMaterialMaps {
        material: Material::Rock,
        color: Some(94709519840310),
        normal: Some(82372403221805),
        roughness: Some(94800402410939),
        metalness: None,
    },
    OfficialMaterialMaps {
        material: Material::RoofShingles,
        color: Some(119722544879522),
        normal: Some(77534750680073),
        roughness: Some(129397260312247),
        metalness: None,
    },
    OfficialMaterialMaps {
        material: Material::Rubber,
        color: Some(14108673018),
        normal: Some(14108674698),
        roughness: Some(14108675142),
        metalness: Some(14108674894),
    },
    OfficialMaterialMaps {
        material: Material::Salt,
        color: Some(71928448827421),
        normal: Some(131613202488773),
        roughness: Some(96381469374994),
        metalness: None,
    },
    OfficialMaterialMaps {
        material: Material::Sand,
        color: Some(9920596120),
        normal: Some(9439596530),
        roughness: Some(9439596711),
        metalness: None,
    },
    OfficialMaterialMaps {
        material: Material::Sandstone,
        color: Some(75311569459836),
        normal: Some(86625778869912),
        roughness: Some(93308437897556),
        metalness: None,
    },
    OfficialMaterialMaps {
        material: Material::Slate,
        color: Some(87694454713126),
        normal: Some(78438403538623),
        roughness: Some(111124347732838),
        metalness: None,
    },
    OfficialMaterialMaps {
        material: Material::Snow,
        color: Some(122516838846611),
        normal: Some(113863498687141),
        roughness: Some(97961283809970),
        metalness: None,
    },
    OfficialMaterialMaps {
        material: Material::Wood,
        color: Some(96118387554944),
        normal: Some(93921150047881),
        roughness: Some(80341899353501),
        metalness: None,
    },
    OfficialMaterialMaps {
        material: Material::WoodPlanks,
        color: Some(87745764101174),
        normal: Some(137375490342653),
        roughness: Some(89312947414631),
        metalness: None,
    },
];

/// One pending official map role inside [`ContentHost`].
#[derive(Debug)]
struct PendingOfficialMap {
    material: Material,
    role: u8,
    content: String,
}

/// Official maps are requested asynchronously; loaded roles are applied to the
/// generated atlas as they arrive.
#[derive(Debug, Default)]
struct OfficialMaterialLoader {
    pending: Vec<PendingOfficialMap>,
}

fn set_material_role(
    textures: &mut MaterialTextures,
    material: Material,
    role: u8,
    texture: &TextureData,
) {
    match role {
        0 => textures.set_tile(material, Some(texture), None, None, None, None),
        1 => textures.set_tile(material, None, Some(texture), None, None, None),
        2 => textures.set_tile(material, None, None, None, Some(texture), None),
        _ => textures.set_tile(material, None, None, None, None, Some(texture)),
    }
}

/// The engine's content backend for one run or one shared session.
///
/// A session shares one host, so a status transition happens once and must be
/// observed by every context. The host publishes each provider event with a
/// global sequence number; each [`ContextContentService`] reads from its own
/// cursor, so no context consumes another context's events.
/// The baked clothing textures of one character model, by part name.
pub type ModelTextureMap = HashMap<String, Arc<TextureData>>;

pub struct ContentHost {
    provider: ContentProvider,
    /// Provider events published so far, with their global sequence numbers.
    events: VecDeque<(u64, ContentEvent)>,
    /// The sequence number the next published event receives.
    next_event: u64,
    /// Weak handles to every per-context cursor installed over this host.
    cursors: Vec<Weak<RefCell<ContextContentService>>>,
    mesh_parts: HashMap<String, Arc<MeshData>>,
    special_meshes: HashMap<String, Arc<MeshData>>,
    mesh_collisions: HashMap<String, Arc<PartCollision>>,
    textures: HashMap<String, Arc<TextureData>>,
    material_textures: Option<Arc<MaterialTextures>>,
    model_textures: HashMap<Ref, (u64, Arc<ModelTextureMap>)>,
    official_materials: OfficialMaterialLoader,
    warnings: Vec<String>,
}

impl fmt::Debug for ContentHost {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ContentHost")
            .field("directory", &self.provider.store().content_dir())
            .field("statuses", &self.provider.request_queue_size())
            .finish_non_exhaustive()
    }
}

impl ContentHost {
    /// Opens a content directory described by `config`.
    pub fn new(config: &ContentConfig) -> Result<Self, ContentError> {
        Self::build(config, None, None)
    }

    /// Opens a host with an injected remote transport.
    ///
    /// This is the test and embedding seam: the production transport is
    /// [`UreqRemoteSource`], installed by [`ContentHost::new`].
    pub fn with_remote_source(
        config: &ContentConfig,
        source: Box<dyn RemoteSource>,
    ) -> Result<Self, ContentError> {
        Self::build(config, Some(source), None)
    }

    /// Opens a host with an injected remote transport and retry sleeper.
    pub fn with_remote_source_and_sleeper(
        config: &ContentConfig,
        source: Box<dyn RemoteSource>,
        sleeper: Box<dyn Sleeper>,
    ) -> Result<Self, ContentError> {
        Self::build(config, Some(source), Some(sleeper))
    }

    fn build(
        config: &ContentConfig,
        source: Option<Box<dyn RemoteSource>>,
        sleeper: Option<Box<dyn Sleeper>>,
    ) -> Result<Self, ContentError> {
        let store = config.open()?;
        let warnings = store
            .warnings()
            .iter()
            .map(|warning| warning.message().to_owned())
            .collect();
        let provider = match config.remote() {
            Some(remote) => {
                let cache =
                    DiskCache::open(remote.cache_dir(), remote.enabled()).map_err(|error| {
                        ContentError::Cache {
                            path: error.path().to_path_buf(),
                            reason: error.message().to_owned(),
                        }
                    })?;
                let source = source.unwrap_or_else(|| {
                    Box::new(UreqRemoteSource::with_auth(remote.auth().cloned()))
                });
                let mut manager = match sleeper {
                    Some(sleeper) => {
                        FetchManager::with_sleeper(source, cache, remote.policy().clone(), sleeper)
                    }
                    None => FetchManager::new(source, cache, remote.policy().clone()),
                };
                manager.set_network_enabled(remote.enabled());
                ContentProvider::with_remote(store, manager)
            }
            None => ContentProvider::new(store),
        };
        Ok(Self {
            provider,
            events: VecDeque::new(),
            next_event: 0,
            cursors: Vec::new(),
            mesh_parts: HashMap::new(),
            special_meshes: HashMap::new(),
            mesh_collisions: HashMap::new(),
            textures: HashMap::new(),
            material_textures: None,
            model_textures: HashMap::new(),
            official_materials: OfficialMaterialLoader::default(),
            warnings,
        })
    }

    /// An empty host with no content directory.
    pub fn empty(project_root: impl Into<PathBuf>) -> Self {
        let config = ContentConfig::empty(project_root);
        Self::new(&config).expect("an empty content directory cannot fail to open")
    }

    /// The provider over this host's store.
    pub fn provider(&mut self) -> &mut ContentProvider {
        &mut self.provider
    }

    /// The read-only content store.
    pub fn store(&self) -> &ContentStore {
        self.provider.store()
    }

    /// Non-fatal manifest warnings.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// The unpacked `ExtraContent` root, including `LuaPackages`.
    pub fn extra_content_root(&self) -> Option<PathBuf> {
        self.provider
            .store()
            .client_packages()
            .map(|packages| packages.extra_content_root())
    }

    /// Loads the core localization tables from the client package source.
    ///
    /// `Ok(None)` means there is no package source or the translations
    /// package is not cached and fetching is disabled.
    pub fn load_core_localizations(
        &self,
    ) -> Result<Option<Vec<rbx_services::localization::LocalizationTableData>>, String> {
        let Some(packages) = self.provider.store().client_packages() else {
            return Ok(None);
        };
        let csvs = match rbx_assets::load_core_translation_csvs(packages) {
            Ok(Some(csvs)) => csvs,
            Ok(None) => return Ok(None),
            // An offline cache without the deploy manifest is the normal
            // no-packages case, not a broken install.
            Err(rbx_assets::ClientPackageError::FetchDisabled(_)) => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        rbx_services::localization::core_tables_from_csv(&csvs.full, &csvs.trimmed)
            .map(Some)
            .map_err(|error| error.to_string())
    }

    /// Requests and primes the content references of a freshly loaded tree.
    ///
    /// Requests made here are queued before the first frame, so the first
    /// content phase makes them terminal, as section 9.1 requires.
    pub fn prime(&mut self, dom: &Dom) {
        if self.provider.store().content_dir().is_none() && !self.provider.has_remote() {
            return;
        }
        let root = dom.root();
        let mut stack = vec![root];
        while let Some(instance) = stack.pop() {
            let class = instance.class_name();
            self.prime_instance(&instance, class);
            for child in instance.children() {
                stack.push(child);
            }
        }
    }

    fn prime_instance(&mut self, instance: &Instance, class: &str) {
        match class {
            "ImageLabel" | "ImageButton" => {
                if let Some(asset) = effective_ref(instance, &["ImageContent", "Image"]) {
                    self.request(&asset, AssetKind::Image);
                }
            }
            "Decal" | "Texture" => {
                for properties in [
                    &["ColorMapContent", "TextureContent", "ColorMap", "Texture"][..],
                    &["NormalMapContent", "NormalMap"][..],
                    &["RoughnessMapContent", "RoughnessMap"][..],
                    &["MetalnessMapContent", "MetalnessMap"][..],
                    &["EmissiveMaskContent"][..],
                ] {
                    if let Some(asset) = effective_ref(instance, properties) {
                        self.request(&asset, AssetKind::Image);
                    }
                }
            }
            "MeshPart" => {
                if let Some(asset) = effective_ref(instance, &["MeshContent", "MeshId"]) {
                    self.request(&asset, AssetKind::Mesh);
                }
                if let Some(asset) = effective_ref(instance, &["TextureContent", "TextureID"]) {
                    self.request(&asset, AssetKind::Image);
                }
            }
            "SpecialMesh" => {
                // Only `FileMesh` reads the asset properties; every other
                // `MeshType` is a generated primitive.
                if enum_value(instance, "MeshType") == Some(5) {
                    if let Some(asset) = effective_ref(instance, &["MeshContent", "MeshId"]) {
                        self.request(&asset, AssetKind::Mesh);
                    }
                    if let Some(asset) = effective_ref(instance, &["TextureContent", "TextureId"]) {
                        self.request(&asset, AssetKind::Image);
                    }
                }
            }
            "Sound" => {
                if let Some(asset) = effective_ref(instance, &["AudioContent", "SoundId"]) {
                    self.request(&asset, AssetKind::Audio);
                }
            }
            // `AudioPlayer` requests follow its `AutoLoad` rule in the audio
            // host; `PreloadAsync` requests it explicitly.
            _ => {}
        }
    }

    fn request(&mut self, content: &str, kind: AssetKind) -> Option<String> {
        self.provider
            .request(content, kind)
            .key()
            .map(str::to_owned)
    }

    /// Takes one content phase from the provider and publishes its events.
    ///
    /// Every installed context cursor reads the published events from its own
    /// position; this method only appends, never drains for a specific reader.
    fn publish_events(&mut self) {
        self.publish_events_with(false);
    }

    /// Takes one content phase that must reach a terminal state.
    ///
    /// `PreloadAsync` and `InsertService:LoadAsset` callers are parked and
    /// resume in this phase, so a worker decode would make their readiness
    /// depend on thread scheduling. The blocking step keeps those calls
    /// deterministic; ordinary frames still use the worker.
    fn publish_events_blocking(&mut self) {
        self.publish_events_with(true);
    }

    fn publish_events_with(&mut self, blocking: bool) {
        let events = if blocking {
            self.provider.step()
        } else {
            self.provider.step_background()
        };
        for event in events {
            let event = match event {
                rbx_assets::ProviderEvent::StatusChanged { key, status } => {
                    ContentEvent::StatusChanged {
                        key,
                        status: map_status(status),
                    }
                }
                rbx_assets::ProviderEvent::AssetFetchFailed {
                    key,
                    reason,
                    detail,
                } => ContentEvent::Failed {
                    key,
                    detail: format!("{}: {detail}", reason.as_str()),
                },
            };
            self.events.push_back((self.next_event, event));
            self.next_event += 1;
        }
    }

    /// The sequence number the next published event receives.
    fn event_cursor(&self) -> u64 {
        self.next_event
    }

    /// The published events at or after `cursor`, in sequence order.
    fn events_since(&self, cursor: u64) -> Vec<ContentEvent> {
        self.events
            .iter()
            .filter(|(sequence, _)| *sequence >= cursor)
            .map(|(_, event)| event.clone())
            .collect()
    }

    /// Drops log entries every live context cursor has already consumed.
    ///
    /// `cursor` is the calling cursor's new position; it is passed explicitly
    /// because the caller is borrowed while the host is pruned. A cursor that
    /// has not advanced pins the entries it still has to observe.
    fn prune_events(&mut self, cursor: u64) {
        let mut minimum = cursor;
        self.cursors.retain(|weak| {
            let Some(service) = weak.upgrade() else {
                return false;
            };
            if let Ok(service) = service.try_borrow() {
                minimum = minimum.min(service.cursor);
            }
            true
        });
        while self
            .events
            .front()
            .is_some_and(|(sequence, _)| *sequence < minimum)
        {
            self.events.pop_front();
        }
    }

    /// Registers one context cursor for event-log pruning.
    fn register_cursor(&mut self, service: &Rc<RefCell<ContextContentService>>) {
        self.cursors.push(Rc::downgrade(service));
    }

    /// Requests a reference only when it has never been requested.
    ///
    /// Renderers and mixers use this path: a retained `Failure` is never
    /// retried automatically, while the first observation starts the request.
    fn request_untracked(&mut self, content: &str, kind: AssetKind) {
        if self.provider.status(content) == rbx_assets::AssetFetchStatus::None {
            self.provider.request(content, kind);
        }
    }

    /// Loads an image synchronously without joining the frame's request queue.
    ///
    /// The avatar clothing compositor needs the atlas in the same call that
    /// bakes the part textures; a queued request would only decode on a later
    /// frame and the bake would see an empty atlas.
    pub fn load_image_rgba_sync(&mut self, content: &str) -> Option<(u32, u32, Vec<u8>)> {
        let artifact = self
            .provider
            .load_untracked(content, AssetKind::Image)
            .ok()?;
        let image = artifact.as_image()?;
        Some((image.width(), image.height(), image.rgba().to_vec()))
    }

    /// Requests an image if needed, then returns its decoded pixels.
    pub fn ensure_image_rgba(&mut self, content: &str) -> Option<(u32, u32, Vec<u8>)> {
        self.request_untracked(content, AssetKind::Image);
        self.image_rgba(content)
    }

    /// Writes `ContentImageSize` for image labels whose image just loaded.
    ///
    /// The script-facing read is host-computed, but the GUI layout reads the
    /// stored property; keeping it in sync makes the drawn source rectangle
    /// match the decoded image without a special case in `rbx-gui`.
    pub fn sync_image_consumers(&mut self, dom: &Dom) {
        let mut stack = vec![dom.root()];
        while let Some(instance) = stack.pop() {
            let class = instance.class_name();
            if class == "ImageLabel" || class == "ImageButton" {
                let size = effective_ref(&instance, &["ImageContent", "Image"])
                    .and_then(|asset| ContentRef::parse(&asset).key().map(str::to_owned))
                    .and_then(|key| self.image_size(&key))
                    .map(|(width, height)| {
                        Variant::Vector2(Vector2::new(width as f32, height as f32))
                    })
                    .unwrap_or(Variant::Vector2(Vector2::ZERO));
                if instance.get_property("ContentImageSize") != Some(size.clone()) {
                    let _ = dom.without_event_observer(|| {
                        instance.load_property("ContentImageSize", size)
                    });
                }
            }
            for child in instance.children() {
                stack.push(child);
            }
        }
    }

    /// The decoded RGBA8 image of a successfully loaded key.
    pub fn image_rgba(&mut self, content: &str) -> Option<(u32, u32, Vec<u8>)> {
        let key = ContentRef::parse(content).key()?.to_owned();
        let image = self.image_artifact(&key)?;
        Some((image.width(), image.height(), image.rgba().to_vec()))
    }

    fn image_artifact(&mut self, key: &str) -> Option<Arc<rbx_assets::Image>> {
        if self.provider.key_status(key) != rbx_assets::AssetFetchStatus::Success {
            return None;
        }
        let artifact = self.provider.artifact_for_key(key, AssetKind::Image).ok()?;
        artifact.as_image().cloned().map(Arc::new)
    }

    /// The decoded dimensions of a successfully loaded image key.
    fn image_size(&mut self, key: &str) -> Option<(u32, u32)> {
        let artifact = self.provider.artifact_for_key(key, AssetKind::Image).ok()?;
        let image = artifact.as_image()?;
        Some((image.width(), image.height()))
    }

    /// The render texture of a successfully loaded image reference.
    pub fn texture(&mut self, content: &str) -> Option<Arc<TextureData>> {
        let key = ContentRef::parse(content).key()?.to_owned();
        if let Some(texture) = self.textures.get(&key) {
            return Some(Arc::clone(texture));
        }
        let image = self.image_artifact(&key)?;
        let texture = Arc::new(TextureData::new(
            image.width(),
            image.height(),
            image.rgba().to_vec(),
        )?);
        self.textures.insert(key, Arc::clone(&texture));
        Some(texture)
    }

    /// Requests a mesh if needed, then returns its part-local geometry.
    pub fn ensure_mesh_part(&mut self, content: &str, size: Vector3) -> Option<Arc<MeshData>> {
        self.request_untracked(content, AssetKind::Mesh);
        self.mesh_part(content, size)
    }

    /// Requests a mesh if needed, then returns its special-mesh geometry.
    pub fn ensure_special_mesh(&mut self, content: &str, scale: Vector3) -> Option<Arc<MeshData>> {
        self.provider.request(content, AssetKind::Mesh);
        self.special_mesh(content, scale)
    }

    /// The `CollisionFidelity` body of a mesh asset at `size`.
    ///
    /// The unit-box mesh is scaled and hulled by
    /// [`rbx_physics::PartCollision::from_unit_mesh`] according to
    /// `docs/spec/physics.md` 3.4.3. One body is cached per
    /// `(mesh key, size, fidelity)`. A missing or malformed mesh returns
    /// `None`, and the caller keeps the primitive box fallback.
    pub fn mesh_collision(
        &mut self,
        content: &str,
        size: Vector3,
        fidelity: CollisionFidelity,
    ) -> Option<Arc<PartCollision>> {
        self.request_untracked(content, AssetKind::Mesh);
        let key = ContentRef::parse(content).key()?.to_owned();
        let cache_key = mesh_collision_key(&key, size, fidelity);
        if let Some(collision) = self.mesh_collisions.get(&cache_key) {
            return Some(Arc::clone(collision));
        }
        let mesh = self.mesh_artifact(&key)?;
        let collision = Arc::new(PartCollision::from_unit_mesh(
            mesh.positions(),
            mesh.indices(),
            size,
            fidelity,
        )?);
        self.mesh_collisions
            .insert(cache_key, Arc::clone(&collision));
        Some(collision)
    }

    /// Loads and decodes a texture synchronously without creating a fetch
    /// status record, queue entry or event.
    ///
    /// This is the path for official client content and for `Sky`/material
    /// maps, whose appearance must be available on the first frame and which
    /// scripts cannot observe through `ContentProvider`.
    pub fn load_texture_untracked(&mut self, content: &str) -> Option<Arc<TextureData>> {
        let key = ContentRef::parse(content).key()?.to_owned();
        if let Some(texture) = self.textures.get(&key) {
            return Some(Arc::clone(texture));
        }
        let artifact = self
            .provider
            .load_untracked(content, AssetKind::Image)
            .ok()?;
        let image = artifact.as_image()?;
        let texture = Arc::new(TextureData::new(
            image.width(),
            image.height(),
            image.rgba().to_vec(),
        )?);
        self.textures.insert(key, Arc::clone(&texture));
        Some(texture)
    }

    /// A texture that resolves from the local store without touching the
    /// network. Official asset ids that are not cached are requested by the
    /// asynchronous loader instead.
    fn local_texture(&mut self, content: &str) -> Option<Arc<TextureData>> {
        let reference = ContentRef::parse(content);
        reference.key()?;
        self.provider
            .store()
            .resolve(&reference, AssetKind::Image)
            .ok()?;
        self.load_texture_untracked(content)
    }

    /// The material texture atlases.
    ///
    /// Every material starts with the deterministic generated tile. Official
    /// `rbxasset://` maps in the local content directory replace a tile
    /// immediately; the official texture-pack maps referenced by the pinned
    /// client are requested once through the content provider and applied as
    /// they arrive. No asset bytes are committed.
    pub fn material_textures(&mut self) -> Arc<MaterialTextures> {
        if self.material_textures.is_none() {
            self.start_material_textures();
        }
        self.refresh_official_materials();
        Arc::clone(
            self.material_textures
                .as_ref()
                .expect("material textures are built on first use"),
        )
    }

    fn start_material_textures(&mut self) {
        let mut textures = MaterialTextures::procedural();
        for material in Material::ALL {
            let Some(slug) = material.texture_slug() else {
                continue;
            };
            if material == Material::Plastic {
                // The plastic package stores surface stud patterns in a tall
                // sheet, not a tiling material map.
                continue;
            }
            let diffuse = self
                .load_texture_untracked(&format!("rbxasset://textures/{slug}/diffuse.dds"))
                .filter(|texture| texture.width == texture.height);
            let normal = self
                .load_texture_untracked(&format!("rbxasset://textures/{slug}/normal.dds"))
                .filter(|texture| texture.width == texture.height);
            let specular = self
                .load_texture_untracked(&format!("rbxasset://textures/{slug}/specular.dds"))
                .filter(|texture| texture.width == texture.height);
            if diffuse.is_some() || normal.is_some() || specular.is_some() {
                textures.set_tile(
                    material,
                    diffuse.as_deref(),
                    normal.as_deref(),
                    specular.as_deref(),
                    None,
                    None,
                );
            }
        }
        if let Some(normal) = self.load_texture_untracked("rbxasset://textures/water/normal_01.dds")
        {
            textures.set_tile(Material::Water, None, Some(&normal), None, None, None);
        }
        // Terrain detail maps. The reference's terrain manifests give each
        // material a top, side and bottom map; a content directory that ships
        // them under `textures/terrain/<material>_<axis>.dds` replaces the
        // projection for that axis, and every missing axis keeps the part
        // material's tile. See docs/spec/render.md section 2.15.
        for material in TERRAIN_MATERIALS {
            let Some(slug) = material.texture_slug() else {
                continue;
            };
            for axis in [TerrainAxis::Top, TerrainAxis::Side, TerrainAxis::Bottom] {
                let content = format!("rbxasset://textures/terrain/{slug}_{}.dds", axis.suffix());
                let Some(map) = self.load_texture_untracked(&content) else {
                    continue;
                };
                if map.width == map.height {
                    textures.set_terrain_tile(*material, axis, &map);
                }
            }
        }

        let mut pending = Vec::new();
        for entry in OFFICIAL_MATERIAL_MAPS {
            for (role, id) in [
                (0, entry.color),
                (1, entry.normal),
                (2, entry.roughness),
                (3, entry.metalness),
            ] {
                let Some(id) = id else {
                    continue;
                };
                let content = format!("rbxassetid://{id}");
                if let Some(texture) = self.local_texture(&content) {
                    set_material_role(&mut textures, entry.material, role, &texture);
                } else {
                    self.provider.request(&content, AssetKind::Image);
                    pending.push(PendingOfficialMap {
                        material: entry.material,
                        role,
                        content,
                    });
                }
            }
        }
        self.official_materials = OfficialMaterialLoader { pending };
        self.material_textures = Some(Arc::new(textures));
    }

    /// Applies official map roles that finished loading since the last frame.
    fn refresh_official_materials(&mut self) {
        if self.official_materials.pending.is_empty() {
            return;
        }
        let Some(textures) = self.material_textures.take() else {
            return;
        };
        let mut textures = match Arc::try_unwrap(textures) {
            Ok(textures) => textures,
            Err(shared) => (*shared).clone(),
        };
        let pending = std::mem::take(&mut self.official_materials.pending);
        let mut remaining = Vec::with_capacity(pending.len());
        for request in pending {
            match self.provider.status(&request.content) {
                rbx_assets::AssetFetchStatus::Success => {
                    if let Some(texture) = self.texture(&request.content) {
                        set_material_role(&mut textures, request.material, request.role, &texture);
                    }
                }
                rbx_assets::AssetFetchStatus::Failure | rbx_assets::AssetFetchStatus::TimedOut => {}
                _ => remaining.push(request),
            }
        }
        self.official_materials.pending = remaining;
        self.material_textures = Some(Arc::new(textures));
    }

    /// Requests an image if needed, then returns its render texture.
    pub fn ensure_texture(&mut self, content: &str) -> Option<Arc<TextureData>> {
        self.request_untracked(content, AssetKind::Image);
        self.texture(content)
    }

    /// The part-local geometry of a `MeshPart` mesh.
    pub fn mesh_part(&mut self, content: &str, size: Vector3) -> Option<Arc<MeshData>> {
        let key = ContentRef::parse(content).key()?.to_owned();
        let cache_key = mesh_cache_key(&key, size);
        if let Some(mesh) = self.mesh_parts.get(&cache_key) {
            return Some(Arc::clone(mesh));
        }
        let mesh = self.mesh_artifact(&key)?;
        let size = clamp_size(size);
        let positions: Vec<Vector3> = (0..mesh.vertex_count())
            .filter_map(|index| mesh.part_local_position(index, size))
            .collect();
        let normals = mesh.part_local_normals(size);
        let data = Arc::new(
            MeshData::new(
                positions,
                normals,
                mesh.uvs().to_vec(),
                mesh.indices().to_vec(),
            )
            .ok()?,
        );
        self.mesh_parts.insert(cache_key, Arc::clone(&data));
        Some(data)
    }

    /// The part-local geometry of a `FileMesh` `SpecialMesh`.
    pub fn special_mesh(&mut self, content: &str, scale: Vector3) -> Option<Arc<MeshData>> {
        let key = ContentRef::parse(content).key()?.to_owned();
        let cache_key = mesh_cache_key(&key, scale);
        if let Some(mesh) = self.special_meshes.get(&cache_key) {
            return Some(Arc::clone(mesh));
        }
        let mesh = self.mesh_artifact(&key)?;
        let scale = clamp_size(scale);
        let positions: Vec<Vector3> = (0..mesh.vertex_count())
            .filter_map(|index| mesh.special_local_position(index, scale))
            .collect();
        let normals: Vec<Vector3> = (0..mesh.vertex_count())
            .filter_map(|index| mesh.special_local_normal(index, scale))
            .collect();
        let data = Arc::new(
            MeshData::new(
                positions,
                normals,
                mesh.uvs().to_vec(),
                mesh.indices().to_vec(),
            )
            .ok()?,
        );
        self.special_meshes.insert(cache_key, Arc::clone(&data));
        Some(data)
    }

    fn mesh_artifact(&mut self, key: &str) -> Option<Arc<rbx_assets::Mesh>> {
        if self.provider.key_status(key) != rbx_assets::AssetFetchStatus::Success {
            return None;
        }
        let artifact = self.provider.artifact_for_key(key, AssetKind::Mesh).ok()?;
        artifact.as_mesh().cloned().map(Arc::new)
    }

    /// Loads an animation container without creating a status record.
    pub fn animation_container(&mut self, content: &str) -> Result<AssetContainer, LoadError> {
        let artifact = self
            .provider
            .load_untracked(content, AssetKind::Animation)?;
        artifact
            .as_container()
            .cloned()
            .ok_or_else(|| LoadError::new(LoadErrorKind::KindMismatch, "not a container"))
    }

    /// Parses a model container addressed by any content reference and
    /// imports its roots into `dom` detached.
    ///
    /// `rbxasset://` paths resolve through the client packages (fetching the
    /// package that contains the path when the fetch settings allow it), and
    /// `rbxassetid://` references go through the asset delivery pipeline.
    /// This is the seam the avatar loader uses for rig templates, body parts,
    /// accessories and clothing descriptors.
    pub fn load_model_reference(&mut self, content: &str, dom: &Dom) -> Result<Instance, String> {
        let artifact = self
            .provider
            .load_untracked(content, AssetKind::Model)
            .map_err(|error| error.to_string())?;
        let container = artifact
            .as_container()
            .ok_or_else(|| format!("{content} is not a model container"))?;
        let tree = container_tree(container)?;
        let wrapper = dom
            .new_instance("Model")
            .map_err(|error| error.to_string())?;
        wrapper
            .set_property("Name", Variant::String(format!("Asset{content}")))
            .map_err(|error| error.to_string())?;
        tree_to_dom(&tree, dom, Some(&wrapper));
        let children = wrapper.children();
        if children.len() == 1 && children[0].class_name() == "Model" {
            let model = children[0].clone();
            model.set_parent(None).map_err(|error| error.to_string())?;
            wrapper.destroy().map_err(|error| error.to_string())?;
            return Ok(model);
        }
        if children.len() == 1 {
            let model = children[0].clone();
            model.set_parent(None).map_err(|error| error.to_string())?;
            wrapper.destroy().map_err(|error| error.to_string())?;
            return Ok(model);
        }
        if children.is_empty() {
            let _ = wrapper.destroy();
            return Err(format!("{content} imported no instances"));
        }
        Ok(wrapper)
    }

    /// Requests a mesh by content reference and returns its decoded geometry.
    ///
    /// The avatar clothing compositor uses this for the `content-avatar`
    /// package's compositing meshes, which are `rbxasset://` files rather than
    /// `MeshPart` properties.
    pub fn ensure_raw_mesh(&mut self, content: &str) -> Option<Arc<rbx_assets::Mesh>> {
        let artifact = self
            .provider
            .load_untracked(content, AssetKind::Mesh)
            .ok()?;
        artifact.as_mesh().cloned().map(Arc::new)
    }

    /// The baked clothing textures of one character model.
    ///
    /// `signature` changes when the model's clothing or the group's body
    /// colours change, so a stale bake is discarded. The renderer's scene
    /// mapper reads the map for the model it is drawing; keying by the model
    /// referent keeps the server-side bake out of the client replica, whose
    /// instances are replicated copies.
    pub fn cached_model_textures(
        &mut self,
        model: Ref,
        signature: u64,
    ) -> Option<Arc<ModelTextureMap>> {
        let (stored, textures) = self.model_textures.get(&model)?;
        (*stored == signature).then(|| Arc::clone(textures))
    }

    /// Stores one model's baked clothing textures.
    pub fn store_model_textures(
        &mut self,
        model: Ref,
        signature: u64,
        textures: Arc<ModelTextureMap>,
    ) {
        self.model_textures.insert(model, (signature, textures));
    }

    /// Parses a model container and imports its roots into `dom` detached.
    pub fn load_model(&mut self, id: i64, dom: &Dom) -> Result<Instance, String> {
        let key = format!("rbxassetid://{id}");
        let artifact = self
            .provider
            .artifact_for_key(&key, AssetKind::Model)
            .map_err(|error| error.to_string())?;
        let container = artifact
            .as_container()
            .ok_or_else(|| format!("InsertService: asset {id} could not be loaded"))?;
        let name = self
            .provider
            .store()
            .manifest()
            .get(&key)
            .and_then(|entry| entry.name.clone());
        let tree = container_tree(container)?;
        let wrapper = dom
            .new_instance("Model")
            .map_err(|error| error.to_string())?;
        wrapper
            .set_property(
                "Name",
                Variant::String(name.unwrap_or_else(|| format!("Asset{id}"))),
            )
            .map_err(|error| error.to_string())?;
        tree_to_dom(&tree, dom, Some(&wrapper));
        rbx_script::normalize_loaded_font_aliases(
            &super::metadata::ReflectionMetadata::default(),
            &wrapper,
        );
        let children = wrapper.children();
        if children.len() == 1 && children[0].class_name() == "Model" {
            let model = children[0].clone();
            model.set_parent(None).map_err(|error| error.to_string())?;
            return Ok(model);
        }
        if children.is_empty() {
            return Err(format!("InsertService: asset {id} could not be loaded"));
        }
        wrapper
            .set_parent(None)
            .map_err(|error| error.to_string())?;
        Ok(wrapper)
    }

    /// Requests audio if needed, then returns its decoded samples.
    pub fn ensure_sound(&mut self, content: &str) -> Option<SoundAsset> {
        self.request_untracked(content, AssetKind::Audio);
        self.sound_asset(content)
    }

    /// The decoded audio of a successfully loaded sound reference.
    pub fn sound_asset(&mut self, content: &str) -> Option<SoundAsset> {
        let key = ContentRef::parse(content).key()?.to_owned();
        if self.provider.key_status(&key) != rbx_assets::AssetFetchStatus::Success {
            return None;
        }
        let artifact = self
            .provider
            .artifact_for_key(&key, AssetKind::Audio)
            .ok()?;
        let clip = artifact.as_audio()?;
        SoundAsset::new(
            clip.sample_rate(),
            clip.channels() as usize,
            clip.samples().to_vec(),
        )
    }

    fn status_of(&mut self, content: &str) -> ContentStatus {
        map_status(self.provider.status(content))
    }

    fn canonical(&mut self, content: &str) -> Option<String> {
        ContentRef::parse(content).key().map(str::to_owned)
    }
}

/// One context's view of a shared [`ContentHost`].
///
/// Each context owns a cursor into the host's published provider events, so a
/// session server and its clients all observe every status transition exactly
/// once instead of racing for one drained event batch.
pub struct ContextContentService {
    host: SharedContentHost,
    cursor: u64,
    ready_keys: Vec<String>,
}

impl ContextContentService {
    /// Installs a context cursor over `host`.
    ///
    /// The cursor starts at the host's current end, so a context created
    /// after earlier phases observes only later transitions.
    pub fn install(host: &SharedContentHost) -> Rc<RefCell<Self>> {
        let cursor = host.borrow().event_cursor();
        let service = Rc::new(RefCell::new(Self {
            host: Rc::clone(host),
            cursor,
            ready_keys: Vec::new(),
        }));
        host.borrow_mut().register_cursor(&service);
        service
    }

    /// Takes the canonical keys that became `Success` for this context's
    /// events since the previous call.
    pub fn take_ready_keys(&mut self) -> Vec<String> {
        std::mem::take(&mut self.ready_keys)
    }
}

impl fmt::Debug for ContextContentService {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ContextContentService")
            .field("cursor", &self.cursor)
            .finish_non_exhaustive()
    }
}

impl ContextContentService {
    /// Publishes this context's events and records the keys it now sees.
    fn finish_step(&mut self, blocking: bool) -> Vec<ContentEvent> {
        let mut host = self.host.borrow_mut();
        if blocking {
            host.publish_events_blocking();
        } else {
            host.publish_events();
        }
        let events = host.events_since(self.cursor);
        self.cursor = host.event_cursor();
        for event in &events {
            if let ContentEvent::StatusChanged {
                key,
                status: ContentStatus::Success,
            } = event
            {
                self.ready_keys.push(key.clone());
            }
        }
        host.prune_events(self.cursor);
        events
    }
}

impl ContentService for ContextContentService {
    fn request(&mut self, content: &str, kind: ContentKind) -> Option<String> {
        self.host.borrow_mut().request(content, asset_kind(kind))
    }

    fn status(&mut self, content: &str) -> ContentStatus {
        self.host.borrow_mut().status_of(content)
    }

    fn canonical_key(&mut self, content: &str) -> Option<String> {
        self.host.borrow_mut().canonical(content)
    }

    fn key_status(&mut self, key: &str) -> ContentStatus {
        map_status(self.host.borrow_mut().provider.key_status(key))
    }

    fn request_queue_size(&self) -> usize {
        self.host.borrow().provider.request_queue_size()
    }

    fn step(&mut self) -> Vec<ContentEvent> {
        self.finish_step(false)
    }

    fn step_blocking(&mut self) -> Vec<ContentEvent> {
        self.finish_step(true)
    }

    fn failure(&mut self, key: &str) -> Option<String> {
        self.host
            .borrow_mut()
            .provider
            .failure(key)
            .map(ToString::to_string)
    }

    fn image_size(&mut self, key: &str) -> Option<(u32, u32)> {
        self.host.borrow_mut().image_size(key)
    }

    fn load_model(&mut self, id: i64, dom: &Dom) -> Result<Instance, String> {
        self.host.borrow_mut().load_model(id, dom)
    }
}

/// Creates a [`SoundAssetResolver`] over a shared content host.
pub fn sound_resolver(host: &SharedContentHost) -> Rc<dyn SoundAssetResolver> {
    Rc::new(HostSoundResolver {
        host: Rc::clone(host),
    })
}

/// A [`SoundAssetResolver`] over a shared content host.
struct HostSoundResolver {
    host: Rc<std::cell::RefCell<ContentHost>>,
}

impl fmt::Debug for HostSoundResolver {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("HostSoundResolver").finish()
    }
}

impl SoundAssetResolver for HostSoundResolver {
    fn resolve(&self, asset: &str) -> Option<SoundAsset> {
        self.host.borrow_mut().ensure_sound(asset)
    }
}

impl SoundAssetProbe for HostSoundResolver {
    fn loaded(&self, asset: &str) -> Option<SoundAsset> {
        self.host.borrow_mut().sound_asset(asset)
    }
}

/// Creates a status-only probe for audio that has already decoded.
///
/// The probe never starts a request: a detached `Sound` or `AudioPlayer`
/// named by `PreloadAsync` uses it to observe an already-`Success` key
/// without loading content the instance did not ask for.
pub fn sound_probe(host: &SharedContentHost) -> Rc<dyn SoundAssetProbe> {
    Rc::new(HostSoundResolver {
        host: Rc::clone(host),
    })
}

fn asset_kind(kind: ContentKind) -> AssetKind {
    match kind {
        ContentKind::Image => AssetKind::Image,
        ContentKind::Mesh => AssetKind::Mesh,
        ContentKind::Audio => AssetKind::Audio,
        ContentKind::Animation => AssetKind::Animation,
        ContentKind::Model => AssetKind::Model,
    }
}

fn map_status(status: rbx_assets::AssetFetchStatus) -> ContentStatus {
    match status {
        rbx_assets::AssetFetchStatus::Success => ContentStatus::Success,
        rbx_assets::AssetFetchStatus::Failure => ContentStatus::Failure,
        rbx_assets::AssetFetchStatus::None => ContentStatus::None,
        rbx_assets::AssetFetchStatus::Loading => ContentStatus::Loading,
        rbx_assets::AssetFetchStatus::TimedOut => ContentStatus::TimedOut,
    }
}

fn effective_ref(instance: &Instance, properties: &[&str]) -> Option<String> {
    for property in properties {
        let Some(value) = instance.get_property(property) else {
            continue;
        };
        match value {
            Variant::Content(Content::None) => continue,
            Variant::Content(Content::Object(_)) => return None,
            Variant::Content(Content::Uri(uri)) if uri.is_empty() => continue,
            Variant::Content(Content::Uri(uri)) => return Some(uri),
            Variant::ContentId(content) if content.0.is_empty() => continue,
            Variant::ContentId(content) => return Some(content.0),
            Variant::String(text) if text.is_empty() => continue,
            Variant::String(text) => return Some(text),
            _ => continue,
        }
    }
    None
}

fn enum_value(instance: &Instance, property: &str) -> Option<u32> {
    match instance.get_property(property)? {
        Variant::Enum(value) => Some(value.0),
        Variant::Int32(value) => u32::try_from(value).ok(),
        _ => None,
    }
}

fn clamp_size(size: Vector3) -> Vector3 {
    Vector3::new(size.x.max(0.001), size.y.max(0.001), size.z.max(0.001))
}

fn mesh_cache_key(key: &str, scale: Vector3) -> String {
    format!(
        "{key}|{:08x}|{:08x}|{:08x}",
        scale.x.to_bits(),
        scale.y.to_bits(),
        scale.z.to_bits()
    )
}

fn mesh_collision_key(key: &str, size: Vector3, fidelity: CollisionFidelity) -> String {
    format!(
        "{key}|{:08x}|{:08x}|{:08x}|{}",
        size.x.to_bits(),
        size.y.to_bits(),
        size.z.to_bits(),
        fidelity.enum_value()
    )
}

/// Parses an animation or model container into a serialized tree.
pub(crate) fn container_tree(container: &AssetContainer) -> Result<Tree, String> {
    let bytes = container.bytes();
    match PlaceFormat::sniff(bytes) {
        Some(PlaceFormat::Binary) => {
            rbx_formats::binary::read(bytes).map_err(|error| error.to_string())
        }
        Some(PlaceFormat::Xml) => XmlReader::new()
            .with_property_types(&ReflectionMetadata::default())
            .read(bytes)
            .map_err(|error| error.to_string()),
        None => Err("the model bytes are not a Roblox container".to_owned()),
    }
}

/// A parsed asset byte payload with the read hint a decoder needs.
///
/// Kept private: the typed higher-level accessors above are the engine-facing
/// surface. It exists so tests can inspect the provider's verified bytes.
#[allow(dead_code)]
pub(crate) fn verified_bytes(bytes: AssetBytes) -> (Vec<u8>, [u8; 32]) {
    (bytes.bytes, bytes.digest)
}

impl From<ManifestError> for ContentError {
    fn from(error: ManifestError) -> Self {
        ContentError::Manifest {
            path: PathBuf::from("manifest.json"),
            reason: error.message().to_owned(),
        }
    }
}

/// A shared content host: the session shares one status map and cache.
pub type SharedContentHost = Rc<std::cell::RefCell<ContentHost>>;

/// Opens a host from a config and wraps it for sharing.
pub fn open_shared(config: &ContentConfig) -> Result<SharedContentHost, ContentError> {
    Ok(Rc::new(std::cell::RefCell::new(ContentHost::new(config)?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_missing_directory_is_typed() {
        let config =
            ContentConfig::resolve(Path::new("missing-place.rbxlx"), Some("no-such-dir".into()));
        assert!(matches!(config, Err(ContentError::Missing(_))));
        let message = config.unwrap_err().to_string();
        assert!(message.starts_with("content directory "));
        assert!(message.ends_with(" does not exist"));
    }

    #[test]
    fn redirects_are_limited_to_https_rbxcdn_hosts() {
        let accepted = [
            "https://sc2.rbxcdn.com/abc?__token__=x",
            "https://rbxcdn.com/abc",
            "https://SC5.RBXCDN.COM/abc",
        ];
        for target in accepted {
            assert_eq!(redirect_target(target).expect("accepted"), target);
        }
        let refused = [
            "http://sc2.rbxcdn.com/abc",
            "https://evil.invalid/abc",
            "https://rbxcdn.com.evil.invalid/abc",
            "https://user@sc2.rbxcdn.com/abc",
            "//sc2.rbxcdn.com/abc",
            "https://assetdelivery.roblox.com/abc",
        ];
        for target in refused {
            let error = redirect_target(target).expect_err("refused");
            assert_eq!(error.kind(), RemoteErrorKind::RedirectRefused, "{target}");
        }
    }

    #[test]
    fn thumbnail_urls_name_the_public_families() {
        let request = |kind: ThumbnailType| {
            thumbnail_api_url(&ThumbnailRequest::new(kind, 42, 150, 150)).expect("supported")
        };
        assert_eq!(
            request(ThumbnailType::AvatarHeadShot),
            "https://thumbnails.roblox.com/v1/users/avatar-headshot?userIds=42&size=150x150&format=Png&isCircular=false"
        );
        assert_eq!(
            request(ThumbnailType::Avatar),
            "https://thumbnails.roblox.com/v1/users/avatar?userIds=42&size=150x150&format=Png&isCircular=false"
        );
        assert_eq!(
            request(ThumbnailType::AvatarBust),
            "https://thumbnails.roblox.com/v1/users/avatar-bust?userIds=42&size=150x150&format=Png&isCircular=false"
        );
        assert_eq!(
            request(ThumbnailType::Asset),
            "https://thumbnails.roblox.com/v1/assets?assetIds=42&size=150x150&format=Png"
        );
        assert!(
            thumbnail_api_url(&ThumbnailRequest::new(
                ThumbnailType::FontFamily,
                42,
                150,
                150
            ))
            .is_err(),
            "an unsupported family is a typed refusal"
        );
    }

    #[test]
    fn an_absent_default_directory_is_an_empty_store() {
        let directory = std::env::temp_dir().join(format!(
            "rustblox-content-config-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&directory).expect("temp dir");
        let place = directory.join("place.rbxlx");
        std::fs::write(&place, b"<roblox version=\"4\"></roblox>").expect("place");
        let config = ContentConfig::resolve(&place, None).expect("config");
        assert!(config.directory().is_none());
        assert!(config.note().is_none());
        let _ = std::fs::remove_dir_all(&directory);
    }
}
