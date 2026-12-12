//! Avatar appearance loading, rig assembly and `HumanoidDescription` application.
//!
//! The engine builds real Roblox avatars from the public avatar API and asset
//! delivery service when those are reachable, and falls back to the built-in
//! primitive rig otherwise. See `docs/spec/humanoid-character.md` section 3.9
//! and 3.15.
//!
//! - [`AvatarHost`] fetches `avatar.roblox.com` documents through an injectable
//!   [`AvatarApi`], caches them on disk under the asset-cache root, and serves
//!   `HumanoidDescription` field sets and `GetCharacterAppearanceInfoAsync`
//!   dictionaries.
//! - The rig models are read from the official `content-avatar` package at
//!   runtime (`rbxasset://avatar/characterR15.rbxm` and `character.rbxm`), never
//!   from this repository. [`native_r15_rig`] and [`native_r6_rig`] build the
//!   same topology from primitives when the package is unavailable.
//! - Body meshes, faces, clothing and accessories are ordinary content
//!   references (`rbxassetid://…`) resolved by `rbx-assets`, so the existing
//!   fetch manager, cache and renderer handle the bytes.
//! - 2D clothing is composited into per-body-part textures by the private
//!   `avatar_clothing` helper.
//!
//! Layered clothing is out of scope: layered records are stored and returned
//! by `HumanoidDescription` but not rendered.

use std::collections::HashMap;
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rbx_assets::DEFAULT_USER_AGENT;
use rbx_dom::{Dom, Instance};
use rbx_math::{BrickColor, CFrame, Color3, Vector3};
use rbx_script::{CharacterError, DescriptionFields};
use rbx_variant::{EnumValue, Variant};

use super::assets::SharedContentHost;
use super::auth::FetchAuth;
use super::character;

/// The avatar API origin for the pinned client's public avatar service.
pub const AVATAR_API_BASE: &str = "https://avatar.roblox.com";

/// How long a fetched avatar document stays fresh.
pub const AVATAR_TTL: Duration = Duration::from_secs(24 * 60 * 60);

/// The `rbxasset://` path of the R15 rig template in `content-avatar.zip`.
pub const R15_RIG_PATH: &str = "avatar/characterR15.rbxm";

/// The `rbxasset://` path of the R6 rig template.
pub const R6_RIG_PATH: &str = "avatar/character.rbxm";

/// The `rbxasset://` path of the classic face texture.
pub const DEFAULT_FACE_PATH: &str = "textures/face.png";

/// The content-avatar package name.
pub const AVATAR_PACKAGE: &str = "content-avatar.zip";

/// Materials and enum values used by the rig builders.
const SMOOTH_PLASTIC: u32 = 272;

/// The avatar fetch configuration resolved from the CLI.
#[derive(Debug, Clone)]
pub struct AvatarConfig {
    /// Whether network requests may be made at all.
    pub enabled: bool,
    /// The asset cache root (the same one `rbx-assets` uses).
    pub cache_dir: PathBuf,
    /// The authenticated session used for Roblox-host requests.
    pub auth: Option<FetchAuth>,
}

impl AvatarConfig {
    /// Builds a config.
    pub fn new(enabled: bool, cache_dir: impl Into<PathBuf>) -> Self {
        Self {
            enabled,
            cache_dir: cache_dir.into(),
            auth: None,
        }
    }

    /// Attaches the run's authenticated session, when one was supplied.
    pub fn with_auth(mut self, auth: Option<FetchAuth>) -> Self {
        self.auth = auth;
        self
    }

    /// The avatar API cache directory inside the asset cache root.
    pub fn api_cache_dir(&self) -> PathBuf {
        self.cache_dir.join("avatar-api")
    }
}

/// One raw avatar API response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiResponse {
    /// The HTTP status.
    pub status: u16,
    /// The response body.
    pub bytes: Vec<u8>,
}

/// The injectable avatar API transport.
///
/// The production implementation is [`UreqAvatarApi`]; tests install a fake so
/// no test touches the network.
pub trait AvatarApi: fmt::Debug {
    /// Fetches one absolute URL.
    fn get(&self, url: &str) -> Result<ApiResponse, String>;
}

/// The production avatar API transport.
#[derive(Debug)]
pub struct UreqAvatarApi {
    agent: ureq::Agent,
    auth: Option<FetchAuth>,
}

impl Default for UreqAvatarApi {
    fn default() -> Self {
        Self::new()
    }
}

impl UreqAvatarApi {
    /// Builds the production transport.
    pub fn new() -> Self {
        Self::with_auth(None)
    }

    /// Builds the production transport with an authenticated session.
    pub fn with_auth(auth: Option<FetchAuth>) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(20))
            .redirects(3)
            .build();
        Self { agent, auth }
    }
}

impl AvatarApi for UreqAvatarApi {
    fn get(&self, url: &str) -> Result<ApiResponse, String> {
        let mut call = self
            .agent
            .get(url)
            .set("User-Agent", DEFAULT_USER_AGENT)
            .set("Accept", "application/json");
        if let Some(cookie) = crate::engine::auth::request_cookie(url, self.auth.as_ref()) {
            call = call.set("Cookie", &cookie);
        }
        match call.call() {
            Ok(response) => {
                let status = response.status();
                let mut bytes = Vec::new();
                response
                    .into_reader()
                    .take(4 * 1024 * 1024)
                    .read_to_end(&mut bytes)
                    .map_err(|error| error.to_string())?;
                Ok(ApiResponse { status, bytes })
            }
            Err(ureq::Error::Status(status, _)) => Ok(ApiResponse {
                status,
                bytes: Vec::new(),
            }),
            Err(ureq::Error::Transport(error)) => Err(error.to_string()),
        }
    }
}

/// A cached avatar document with its fetch time.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct CachedAvatar {
    fetched_at: u64,
    #[serde(default)]
    v2: Option<serde_json::Value>,
    #[serde(default)]
    v1: Option<serde_json::Value>,
}

/// The wall clock used for cache freshness.
fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

/// One equipped asset from the avatar document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvatarAsset {
    /// The asset ID.
    pub id: i64,
    /// The `AssetType` numeric value.
    pub asset_type: u32,
    /// The asset name.
    pub name: String,
}

/// A parsed `avatar.roblox.com` avatar document.
#[derive(Debug, Clone, PartialEq)]
pub struct AvatarAppearance {
    /// The user the appearance belongs to.
    pub user_id: i64,
    /// `HumanoidRigType`: 0 R6, 1 R15.
    pub rig_type: u32,
    /// `[bodyType, head, height, proportion, depth, width]`.
    pub scales: [f32; 6],
    /// Body colours in `HumanoidDescription` order.
    pub colors: [Color3; 6],
    /// The BrickColor of each region, when the v1 document was available.
    pub brick_colors: [Option<BrickColor>; 6],
    /// Equipped assets.
    pub assets: Vec<AvatarAsset>,
    /// Whether the default shirt is applied.
    pub default_shirt: bool,
    /// Whether the default pants are applied.
    pub default_pants: bool,
    /// Equipped emotes `(name, asset_id, slot)`.
    pub emotes: Vec<(String, i64, i64)>,
}

/// The mapped humanoid description fields and info dictionary.
impl AvatarAppearance {
    /// Converts the appearance into `HumanoidDescription` fields.
    pub fn description(&self) -> DescriptionFields {
        let mut fields = DescriptionFields {
            scales: self.scales,
            colors: self.colors,
            ..DescriptionFields::default()
        };
        let mut accessories: [Vec<String>; 8] = std::array::from_fn(|_| Vec::new());
        for asset in &self.assets {
            match asset.asset_type {
                17 | 79 => fields.body_parts[0] = asset.id,
                27 => fields.body_parts[1] = asset.id,
                29 => fields.body_parts[2] = asset.id,
                28 => fields.body_parts[3] = asset.id,
                30 => fields.body_parts[4] = asset.id,
                31 => fields.body_parts[5] = asset.id,
                18 => fields.face = asset.id,
                11 => fields.clothing[0] = asset.id,
                12 => fields.clothing[1] = asset.id,
                2 => fields.clothing[2] = asset.id,
                41 => accessories[0].push(asset.id.to_string()),
                8 => accessories[1].push(asset.id.to_string()),
                46 => accessories[2].push(asset.id.to_string()),
                45 => accessories[3].push(asset.id.to_string()),
                47 => accessories[4].push(asset.id.to_string()),
                43 => accessories[5].push(asset.id.to_string()),
                44 => accessories[6].push(asset.id.to_string()),
                42 | 58 | 76 | 77 => accessories[7].push(asset.id.to_string()),
                57 => accessories[1].push(asset.id.to_string()),
                55 => fields.animations[0] = asset.id,
                53 => fields.animations[1] = asset.id,
                52 => fields.animations[2] = asset.id,
                50 => fields.animations[3] = asset.id,
                48 => fields.animations[4] = asset.id,
                51 => fields.animations[5] = asset.id,
                54 => fields.animations[6] = asset.id,
                78 => fields.animations[7] = asset.id,
                _ => {}
            }
        }
        for (index, list) in accessories.into_iter().enumerate() {
            if !list.is_empty() {
                fields.accessories[index] = list.join(",");
            }
        }
        if !self.emotes.is_empty() {
            let mut entries: Vec<(String, Vec<i64>)> = Vec::new();
            for (name, id, _) in &self.emotes {
                match entries.iter_mut().find(|(key, _)| key == name) {
                    Some((_, ids)) => ids.push(*id),
                    None => entries.push((name.clone(), vec![*id])),
                }
            }
            fields.emotes = entries
                .iter()
                .map(|(name, ids)| {
                    format!(
                        "{name}\t{}",
                        ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            fields.equipped_emotes = self
                .emotes
                .iter()
                .map(|(name, _, slot)| format!("{slot}\t{name}"))
                .collect::<Vec<_>>()
                .join("\n");
        }
        fields
    }

    /// The documented `GetCharacterAppearanceInfoAsync` dictionary.
    pub fn info(&self) -> rbx_script::AvatarInfoValue {
        use rbx_script::AvatarInfoValue as Value;
        let mut assets = Vec::new();
        for asset in &self.assets {
            assets.push(Value::Table(vec![
                ("id".to_owned(), Value::Int(asset.id)),
                (
                    "assetType".to_owned(),
                    Value::Table(vec![
                        (
                            "name".to_owned(),
                            Value::String(asset_type_name(asset.asset_type)),
                        ),
                        ("id".to_owned(), Value::Int(i64::from(asset.asset_type))),
                    ]),
                ),
                ("name".to_owned(), Value::String(asset.name.clone())),
            ]));
        }
        let color_names = [
            "headColor3",
            "torsoColor3",
            "leftArmColor3",
            "rightArmColor3",
            "leftLegColor3",
            "rightLegColor3",
        ];
        let color3s = color_names
            .iter()
            .zip(self.colors.iter())
            .map(|(name, color)| {
                (
                    (*name).to_owned(),
                    Value::String(format!(
                        "{:02X}{:02X}{:02X}",
                        (color.r * 255.0).round().clamp(0.0, 255.0) as u8,
                        (color.g * 255.0).round().clamp(0.0, 255.0) as u8,
                        (color.b * 255.0).round().clamp(0.0, 255.0) as u8
                    )),
                )
            })
            .collect::<Vec<_>>();
        let brick_names = [
            "headColorId",
            "torsoColorId",
            "leftArmColorId",
            "rightArmColorId",
            "leftLegColorId",
            "rightLegColorId",
        ];
        let colors = brick_names
            .iter()
            .zip(self.brick_colors.iter())
            .filter_map(|(name, color)| {
                color.map(|color| ((*name).to_owned(), Value::Int(i64::from(color.number))))
            })
            .collect::<Vec<_>>();
        let scale_keys = ["bodyType", "head", "height", "proportion", "depth", "width"];
        let scales = scale_keys
            .iter()
            .zip(self.scales.iter())
            .map(|(name, value)| ((*name).to_owned(), Value::Float(f64::from(*value))))
            .collect::<Vec<_>>();
        let mut entries = vec![
            (
                "playerAvatarType".to_owned(),
                Value::String(if self.rig_type == 1 { "R15" } else { "R6" }.to_owned()),
            ),
            (
                "defaultShirtApplied".to_owned(),
                Value::Bool(self.default_shirt),
            ),
            (
                "defaultPantsApplied".to_owned(),
                Value::Bool(self.default_pants),
            ),
            ("scales".to_owned(), Value::Table(scales)),
            ("bodyColors".to_owned(), Value::Table(colors)),
            ("bodyColor3s".to_owned(), Value::Table(color3s)),
            ("assets".to_owned(), Value::Array(assets)),
        ];
        let emotes = self
            .emotes
            .iter()
            .map(|(name, id, slot)| {
                Value::Table(vec![
                    ("name".to_owned(), Value::String(name.clone())),
                    ("assetId".to_owned(), Value::Int(*id)),
                    ("position".to_owned(), Value::Int(*slot)),
                ])
            })
            .collect::<Vec<_>>();
        entries.push(("emotes".to_owned(), Value::Array(emotes)));
        Value::Table(entries)
    }
}

/// The `AssetType` name for an asset type value.
pub fn asset_type_name(value: u32) -> String {
    let name = match value {
        1 => "Image",
        2 => "TShirt",
        3 => "Audio",
        4 => "Mesh",
        5 => "Lua",
        8 => "Hat",
        9 => "Place",
        10 => "Model",
        11 => "Shirt",
        12 => "Pants",
        13 => "Decal",
        17 => "Head",
        18 => "Face",
        19 => "Gear",
        21 => "Badge",
        24 => "Animation",
        27 => "Torso",
        28 => "RightArm",
        29 => "LeftArm",
        30 => "LeftLeg",
        31 => "RightLeg",
        32 => "Package",
        34 => "GamePass",
        40 => "MeshPart",
        41 => "HairAccessory",
        42 => "FaceAccessory",
        43 => "NeckAccessory",
        44 => "ShoulderAccessory",
        45 => "FrontAccessory",
        46 => "BackAccessory",
        47 => "WaistAccessory",
        48 => "ClimbAnimation",
        49 => "DeathAnimation",
        50 => "FallAnimation",
        51 => "IdleAnimation",
        52 => "JumpAnimation",
        53 => "RunAnimation",
        54 => "SwimAnimation",
        55 => "WalkAnimation",
        56 => "PoseAnimation",
        57 => "EarAccessory",
        58 => "EyeAccessory",
        61 => "EmoteAnimation",
        64 => "TShirtAccessory",
        65 => "ShirtAccessory",
        66 => "PantsAccessory",
        73 => "FontFamily",
        76 => "EyebrowAccessory",
        77 => "EyelashAccessory",
        78 => "MoodAnimation",
        79 => "DynamicHead",
        _ => return format!("AssetType{value}"),
    };
    name.to_owned()
}

/// The category of an avatar fetch or parse failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AvatarErrorKind {
    /// The HTTP transport failed.
    Transport,
    /// The avatar API required authentication (HTTP 401).
    Unauthorized,
    /// The avatar API refused the request (HTTP 403).
    Forbidden,
    /// The document could not be parsed.
    Parse,
    /// No cached avatar exists and fetching is disabled or unavailable.
    Unavailable,
    /// Any other failure.
    Other,
}

/// A failure fetching or parsing an avatar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvatarError {
    kind: AvatarErrorKind,
    message: String,
}

impl AvatarError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            kind: AvatarErrorKind::Other,
            message: message.into(),
        }
    }

    fn with_kind(kind: AvatarErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    /// The failure category. `401` and `403` are distinct typed failures and
    /// are never retried.
    pub fn kind(&self) -> AvatarErrorKind {
        self.kind
    }

    /// The human-readable reason.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for AvatarError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for AvatarError {}

/// The avatar fetch host.
///
/// One host is shared by the server character system and the script-facing
/// `Players` methods of one engine. It owns the transport, the on-disk cache
/// and the in-memory appearance map.
pub struct AvatarHost {
    api: Rc<dyn AvatarApi>,
    config: AvatarConfig,
    content: Option<SharedContentHost>,
    identity: Option<i64>,
    appearances: HashMap<i64, Arc<AvatarAppearance>>,
    errors: HashMap<i64, String>,
}

impl fmt::Debug for AvatarHost {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AvatarHost")
            .field("enabled", &self.config.enabled)
            .field("cache", &self.config.api_cache_dir())
            .field("identity", &self.identity)
            .finish_non_exhaustive()
    }
}

impl AvatarHost {
    /// Builds a host with the production transport.
    pub fn new(config: AvatarConfig) -> Self {
        let api = Rc::new(UreqAvatarApi::with_auth(config.auth.clone()));
        Self::with_api(config, api)
    }

    /// Builds a host with an injected transport.
    pub fn with_api(config: AvatarConfig, api: Rc<dyn AvatarApi>) -> Self {
        Self {
            api,
            config,
            content: None,
            identity: None,
            appearances: HashMap::new(),
            errors: HashMap::new(),
        }
    }

    /// Installs the content backend used for rigs, meshes and clothing.
    pub fn set_content(&mut self, content: SharedContentHost) {
        self.content = Some(content);
    }

    /// The content backend, when one is installed.
    pub fn content(&self) -> Option<&SharedContentHost> {
        self.content.as_ref()
    }

    /// Seeds the in-memory appearance map.
    ///
    /// Embedding hosts and tests use this to present a known avatar without a
    /// request or a cache file.
    pub fn seed_appearance(&mut self, appearance: AvatarAppearance) {
        self.appearances
            .insert(appearance.user_id, Arc::new(appearance));
    }

    /// Nominates the user whose avatar a spawning player receives.
    pub fn set_identity(&mut self, user_id: Option<i64>) {
        self.identity = user_id;
    }

    /// The nominated identity.
    pub fn identity(&self) -> Option<i64> {
        self.identity
    }

    /// Whether requests may be made.
    pub fn enabled(&self) -> bool {
        self.config.enabled
    }

    /// The cache directory.
    pub fn cache_dir(&self) -> PathBuf {
        self.config.api_cache_dir()
    }

    /// The avatar of `user_id`, fetching and caching it when allowed.
    ///
    /// A cached document is served even when fetching is disabled as long as
    /// it is present; the TTL only decides whether a fresh request is made.
    pub fn appearance(&mut self, user_id: i64) -> Result<Arc<AvatarAppearance>, AvatarError> {
        if let Some(appearance) = self.appearances.get(&user_id) {
            return Ok(Arc::clone(appearance));
        }
        if let Some(message) = self.errors.get(&user_id) {
            return Err(AvatarError::new(message.clone()));
        }
        let result = self.load_appearance(user_id);
        match &result {
            Ok(appearance) => {
                self.appearances.insert(user_id, Arc::clone(appearance));
            }
            Err(error) => {
                self.errors.insert(user_id, error.message.clone());
            }
        }
        result
    }

    /// The appearance of a joining player, when the player is the nominated
    /// identity; any other local player keeps the default character.
    pub fn appearance_for_player(&mut self, user_id: i64) -> Option<Arc<AvatarAppearance>> {
        let identity = self.identity?;
        if user_id != identity || user_id <= 0 {
            return None;
        }
        self.appearance(user_id).ok()
    }

    /// The appearance assigned to a joining player, when one is nominated.
    ///
    /// A user id other than the installed identity is a local stand-in and
    /// keeps the default character; this keeps offline sessions from fetching
    /// unrelated public users.
    pub fn description_for_player(&mut self, user_id: i64) -> Option<DescriptionFields> {
        let identity = self.identity?;
        if user_id != identity {
            return None;
        }
        self.appearance(user_id)
            .ok()
            .map(|appearance| appearance.description())
    }

    fn load_appearance(&mut self, user_id: i64) -> Result<Arc<AvatarAppearance>, AvatarError> {
        let path = self.cache_path(user_id);
        let now = now_unix();
        let mut cached = read_cached(&path);
        let fresh = cached
            .as_ref()
            .is_some_and(|cached| now.saturating_sub(cached.fetched_at) < AVATAR_TTL.as_secs());
        if !fresh && self.config.enabled {
            let v2 = self
                .api
                .get(&format!(
                    "{AVATAR_API_BASE}/v2/avatar/users/{user_id}/avatar"
                ))
                .map_err(|error| {
                    AvatarError::with_kind(
                        AvatarErrorKind::Transport,
                        format!("avatar API transport: {error}"),
                    )
                })?;
            if v2.status == 200 {
                let document: serde_json::Value =
                    serde_json::from_slice(&v2.bytes).map_err(|error| {
                        AvatarError::with_kind(
                            AvatarErrorKind::Parse,
                            format!("avatar v2 document: {error}"),
                        )
                    })?;
                let v1 = self
                    .api
                    .get(&format!("{AVATAR_API_BASE}/v1/users/{user_id}/avatar"))
                    .ok()
                    .filter(|response| response.status == 200)
                    .and_then(|response| serde_json::from_slice(&response.bytes).ok());
                cached = Some(CachedAvatar {
                    fetched_at: now,
                    v2: Some(document),
                    v1,
                });
                if let Some(cached) = &cached {
                    let _ = write_cached(&path, cached);
                }
            } else if v2.status == 401 || v2.status == 403 {
                let kind = if v2.status == 401 {
                    AvatarErrorKind::Unauthorized
                } else {
                    AvatarErrorKind::Forbidden
                };
                return Err(AvatarError::with_kind(
                    kind,
                    format!("avatar API refused user {user_id} ({})", v2.status),
                ));
            }
        }
        let Some(cached) = cached else {
            return Err(AvatarError::with_kind(
                AvatarErrorKind::Unavailable,
                format!(
                    "no cached avatar for user {user_id} and fetching is {}",
                    if self.config.enabled {
                        "unavailable"
                    } else {
                        "off"
                    }
                ),
            ));
        };
        let document = cached
            .v2
            .ok_or_else(|| AvatarError::new(format!("avatar document for {user_id} is empty")))?;
        parse_appearance(user_id, &document, cached.v1.as_ref())
    }

    fn cache_path(&self, user_id: i64) -> PathBuf {
        self.config
            .api_cache_dir()
            .join("v1")
            .join("users")
            .join(format!("{user_id}.json"))
    }
}

/// Reads one cached avatar document, ignoring a damaged file.
fn read_cached(path: &Path) -> Option<CachedAvatar> {
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Writes one cached avatar document atomically.
fn write_cached(path: &Path, cached: &CachedAvatar) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = serde_json::to_vec(cached).map_err(std::io::Error::other)?;
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, bytes)?;
    std::fs::rename(&temporary, path)?;
    Ok(())
}

/// Parses the avatar documents into an appearance.
pub fn parse_appearance(
    user_id: i64,
    document: &serde_json::Value,
    v1: Option<&serde_json::Value>,
) -> Result<Arc<AvatarAppearance>, AvatarError> {
    let scales = document
        .get("scales")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| AvatarError::new("avatar document has no scales"))?;
    let scale = |name: &str, fallback: f32| {
        scales
            .get(name)
            .and_then(serde_json::Value::as_f64)
            .map(|value| value as f32)
            .unwrap_or(fallback)
    };
    let rig_type = match document
        .get("playerAvatarType")
        .and_then(serde_json::Value::as_str)
    {
        Some("R15") => 1,
        Some("R6") => 0,
        _ => return Err(AvatarError::new("avatar document has no playerAvatarType")),
    };
    let color3s = document
        .get("bodyColor3s")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| AvatarError::new("avatar document has no bodyColor3s"))?;
    let color_names = [
        "headColor3",
        "torsoColor3",
        "leftArmColor3",
        "rightArmColor3",
        "leftLegColor3",
        "rightLegColor3",
    ];
    let mut colors = [Color3::new(0.0, 0.0, 0.0); 6];
    let mut brick_colors = [None; 6];
    for (index, name) in color_names.iter().enumerate() {
        if let Some(text) = color3s.get(*name).and_then(serde_json::Value::as_str) {
            colors[index] = parse_hex_color(text);
        }
    }
    if let Some(v1) = v1
        && let Some(body_colors) = v1.get("bodyColors").and_then(serde_json::Value::as_object)
    {
        let brick_names = [
            "headColorId",
            "torsoColorId",
            "leftArmColorId",
            "rightArmColorId",
            "leftLegColorId",
            "rightLegColorId",
        ];
        for (index, name) in brick_names.iter().enumerate() {
            if let Some(value) = body_colors.get(*name).and_then(serde_json::Value::as_i64)
                && let Ok(number) = u16::try_from(value)
            {
                brick_colors[index] = Some(BrickColor::from_number(number));
            }
        }
    }
    let mut assets = Vec::new();
    if let Some(list) = document.get("assets").and_then(serde_json::Value::as_array) {
        for entry in list {
            let Some(id) = entry.get("id").and_then(serde_json::Value::as_i64) else {
                continue;
            };
            let asset_type = entry
                .get("assetType")
                .and_then(|value| value.get("id"))
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0) as u32;
            let name = entry
                .get("name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned();
            assets.push(AvatarAsset {
                id,
                asset_type,
                name,
            });
        }
    }
    let mut emotes = Vec::new();
    if let Some(list) = document.get("emotes").and_then(serde_json::Value::as_array) {
        for entry in list {
            let Some(id) = entry.get("assetId").and_then(serde_json::Value::as_i64) else {
                continue;
            };
            let name = entry
                .get("name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let slot = entry
                .get("position")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(0);
            emotes.push((name, id, slot));
        }
    }
    Ok(Arc::new(AvatarAppearance {
        user_id,
        rig_type,
        scales: [
            scale("bodyType", 0.0),
            scale("head", 1.0),
            scale("height", 1.0),
            scale("proportion", 0.0),
            scale("depth", 1.0),
            scale("width", 1.0),
        ],
        colors,
        brick_colors,
        assets,
        default_shirt: document
            .get("defaultShirtApplied")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        default_pants: document
            .get("defaultPantsApplied")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        emotes,
    }))
}

/// Parses a six-digit RGB hex string.
fn parse_hex_color(text: &str) -> Color3 {
    let text = text.trim();
    if text.len() != 6 {
        return Color3::new(0.0, 0.0, 0.0);
    }
    let digit = |start: usize| u8::from_str_radix(&text[start..start + 2], 16).unwrap_or(0);
    Color3::from_rgb(
        f32::from(digit(0)),
        f32::from(digit(2)),
        f32::from(digit(4)),
    )
}

/// The `rbxassetid://` form of a legacy or modern asset reference.
///
/// `http://www.roblox.com/asset/?id=N`, `https://assetdelivery.roblox.com/v1/asset/?id=N`
/// and `rbxassetid://N` all resolve to the same content key. `None` means the
/// reference is not an asset id rustblox can request.
pub fn asset_reference(text: &str) -> Option<String> {
    let text = text.trim();
    if let Some(rest) = text.strip_prefix("rbxassetid://") {
        let id = rest.split(['?', '&', '/']).next().unwrap_or_default();
        return id
            .bytes()
            .all(|byte| byte.is_ascii_digit())
            .then(|| format!("rbxassetid://{id}"));
    }
    let lower = text.to_ascii_lowercase();
    if lower.contains("assetdelivery.roblox.com") || lower.contains("roblox.com/asset") {
        for marker in ["?id=", "&id=", "/asset/"] {
            if let Some(position) = lower.find(marker) {
                let digits: String = text[position + marker.len()..]
                    .chars()
                    .take_while(char::is_ascii_digit)
                    .collect();
                if !digits.is_empty() {
                    return Some(format!("rbxassetid://{digits}"));
                }
            }
        }
    }
    None
}

/// Rewrites every legacy asset reference below `instance` to `rbxassetid://`.
///
/// The conversion happens before the renderer or physics reads the part so a
/// fetched rig, accessory or clothing model uses the ordinary content
/// pipeline instead of an unsupported `http` reference.
pub fn rewrite_asset_references(instance: &Instance) {
    let mut stack = vec![instance.clone()];
    while let Some(current) = stack.pop() {
        for (name, value) in current.properties() {
            if let Variant::String(text) = &value
                && let Some(reference) = asset_reference(text)
                && reference != *text
            {
                let _ = current.load_property(&name, Variant::String(reference));
            } else if let Variant::ContentId(content) = &value
                && let Some(reference) = asset_reference(&content.0)
                && reference != content.0
            {
                let _ = current
                    .load_property(&name, Variant::ContentId(rbx_variant::ContentId(reference)));
            } else if let Variant::Content(rbx_variant::Content::Uri(uri)) = &value
                && let Some(reference) = asset_reference(uri)
                && reference != *uri
            {
                let _ = current.load_property(
                    &name,
                    Variant::Content(rbx_variant::Content::Uri(reference)),
                );
            }
        }
        for child in current.children() {
            stack.push(child);
        }
    }
}

// -- Native rigs ------------------------------------------------------------

/// One native rig part.
struct RigPart {
    name: &'static str,
    size: Vector3,
    offset: Vector3,
}

/// The standard R15 body, derived from the pinned `content-avatar` rig.
///
/// The numbers are the rest pose of the standard rig, rounded to four
/// decimals: a thin lower torso, the chest, the head and three segments per
/// limb, with the root at the character origin.
const R15_PARTS: [RigPart; 15] = [
    RigPart {
        name: "HumanoidRootPart",
        size: Vector3::new(2.0, 2.0, 1.0),
        offset: Vector3::new(0.0, 0.0, 0.0),
    },
    RigPart {
        name: "LowerTorso",
        size: Vector3::new(2.0, 0.4, 1.0),
        offset: Vector3::new(0.0, -0.15, 0.0),
    },
    RigPart {
        name: "UpperTorso",
        size: Vector3::new(2.0, 1.6, 1.0),
        offset: Vector3::new(0.0, 0.85, 0.0),
    },
    RigPart {
        name: "Head",
        size: Vector3::new(2.0, 1.0, 1.0),
        offset: Vector3::new(0.0, 2.15, 0.0),
    },
    RigPart {
        name: "LeftUpperArm",
        size: Vector3::new(1.0, 1.1687, 1.0),
        offset: Vector3::new(-1.5, 1.0187, 0.0),
    },
    RigPart {
        name: "LeftLowerArm",
        size: Vector3::new(1.0, 1.0519, 1.0),
        offset: Vector3::new(-1.5, 0.4259, 0.0),
    },
    RigPart {
        name: "LeftHand",
        size: Vector3::new(1.0, 0.3, 1.0),
        offset: Vector3::new(-1.5, -0.2, 0.0),
    },
    RigPart {
        name: "RightUpperArm",
        size: Vector3::new(1.0, 1.1687, 1.0),
        offset: Vector3::new(1.5, 1.0187, 0.0),
    },
    RigPart {
        name: "RightLowerArm",
        size: Vector3::new(1.0, 1.0519, 1.0),
        offset: Vector3::new(1.5, 0.4259, 0.0),
    },
    RigPart {
        name: "RightHand",
        size: Vector3::new(1.0, 0.3, 1.0),
        offset: Vector3::new(1.5, -0.2, 0.0),
    },
    RigPart {
        name: "LeftUpperLeg",
        size: Vector3::new(1.0, 1.2166, 1.0),
        offset: Vector3::new(-0.5, -0.7708, 0.0),
    },
    RigPart {
        name: "LeftLowerLeg",
        size: Vector3::new(1.0, 1.1931, 1.0),
        offset: Vector3::new(-0.5, -1.5509, 0.0),
    },
    RigPart {
        name: "LeftFoot",
        size: Vector3::new(1.0, 0.3, 1.0),
        offset: Vector3::new(-0.5, -2.2, 0.0),
    },
    RigPart {
        name: "RightUpperLeg",
        size: Vector3::new(1.0, 1.2166, 1.0),
        offset: Vector3::new(0.5, -0.7708, 0.0),
    },
    RigPart {
        name: "RightLowerLeg",
        size: Vector3::new(1.0, 1.1931, 1.0),
        offset: Vector3::new(0.5, -1.5509, 0.0),
    },
];

// The remaining two parts (RightFoot, and the root's height) are added by
// `native_r15_rig` so the table stays readable.
const R15_RIGHT_FOOT: RigPart = RigPart {
    name: "RightFoot",
    size: Vector3::new(1.0, 0.3, 1.0),
    offset: Vector3::new(0.5, -2.2, 0.0),
};

/// The standard R15 rig attachments, in the pinned rig's rest pose.
///
/// Each entry is `(part, attachment, local position)`. The `*RigAttachment`
/// names are the joint sockets `build_rig_from_attachments` pairs; the other
/// names are the accessory sockets hats, hair and clothing use.
const R15_ATTACHMENTS: [(&str, &str, Vector3); 49] = [
    (
        "HumanoidRootPart",
        "RootRigAttachment",
        Vector3::new(0.0, -0.35, 0.0),
    ),
    (
        "HumanoidRootPart",
        "RootAttachment",
        Vector3::new(0.0, 0.0, 0.0),
    ),
    (
        "LowerTorso",
        "RootRigAttachment",
        Vector3::new(0.0, -0.2, 0.0),
    ),
    (
        "LowerTorso",
        "WaistRigAttachment",
        Vector3::new(0.0, 0.2, 0.0),
    ),
    (
        "LowerTorso",
        "LeftHipRigAttachment",
        Vector3::new(-0.5, -0.2, 0.0),
    ),
    (
        "LowerTorso",
        "RightHipRigAttachment",
        Vector3::new(0.5, -0.2, 0.0),
    ),
    (
        "LowerTorso",
        "WaistCenterAttachment",
        Vector3::new(0.0, -0.2, 0.0),
    ),
    (
        "LowerTorso",
        "WaistFrontAttachment",
        Vector3::new(0.0, -0.2, -0.5),
    ),
    (
        "LowerTorso",
        "WaistBackAttachment",
        Vector3::new(0.0, -0.2, 0.5),
    ),
    (
        "UpperTorso",
        "WaistRigAttachment",
        Vector3::new(0.0, -0.8, 0.0),
    ),
    (
        "UpperTorso",
        "NeckRigAttachment",
        Vector3::new(0.0, 0.8, 0.0),
    ),
    (
        "UpperTorso",
        "LeftShoulderRigAttachment",
        Vector3::new(-1.0, 0.563, 0.0),
    ),
    (
        "UpperTorso",
        "RightShoulderRigAttachment",
        Vector3::new(1.0, 0.563, 0.0),
    ),
    (
        "UpperTorso",
        "BodyFrontAttachment",
        Vector3::new(0.0, -0.2, -0.5),
    ),
    (
        "UpperTorso",
        "BodyBackAttachment",
        Vector3::new(0.0, -0.2, 0.5),
    ),
    (
        "UpperTorso",
        "LeftCollarAttachment",
        Vector3::new(-1.0, 0.8, 0.0),
    ),
    (
        "UpperTorso",
        "RightCollarAttachment",
        Vector3::new(1.0, 0.8, 0.0),
    ),
    ("UpperTorso", "NeckAttachment", Vector3::new(0.0, 0.8, 0.0)),
    ("Head", "NeckRigAttachment", Vector3::new(0.0, -0.5, 0.0)),
    ("Head", "FaceCenterAttachment", Vector3::new(0.0, 0.0, 0.0)),
    ("Head", "FaceFrontAttachment", Vector3::new(0.0, 0.0, -0.6)),
    ("Head", "HairAttachment", Vector3::new(0.0, 0.6, 0.0)),
    ("Head", "HatAttachment", Vector3::new(0.0, 0.6, 0.0)),
    (
        "LeftUpperArm",
        "LeftShoulderRigAttachment",
        Vector3::new(0.5, 0.3943, 0.0),
    ),
    (
        "LeftUpperArm",
        "LeftElbowRigAttachment",
        Vector3::new(0.0, -0.3341, 0.0),
    ),
    (
        "LeftUpperArm",
        "LeftShoulderAttachment",
        Vector3::new(0.0, 0.5843, 0.0),
    ),
    (
        "LeftLowerArm",
        "LeftElbowRigAttachment",
        Vector3::new(0.0, 0.2587, 0.0),
    ),
    (
        "LeftLowerArm",
        "LeftWristRigAttachment",
        Vector3::new(0.0, -0.5009, 0.0),
    ),
    (
        "LeftHand",
        "LeftWristRigAttachment",
        Vector3::new(0.0, 0.125, 0.0),
    ),
    (
        "LeftHand",
        "LeftGripAttachment",
        Vector3::new(0.0, -0.15, 0.0),
    ),
    (
        "RightUpperArm",
        "RightShoulderRigAttachment",
        Vector3::new(-0.5, 0.3943, 0.0),
    ),
    (
        "RightUpperArm",
        "RightElbowRigAttachment",
        Vector3::new(0.0, -0.3341, 0.0),
    ),
    (
        "RightUpperArm",
        "RightShoulderAttachment",
        Vector3::new(0.0, 0.5843, 0.0),
    ),
    (
        "RightLowerArm",
        "RightElbowRigAttachment",
        Vector3::new(0.0, 0.2587, 0.0),
    ),
    (
        "RightLowerArm",
        "RightWristRigAttachment",
        Vector3::new(0.0, -0.5009, 0.0),
    ),
    (
        "RightHand",
        "RightWristRigAttachment",
        Vector3::new(0.0, 0.125, 0.0),
    ),
    (
        "RightHand",
        "RightGripAttachment",
        Vector3::new(0.0, -0.15, 0.0),
    ),
    (
        "LeftUpperLeg",
        "LeftHipRigAttachment",
        Vector3::new(0.0, 0.4208, 0.0),
    ),
    (
        "LeftUpperLeg",
        "LeftKneeRigAttachment",
        Vector3::new(0.0, -0.4011, 0.0),
    ),
    (
        "LeftLowerLeg",
        "LeftKneeRigAttachment",
        Vector3::new(0.0, 0.379, 0.0),
    ),
    (
        "LeftLowerLeg",
        "LeftAnkleRigAttachment",
        Vector3::new(0.0, -0.5472, 0.0),
    ),
    (
        "LeftFoot",
        "LeftAnkleRigAttachment",
        Vector3::new(0.0, 0.1019, 0.0),
    ),
    (
        "LeftFoot",
        "LeftFootAttachment",
        Vector3::new(0.0, -0.15, 0.0),
    ),
    (
        "RightUpperLeg",
        "RightHipRigAttachment",
        Vector3::new(0.0, 0.4208, 0.0),
    ),
    (
        "RightUpperLeg",
        "RightKneeRigAttachment",
        Vector3::new(0.0, -0.4011, 0.0),
    ),
    (
        "RightLowerLeg",
        "RightKneeRigAttachment",
        Vector3::new(0.0, 0.379, 0.0),
    ),
    (
        "RightLowerLeg",
        "RightAnkleRigAttachment",
        Vector3::new(0.0, -0.5472, 0.0),
    ),
    (
        "RightFoot",
        "RightAnkleRigAttachment",
        Vector3::new(0.0, 0.1019, 0.0),
    ),
    (
        "RightFoot",
        "RightFootAttachment",
        Vector3::new(0.0, -0.15, 0.0),
    ),
];

/// The five R15 scale axes and the six scale NumberValues.
///
/// `docs/spec/humanoid-character.md` 3.9.3: the body factors multiply the
/// three axes of every body part except the head, which the head factor
/// scales uniformly. Body type and proportion are stored but do not change
/// geometry.
pub const SCALE_VALUE_NAMES: [&str; 6] = [
    "BodyTypeScale",
    "BodyDepthScale",
    "BodyHeightScale",
    "BodyProportionScale",
    "BodyWidthScale",
    "HeadScale",
];

/// The native R6 parts in the classic rest pose.
const R6_PARTS: [(&str, Vector3, Vector3); 7] = [
    (
        "HumanoidRootPart",
        Vector3::new(2.0, 2.0, 1.0),
        Vector3::new(0.0, 0.0, 0.0),
    ),
    (
        "Torso",
        Vector3::new(2.0, 2.0, 1.0),
        Vector3::new(0.0, 0.0, 0.0),
    ),
    (
        "Head",
        Vector3::new(2.0, 1.0, 1.0),
        Vector3::new(0.0, 1.5, 0.0),
    ),
    (
        "Left Arm",
        Vector3::new(1.0, 2.0, 1.0),
        Vector3::new(-1.5, 0.0, 0.0),
    ),
    (
        "Right Arm",
        Vector3::new(1.0, 2.0, 1.0),
        Vector3::new(1.5, 0.0, 0.0),
    ),
    (
        "Left Leg",
        Vector3::new(1.0, 2.0, 1.0),
        Vector3::new(-0.5, -2.0, 0.0),
    ),
    (
        "Right Leg",
        Vector3::new(1.0, 2.0, 1.0),
        Vector3::new(0.5, -2.0, 0.0),
    ),
];

/// The classic R6 accessory sockets.
const R6_ATTACHMENTS: [(&str, &str, Vector3); 14] = [
    ("Head", "HatAttachment", Vector3::new(0.0, 0.6, 0.0)),
    ("Head", "HairAttachment", Vector3::new(0.0, 0.6, 0.0)),
    ("Head", "FaceFrontAttachment", Vector3::new(0.0, 0.0, -0.6)),
    ("Head", "FaceCenterAttachment", Vector3::new(0.0, 0.0, 0.0)),
    ("Torso", "NeckAttachment", Vector3::new(0.0, 1.0, 0.0)),
    ("Torso", "BodyFrontAttachment", Vector3::new(0.0, 0.0, -0.5)),
    ("Torso", "BodyBackAttachment", Vector3::new(0.0, 0.0, 0.5)),
    (
        "Torso",
        "LeftCollarAttachment",
        Vector3::new(-1.0, 1.0, 0.0),
    ),
    (
        "Torso",
        "RightCollarAttachment",
        Vector3::new(1.0, 1.0, 0.0),
    ),
    (
        "Torso",
        "WaistFrontAttachment",
        Vector3::new(0.0, -1.0, -0.5),
    ),
    (
        "Torso",
        "WaistCenterAttachment",
        Vector3::new(0.0, -1.0, 0.0),
    ),
    ("Torso", "WaistBackAttachment", Vector3::new(0.0, -1.0, 0.5)),
    (
        "Left Arm",
        "LeftShoulderAttachment",
        Vector3::new(0.0, 1.0, 0.0),
    ),
    (
        "Right Arm",
        "RightShoulderAttachment",
        Vector3::new(0.0, 1.0, 0.0),
    ),
];

/// Creates one instance through the loader's constructor path.
pub(crate) fn create(dom: &Dom, class: &str) -> Result<Instance, CharacterError> {
    dom.create_for_load(class).map_err(character::reject)
}

/// Writes one property on an engine-built instance.
pub(crate) fn set(
    instance: &Instance,
    property: &str,
    value: Variant,
) -> Result<(), CharacterError> {
    instance
        .load_property(property, value)
        .map_err(character::reject)
}

/// The `BasePart` descendants of a model with a name.
pub(crate) fn find_part(model: &Instance, name: &str) -> Option<Instance> {
    model
        .descendants()
        .into_iter()
        .find(|descendant| descendant.name() == name && descendant.is_a("BasePart"))
}

/// Builds one rig part.
///
/// R15 body parts are `MeshPart`s so a public body package can replace their
/// geometry; the root and head stay `Part`s, matching the official rig.
fn rig_part(
    dom: &Dom,
    class: &str,
    name: &str,
    size: Vector3,
    position: Vector3,
) -> Result<Instance, CharacterError> {
    let part = create(dom, class)?;
    set(&part, "Name", Variant::String(name.to_owned()))?;
    set(&part, "Size", Variant::Vector3(size))?;
    set(
        &part,
        "CFrame",
        Variant::CFrame(CFrame::from_position(position)),
    )?;
    set(&part, "Anchored", Variant::Bool(false))?;
    set(&part, "CanCollide", Variant::Bool(true))?;
    set(&part, "CanQuery", Variant::Bool(true))?;
    set(&part, "CanTouch", Variant::Bool(true))?;
    set(&part, "Transparency", Variant::Float32(0.0))?;
    set(&part, "Material", Variant::Enum(EnumValue(SMOOTH_PLASTIC)))?;
    Ok(part)
}

/// Adds an attachment with its recorded original position.
fn add_attachment(
    dom: &Dom,
    part: &Instance,
    name: &str,
    position: Vector3,
) -> Result<Instance, CharacterError> {
    let attachment = create(dom, "Attachment")?;
    set(&attachment, "Name", Variant::String(name.to_owned()))?;
    set(
        &attachment,
        "CFrame",
        Variant::CFrame(CFrame::from_position(position)),
    )?;
    attachment
        .set_parent(Some(part))
        .map_err(character::reject)?;
    let original = create(dom, "Vector3Value")?;
    set(
        &original,
        "Name",
        Variant::String("OriginalPosition".to_owned()),
    )?;
    set(&original, "Value", Variant::Vector3(position))?;
    original
        .set_parent(Some(&attachment))
        .map_err(character::reject)?;
    Ok(attachment)
}

/// Records a part's original size under its first attachment.
fn record_original_size(dom: &Dom, part: &Instance, size: Vector3) -> Result<(), CharacterError> {
    let Some(first) = part
        .children()
        .into_iter()
        .find(|child| child.class_name() == "Attachment")
    else {
        return Ok(());
    };
    if first.find_first_child("OriginalSize", false).is_some() {
        return Ok(());
    }
    let original = create(dom, "Vector3Value")?;
    set(
        &original,
        "Name",
        Variant::String("OriginalSize".to_owned()),
    )?;
    set(&original, "Value", Variant::Vector3(size))?;
    original
        .set_parent(Some(&first))
        .map_err(character::reject)?;
    Ok(())
}

/// Builds a `Motor6D` with translated `C0`/`C1`.
fn motor6d(
    dom: &Dom,
    name: &str,
    part0: &Instance,
    part1: &Instance,
    c0: Vector3,
    c1: Vector3,
) -> Result<Instance, CharacterError> {
    let joint = create(dom, "Motor6D")?;
    set(&joint, "Name", Variant::String(name.to_owned()))?;
    set(&joint, "Part0", Variant::Ref(Some(part0.referent())))?;
    set(&joint, "Part1", Variant::Ref(Some(part1.referent())))?;
    set(&joint, "C0", Variant::CFrame(CFrame::from_position(c0)))?;
    set(&joint, "C1", Variant::CFrame(CFrame::from_position(c1)))?;
    Ok(joint)
}

/// The `Humanoid` of a character model, creating one when absent.
fn ensure_humanoid(dom: &Dom, model: &Instance, rig_type: u32) -> Result<Instance, CharacterError> {
    let humanoid = match character::find_humanoid(model) {
        Some(humanoid) => humanoid,
        None => {
            let humanoid = create(dom, "Humanoid")?;
            set(&humanoid, "Name", Variant::String("Humanoid".to_owned()))?;
            set(&humanoid, "RigType", Variant::Enum(EnumValue(rig_type)))?;
            humanoid
                .set_parent(Some(model))
                .map_err(character::reject)?;
            humanoid
        }
    };
    if humanoid.find_first_child_of_class("Animator").is_none() {
        let animator = create(dom, "Animator")?;
        set(&animator, "Name", Variant::String("Animator".to_owned()))?;
        animator
            .set_parent(Some(&humanoid))
            .map_err(character::reject)?;
    }
    Ok(humanoid)
}

/// Builds the native R15 rig at its rest pose (root at the origin).
pub fn native_r15_rig(dom: &Dom, name: &str) -> Result<Instance, CharacterError> {
    let model = create(dom, "Model")?;
    set(&model, "Name", Variant::String(name.to_owned()))?;
    for part in R15_PARTS.iter().chain(std::iter::once(&R15_RIGHT_FOOT)) {
        let class = if matches!(part.name, "HumanoidRootPart" | "Head") {
            "Part"
        } else {
            "MeshPart"
        };
        let instance = rig_part(dom, class, part.name, part.size, part.offset)?;
        if part.name == "HumanoidRootPart" {
            set(&instance, "Transparency", Variant::Float32(1.0))?;
            set(&instance, "CanCollide", Variant::Bool(false))?;
        }
        instance
            .set_parent(Some(&model))
            .map_err(character::reject)?;
    }
    for (part_name, attachment_name, position) in R15_ATTACHMENTS {
        let Some(part) = find_part(&model, part_name) else {
            continue;
        };
        add_attachment(dom, &part, attachment_name, position)?;
    }
    for part_name in R15_PARTS
        .iter()
        .map(|part| part.name)
        .chain(std::iter::once(R15_RIGHT_FOOT.name))
    {
        let Some(part) = find_part(&model, part_name) else {
            continue;
        };
        let size = match part.get_property("Size") {
            Some(Variant::Vector3(size)) => size,
            _ => Vector3::ONE,
        };
        record_original_size(dom, &part, size)?;
    }
    build_rig_from_attachments(dom, &model)?;
    let humanoid = ensure_humanoid(dom, &model, 1)?;
    set(&humanoid, "HipHeight", Variant::Float32(1.35))?;
    let head = add_head_mesh(dom, &model)?;
    finish_model(&model, &head)?;
    Ok(model)
}

/// The classic R6 joints and their socket offsets on each part.
///
/// `(joint, part1, c1 on part1)`. The `RootJoint` is handled separately
/// because it hangs off the root part rather than the torso.
const R6_JOINT_OFFSETS: [(&str, &str, Vector3); 5] = [
    ("Neck", "Head", Vector3::new(0.0, -0.5, 0.0)),
    ("Left Shoulder", "Left Arm", Vector3::new(0.5, 1.0, 0.0)),
    ("Right Shoulder", "Right Arm", Vector3::new(-0.5, 1.0, 0.0)),
    ("Left Hip", "Left Leg", Vector3::new(0.0, 1.0, 0.0)),
    ("Right Hip", "Right Leg", Vector3::new(0.0, 1.0, 0.0)),
];

/// Creates the six classic R6 joints from the rig's rest pose.
///
/// `C0` is derived from the parts' current relative frames and the classic
/// socket offset, so the same code serves the primitive rig and the official
/// template (which is authored with every part rotated 180 degrees).
pub fn build_r6_joints(dom: &Dom, model: &Instance) -> Result<(), CharacterError> {
    if model
        .descendants()
        .into_iter()
        .any(|descendant| descendant.class_name() == "Motor6D" && descendant.name() == "RootJoint")
    {
        return Ok(());
    }
    let part = |name: &str| find_part(model, name);
    let (Some(root), Some(torso)) = (part("HumanoidRootPart"), part("Torso")) else {
        return Err(CharacterError::Rejected(
            "the R6 rig is missing a core part".to_owned(),
        ));
    };
    let frame = |part: &Instance| match part.get_property("CFrame") {
        Some(Variant::CFrame(cframe)) => cframe,
        _ => CFrame::IDENTITY,
    };
    let relative = frame(&root).inverse() * frame(&torso);
    let joint = motor6d(
        dom,
        "RootJoint",
        &root,
        &torso,
        Vector3::ZERO,
        Vector3::ZERO,
    )?;
    set(&joint, "C0", Variant::CFrame(relative))?;
    joint.set_parent(Some(&root)).map_err(character::reject)?;
    let torso_frame = frame(&torso);
    for (name, part1_name, c1) in R6_JOINT_OFFSETS {
        let Some(part1) = part(part1_name) else {
            continue;
        };
        let relative = torso_frame.inverse() * frame(&part1);
        let joint = motor6d(dom, name, &torso, &part1, Vector3::ZERO, Vector3::ZERO)?;
        set(
            &joint,
            "C0",
            Variant::CFrame(relative * CFrame::from_position(c1)),
        )?;
        set(&joint, "C1", Variant::CFrame(CFrame::from_position(c1)))?;
        joint.set_parent(Some(&torso)).map_err(character::reject)?;
    }
    Ok(())
}

/// Builds the native R6 rig in the classic rest pose (root at the origin).
pub fn native_r6_rig(dom: &Dom, name: &str) -> Result<Instance, CharacterError> {
    let model = create(dom, "Model")?;
    set(&model, "Name", Variant::String(name.to_owned()))?;
    for (part_name, size, offset) in R6_PARTS {
        let instance = rig_part(dom, "Part", part_name, size, offset)?;
        if part_name == "HumanoidRootPart" {
            set(&instance, "Transparency", Variant::Float32(1.0))?;
            set(&instance, "CanCollide", Variant::Bool(false))?;
        }
        instance
            .set_parent(Some(&model))
            .map_err(character::reject)?;
    }
    for (part_name, attachment_name, position) in R6_ATTACHMENTS {
        let Some(part) = find_part(&model, part_name) else {
            continue;
        };
        add_attachment(dom, &part, attachment_name, position)?;
    }
    build_r6_joints(dom, &model)?;
    let humanoid = ensure_humanoid(dom, &model, 0)?;
    set(&humanoid, "HipHeight", Variant::Float32(0.0))?;
    let head = add_head_mesh(dom, &model)?;
    finish_model(&model, &head)?;
    Ok(model)
}

/// Adds the classic head `SpecialMesh` and face decal.
fn add_head_mesh(dom: &Dom, model: &Instance) -> Result<Instance, CharacterError> {
    let Some(head) = find_part(model, "Head") else {
        return Err(CharacterError::Rejected("the rig has no Head".to_owned()));
    };
    let mesh = create(dom, "SpecialMesh")?;
    set(&mesh, "Name", Variant::String("Mesh".to_owned()))?;
    set(&mesh, "MeshType", Variant::Enum(EnumValue(0)))?;
    set(
        &mesh,
        "Scale",
        Variant::Vector3(Vector3::new(1.25, 1.25, 1.25)),
    )?;
    mesh.set_parent(Some(&head)).map_err(character::reject)?;
    let face = create(dom, "Decal")?;
    set(&face, "Name", Variant::String("face".to_owned()))?;
    set(&face, "Face", Variant::Enum(EnumValue(5)))?;
    set(
        &face,
        "Texture",
        Variant::ContentId(rbx_variant::ContentId(
            "rbxasset://textures/face.png".to_owned(),
        )),
    )?;
    face.set_parent(Some(&head)).map_err(character::reject)?;
    Ok(head)
}

/// Sets `PrimaryPart` and returns the model.
pub(crate) fn finish_model(model: &Instance, head: &Instance) -> Result<(), CharacterError> {
    set(model, "PrimaryPart", Variant::Ref(Some(head.referent())))
}

/// Translates every `BasePart` below `model` by `delta`.
pub(crate) fn transform_parts(model: &Instance, delta: CFrame) -> Result<(), CharacterError> {
    for descendant in model.descendants() {
        if !descendant.is_a("BasePart") {
            continue;
        }
        if let Some(Variant::CFrame(cframe)) = descendant.get_property("CFrame") {
            set(&descendant, "CFrame", Variant::CFrame(delta * cframe))?;
        }
    }
    Ok(())
}

/// The attachment on `part` with `name`.
fn part_attachment(part: &Instance, name: &str) -> Option<Instance> {
    part.children()
        .into_iter()
        .find(|child| child.class_name() == "Attachment" && child.name() == name)
}

/// Reads an attachment's local CFrame.
fn attachment_cframe(attachment: &Instance) -> CFrame {
    match attachment.get_property("CFrame") {
        Some(Variant::CFrame(cframe)) => cframe,
        _ => CFrame::IDENTITY,
    }
}

/// The joint socket names of the standard R15 rig.
const R15_JOINT_SOCKETS: [(&str, &str, &str); 15] = [
    ("Root", "HumanoidRootPart", "RootRigAttachment"),
    ("Waist", "LowerTorso", "WaistRigAttachment"),
    ("Neck", "UpperTorso", "NeckRigAttachment"),
    ("LeftShoulder", "UpperTorso", "LeftShoulderRigAttachment"),
    ("LeftElbow", "LeftUpperArm", "LeftElbowRigAttachment"),
    ("LeftWrist", "LeftLowerArm", "LeftWristRigAttachment"),
    ("RightShoulder", "UpperTorso", "RightShoulderRigAttachment"),
    ("RightElbow", "RightUpperArm", "RightElbowRigAttachment"),
    ("RightWrist", "RightLowerArm", "RightWristRigAttachment"),
    ("LeftHip", "LowerTorso", "LeftHipRigAttachment"),
    ("LeftKnee", "LeftUpperLeg", "LeftKneeRigAttachment"),
    ("LeftAnkle", "LeftLowerLeg", "LeftAnkleRigAttachment"),
    ("RightHip", "LowerTorso", "RightHipRigAttachment"),
    ("RightKnee", "RightUpperLeg", "RightKneeRigAttachment"),
    ("RightAnkle", "RightLowerLeg", "RightAnkleRigAttachment"),
];

/// The joint whose `part0`/`part1` a socket pairs, in R15 joint order.
fn r15_joint_pair(name: &str) -> Option<(&'static str, &'static str, &'static str)> {
    Some(match name {
        "Root" => ("HumanoidRootPart", "LowerTorso", "RootRigAttachment"),
        "Waist" => ("LowerTorso", "UpperTorso", "WaistRigAttachment"),
        "Neck" => ("UpperTorso", "Head", "NeckRigAttachment"),
        "LeftShoulder" => ("UpperTorso", "LeftUpperArm", "LeftShoulderRigAttachment"),
        "LeftElbow" => ("LeftUpperArm", "LeftLowerArm", "LeftElbowRigAttachment"),
        "LeftWrist" => ("LeftLowerArm", "LeftHand", "LeftWristRigAttachment"),
        "RightShoulder" => ("UpperTorso", "RightUpperArm", "RightShoulderRigAttachment"),
        "RightElbow" => ("RightUpperArm", "RightLowerArm", "RightElbowRigAttachment"),
        "RightWrist" => ("RightLowerArm", "RightHand", "RightWristRigAttachment"),
        "LeftHip" => ("LowerTorso", "LeftUpperLeg", "LeftHipRigAttachment"),
        "LeftKnee" => ("LeftUpperLeg", "LeftLowerLeg", "LeftKneeRigAttachment"),
        "LeftAnkle" => ("LeftLowerLeg", "LeftFoot", "LeftAnkleRigAttachment"),
        "RightHip" => ("LowerTorso", "RightUpperLeg", "RightHipRigAttachment"),
        "RightKnee" => ("RightUpperLeg", "RightLowerLeg", "RightKneeRigAttachment"),
        "RightAnkle" => ("RightLowerLeg", "RightFoot", "RightAnkleRigAttachment"),
        _ => return None,
    })
}

/// Rebuilds or creates every R15 `Motor6D` from its rig attachments.
///
/// Each joint's `C0` is the socket on `part0` and `C1` the socket on `part1`,
/// so a body package with different proportions produces the right offsets.
/// Existing joints are updated in place; a missing joint is created under
/// `part0`. Returns whether anything changed.
pub fn build_rig_from_attachments(dom: &Dom, model: &Instance) -> Result<bool, CharacterError> {
    let mut changed = false;
    for (name, part0_name, attachment_name) in R15_JOINT_SOCKETS {
        let Some(part0) = find_part(model, part0_name) else {
            continue;
        };
        let Some((_, part1_name, _)) = r15_joint_pair(name) else {
            continue;
        };
        let Some(part1) = find_part(model, part1_name) else {
            continue;
        };
        let (Some(socket0), Some(socket1)) = (
            part_attachment(&part0, attachment_name),
            part_attachment(&part1, attachment_name),
        ) else {
            continue;
        };
        let c0 = attachment_cframe(&socket0);
        let c1 = attachment_cframe(&socket1);
        let existing = model
            .descendants()
            .into_iter()
            .find(|descendant| descendant.class_name() == "Motor6D" && descendant.name() == name);
        match existing {
            Some(joint) => {
                let properties = [
                    ("Part0", Variant::Ref(Some(part0.referent()))),
                    ("Part1", Variant::Ref(Some(part1.referent()))),
                    ("C0", Variant::CFrame(c0)),
                    ("C1", Variant::CFrame(c1)),
                ];
                let mut same = true;
                for (property, value) in properties {
                    if joint.get_property(property).as_ref() != Some(&value) {
                        same = false;
                        break;
                    }
                }
                if !same {
                    joint.set_parent(Some(&part0)).map_err(character::reject)?;
                    set(&joint, "Part0", Variant::Ref(Some(part0.referent())))?;
                    set(&joint, "Part1", Variant::Ref(Some(part1.referent())))?;
                    set(&joint, "C0", Variant::CFrame(c0))?;
                    set(&joint, "C1", Variant::CFrame(c1))?;
                    changed = true;
                }
            }
            None => {
                let joint = motor6d(dom, name, &part0, &part1, Vector3::ZERO, Vector3::ZERO)?;
                set(&joint, "C0", Variant::CFrame(c0))?;
                set(&joint, "C1", Variant::CFrame(c1))?;
                joint.set_parent(Some(&part0)).map_err(character::reject)?;
                changed = true;
            }
        }
    }
    Ok(changed)
}

/// Repositions every R15 part from the root through the joint graph.
fn layout_from_joints(model: &Instance) -> Result<(), CharacterError> {
    let Some(root) = find_part(model, "HumanoidRootPart") else {
        return Ok(());
    };
    let mut placed: HashMap<String, CFrame> = HashMap::new();
    if let Some(Variant::CFrame(cframe)) = root.get_property("CFrame") {
        placed.insert(root.name(), cframe);
    }
    // Depth-first from the root: each joint gives part1 from part0.
    let mut stack = vec!["HumanoidRootPart".to_owned()];
    while let Some(parent_name) = stack.pop() {
        let Some(parent_frame) = placed.get(&parent_name).copied() else {
            continue;
        };
        for (joint_name, part0_name, _) in R15_JOINT_SOCKETS {
            if part0_name != parent_name {
                continue;
            }
            let Some((_, part1_name, _)) = r15_joint_pair(joint_name) else {
                continue;
            };
            if placed.contains_key(part1_name) {
                continue;
            }
            let Some(joint) = model.descendants().into_iter().find(|descendant| {
                descendant.class_name() == "Motor6D" && descendant.name() == joint_name
            }) else {
                continue;
            };
            let (Some(Variant::CFrame(c0)), Some(Variant::CFrame(c1))) =
                (joint.get_property("C0"), joint.get_property("C1"))
            else {
                continue;
            };
            let frame = parent_frame * c0 * c1.inverse();
            if let Some(part) = find_part(model, part1_name) {
                set(&part, "CFrame", Variant::CFrame(frame))?;
            }
            placed.insert(part1_name.to_owned(), frame);
            stack.push(part1_name.to_owned());
        }
    }
    Ok(())
}

/// The scale factor of one part.
fn scale_factor(name: &str, scales: &[f32; 6]) -> Vector3 {
    if name == "HumanoidRootPart" {
        return Vector3::ONE;
    }
    if name == "Head" {
        let head = scales[5];
        return Vector3::new(head, head, head);
    }
    // Body height, width and depth: description order is
    // bodyType, depth, height, proportion, width, head.
    Vector3::new(scales[4], scales[2], scales[1])
}

/// Reads a `Vector3Value` child named `name`.
fn vector_value(instance: &Instance, name: &str) -> Option<Vector3> {
    instance
        .find_first_child(name, false)
        .and_then(|child| match child.get_property("Value") {
            Some(Variant::Vector3(value)) => Some(value),
            _ => None,
        })
}

/// Applies R15 scale factors to a rig and rebuilds its joints.
///
/// Base sizes and attachment positions come from the rig's recorded
/// `OriginalSize`/`OriginalPosition` values; a part that has none records its
/// current values first, so a body package swapped in after a scale change
/// still starts from its authored geometry.
pub fn rescale_rig(dom: &Dom, model: &Instance, scales: &[f32; 6]) -> Result<(), CharacterError> {
    for descendant in model.descendants() {
        if !descendant.is_a("BasePart") {
            continue;
        }
        let name = descendant.name();
        let factor = scale_factor(&name, scales);
        let recorded = descendant
            .children()
            .into_iter()
            .filter(|child| child.class_name() == "Attachment")
            .find_map(|attachment| vector_value(&attachment, "OriginalSize"));
        let original = match recorded {
            Some(size) => size,
            None => {
                let Some(Variant::Vector3(size)) = descendant.get_property("Size") else {
                    continue;
                };
                record_original_size(dom, &descendant, size)?;
                size
            }
        };
        set(
            &descendant,
            "Size",
            Variant::Vector3(Vector3::new(
                original.x * factor.x,
                original.y * factor.y,
                original.z * factor.z,
            )),
        )?;
    }
    for attachment in model.descendants() {
        if attachment.class_name() != "Attachment" {
            continue;
        }
        let Some(part) = attachment.parent() else {
            continue;
        };
        let factor = scale_factor(&part.name(), scales);
        let original = match vector_value(&attachment, "OriginalPosition") {
            Some(position) => position,
            None => {
                let Some(Variant::CFrame(cframe)) = attachment.get_property("CFrame") else {
                    continue;
                };
                let position = cframe.position();
                let recorded = create(dom, "Vector3Value")?;
                set(
                    &recorded,
                    "Name",
                    Variant::String("OriginalPosition".to_owned()),
                )?;
                set(&recorded, "Value", Variant::Vector3(position))?;
                recorded
                    .set_parent(Some(&attachment))
                    .map_err(character::reject)?;
                position
            }
        };
        let position = Vector3::new(
            original.x * factor.x,
            original.y * factor.y,
            original.z * factor.z,
        );
        set(
            &attachment,
            "CFrame",
            Variant::CFrame(CFrame::from_position(position)),
        )?;
    }
    // The head's `SpecialMesh` is drawn from its own `Scale` (the rig's head
    // part is a 2×1×1 block whose `Size` does not stretch the mesh), so an
    // R15 `HeadScale` must scale the mesh itself.
    for mesh in model
        .descendants()
        .into_iter()
        .filter(|descendant| descendant.class_name() == "SpecialMesh")
    {
        let Some(parent) = mesh.parent() else {
            continue;
        };
        if parent.name() != "Head" {
            continue;
        }
        let factor = scale_factor("Head", scales);
        let original = match vector_value(&mesh, "OriginalMeshScale") {
            Some(scale) => scale,
            None => {
                let Some(Variant::Vector3(scale)) = mesh.get_property("Scale") else {
                    continue;
                };
                let recorded = create(dom, "Vector3Value")?;
                set(
                    &recorded,
                    "Name",
                    Variant::String("OriginalMeshScale".to_owned()),
                )?;
                set(&recorded, "Value", Variant::Vector3(scale))?;
                recorded
                    .set_parent(Some(&mesh))
                    .map_err(character::reject)?;
                scale
            }
        };
        set(
            &mesh,
            "Scale",
            Variant::Vector3(Vector3::new(
                original.x * factor.x,
                original.y * factor.y,
                original.z * factor.z,
            )),
        )?;
    }
    build_rig_from_attachments(dom, model)?;
    layout_from_joints(model)?;
    Ok(())
}

// -- Rig loading and character assembly -------------------------------------

/// Loads the official rig template from the content-avatar package.
///
/// The package is fetched on demand by `rbx-assets` (and never committed).
/// A missing package, a disabled fetch setting or a malformed model falls back
/// to the native rig, so an offline build still has a playable character.
fn load_rig(dom: &Dom, content: Option<&SharedContentHost>, rig_type: u32) -> Option<Instance> {
    let content = content?;
    let path = if rig_type == 1 {
        R15_RIG_PATH
    } else {
        R6_RIG_PATH
    };
    let model = content
        .borrow_mut()
        .load_model_reference(&format!("rbxasset://{path}"), dom)
        .ok()?;
    rewrite_asset_references(&model);
    // The R6 template is authored facing +Z; rotate the whole model so its
    // root look vector and its parts agree on the -Z facing convention.
    if rig_type == 0
        && let Some(root) = find_part(&model, "HumanoidRootPart")
        && let Some(Variant::CFrame(cframe)) = root.get_property("CFrame")
    {
        let position = cframe.position();
        let delta = CFrame::from_position(position)
            * CFrame::from_orientation(0.0, std::f32::consts::PI, 0.0)
            * CFrame::from_position(Vector3::new(-position.x, -position.y, -position.z));
        let _ = transform_parts(&model, delta);
        let _ = cleanup_template_decals(&model);
    }
    Some(model)
}

/// Removes template decals other than the face.
///
/// The R6 template carries a legacy torso logo decal; the engine keeps only
/// the face decal, which the description replaces.
fn cleanup_template_decals(model: &Instance) -> Result<(), CharacterError> {
    for descendant in model.descendants() {
        if descendant.class_name() == "Decal" && descendant.name() != "face" {
            descendant.destroy().map_err(character::reject)?;
        }
    }
    Ok(())
}

/// Builds the native fallback rig.
fn native_rig(dom: &Dom, name: &str, rig_type: u32) -> Result<Instance, CharacterError> {
    if rig_type == 1 {
        native_r15_rig(dom, name)
    } else {
        native_r6_rig(dom, name)
    }
}

/// Builds a rig and applies `fields` to it, detached from the world.
///
/// This is the engine path behind character spawning,
/// `Players:CreateHumanoidModelFromDescription` and
/// `Players:CreateHumanoidModelFromUserId`. The model is not parented.
pub fn create_character(
    dom: &Dom,
    name: &str,
    rig_type: u32,
    fields: &DescriptionFields,
    content: Option<&SharedContentHost>,
) -> Result<Instance, CharacterError> {
    let model = match load_rig(dom, content, rig_type) {
        Some(model) => model,
        None => native_rig(dom, name, rig_type)?,
    };
    model.set_name(name).map_err(character::reject)?;
    // The template Humanoid may have a mismatched rig type for the requested
    // model; the caller's choice wins.
    let humanoid = ensure_humanoid(dom, &model, rig_type)?;
    set(&humanoid, "RigType", Variant::Enum(EnumValue(rig_type)))?;
    let head = find_part(&model, "Head")
        .or_else(|| find_part(&model, "HumanoidRootPart"))
        .ok_or_else(|| CharacterError::Rejected("the rig has no head".to_owned()))?;
    finish_model(&model, &head)?;
    if rig_type == 0 {
        build_r6_joints(dom, &model)?;
    }
    apply_description(dom, &model, fields, false, content)?;
    Ok(model)
}

/// Applies a description to an existing character model.
///
/// `reset` restores the recorded original colours, sizes and attachment
/// positions first, so earlier script edits no longer matter. The operation
/// is idempotent: applying the same fields twice produces the same tree.
pub fn apply_description(
    dom: &Dom,
    model: &Instance,
    fields: &DescriptionFields,
    reset: bool,
    content: Option<&SharedContentHost>,
) -> Result<(), CharacterError> {
    let Some(humanoid) = character::find_humanoid(model) else {
        return Err(CharacterError::Rejected(
            "the model has no Humanoid".to_owned(),
        ));
    };
    let rig_type = match humanoid.get_property("RigType") {
        Some(Variant::Enum(value)) => value.0,
        _ => 0,
    };
    let automatic = !matches!(
        humanoid.get_property("AutomaticScalingEnabled"),
        Some(Variant::Bool(false))
    );
    if reset {
        restore_originals(dom, model)?;
        restore_original_colors(model)?;
    }
    apply_body_parts(dom, model, fields, content)?;
    write_scale_values(dom, &humanoid, &fields.scales)?;
    if rig_type == 1 && automatic {
        rescale_rig(dom, model, &fields.scales)?;
    }
    apply_colors(dom, model, &fields.colors)?;
    apply_face(dom, model, fields.face)?;
    apply_clothing(dom, model, fields, content)?;
    apply_accessories(dom, model, fields, content)?;
    Ok(())
}

/// Restores every part to its recorded original colour, when one exists.
fn restore_original_colors(model: &Instance) -> Result<(), CharacterError> {
    for descendant in model.descendants() {
        if !descendant.is_a("BasePart") {
            continue;
        }
        let Some(original) = descendant
            .find_first_child("OriginalColor", false)
            .and_then(|child| match child.get_property("Value") {
                Some(Variant::Color3(color)) => Some(color),
                _ => None,
            })
        else {
            continue;
        };
        set(&descendant, "Color", Variant::Color3(original))?;
        set(
            &descendant,
            "BrickColor",
            Variant::BrickColor(BrickColor::closest_color(original)),
        )?;
    }
    Ok(())
}

/// Writes the six scale NumberValues, creating missing ones.
pub fn write_scale_values(
    dom: &Dom,
    humanoid: &Instance,
    scales: &[f32; 6],
) -> Result<(), CharacterError> {
    for (index, name) in SCALE_VALUE_NAMES.iter().enumerate() {
        let value = scales[index];
        match humanoid.find_first_child(name, false) {
            Some(existing) => set(&existing, "Value", Variant::Float32(value))?,
            None => {
                let number = create(dom, "NumberValue")?;
                set(&number, "Name", Variant::String((*name).to_owned()))?;
                set(&number, "Value", Variant::Float32(value))?;
                number
                    .set_parent(Some(humanoid))
                    .map_err(character::reject)?;
            }
        }
    }
    Ok(())
}

/// Restores the recorded original sizes and attachment positions on a rig.
fn restore_originals(dom: &Dom, model: &Instance) -> Result<(), CharacterError> {
    for descendant in model.descendants() {
        if descendant.is_a("BasePart") {
            let original = descendant
                .children()
                .into_iter()
                .filter(|child| child.class_name() == "Attachment")
                .find_map(|attachment| vector_value(&attachment, "OriginalSize"));
            if let Some(size) = original {
                set(&descendant, "Size", Variant::Vector3(size))?;
            }
        } else if descendant.class_name() == "Attachment"
            && let Some(position) = vector_value(&descendant, "OriginalPosition")
        {
            set(
                &descendant,
                "CFrame",
                Variant::CFrame(CFrame::from_position(position)),
            )?;
        } else if descendant.class_name() == "SpecialMesh"
            && let Some(scale) = vector_value(&descendant, "OriginalMeshScale")
        {
            set(&descendant, "Scale", Variant::Vector3(scale))?;
        }
    }
    let _ = dom;
    Ok(())
}

/// Applies the description's body colours to the named parts.
pub fn apply_colors(
    dom: &Dom,
    model: &Instance,
    colors: &[Color3; 6],
) -> Result<(), CharacterError> {
    const PART_NAMES: [&[&str]; 6] = [
        &["Head"],
        &["Torso", "UpperTorso", "LowerTorso"],
        &["Left Arm", "LeftUpperArm", "LeftLowerArm", "LeftHand"],
        &["Right Arm", "RightUpperArm", "RightLowerArm", "RightHand"],
        &["Left Leg", "LeftUpperLeg", "LeftLowerLeg", "LeftFoot"],
        &["Right Leg", "RightUpperLeg", "RightLowerLeg", "RightFoot"],
    ];
    for (index, color) in colors.iter().enumerate() {
        for name in PART_NAMES[index] {
            let Some(part) = find_part(model, name) else {
                continue;
            };
            if part.find_first_child("OriginalColor", false).is_none()
                && let Some(Variant::Color3(original)) = part.get_property("Color")
            {
                let value = create(dom, "Color3Value")?;
                set(&value, "Name", Variant::String("OriginalColor".to_owned()))?;
                set(&value, "Value", Variant::Color3(original))?;
                value.set_parent(Some(&part)).map_err(character::reject)?;
            }
            set(&part, "Color", Variant::Color3(*color))?;
            set(
                &part,
                "BrickColor",
                Variant::BrickColor(BrickColor::closest_color(*color)),
            )?;
        }
    }
    Ok(())
}

/// Applies the description's face decal.
fn apply_face(dom: &Dom, model: &Instance, face: i64) -> Result<(), CharacterError> {
    let Some(head) = find_part(model, "Head") else {
        return Ok(());
    };
    let existing = head
        .children()
        .into_iter()
        .find(|child| child.class_name() == "Decal" && child.name() == "face");
    let texture = if face > 0 {
        format!("rbxassetid://{face}")
    } else {
        format!("rbxasset://{DEFAULT_FACE_PATH}")
    };
    match existing {
        Some(decal) => set(
            &decal,
            "Texture",
            Variant::ContentId(rbx_variant::ContentId(texture)),
        ),
        None if face > 0 => {
            let created = create(dom, "Decal")?;
            set(&created, "Name", Variant::String("face".to_owned()))?;
            set(&created, "Face", Variant::Enum(EnumValue(5)))?;
            set(
                &created,
                "Texture",
                Variant::ContentId(rbx_variant::ContentId(texture)),
            )?;
            created.set_parent(Some(&head)).map_err(character::reject)?;
            Ok(())
        }
        None => Ok(()),
    }
}

/// Replaces the rig's body-part meshes from the description's body-part
/// assets.
///
/// Each asset is a model whose parts are named like the rig's parts; the
/// `MeshId`, `TextureID`, `Size` and attachments are copied onto the target,
/// then the joints are rebuilt from the combined attachment set. A missing
/// asset or content backend leaves the rig's own geometry in place.
fn apply_body_parts(
    dom: &Dom,
    model: &Instance,
    fields: &DescriptionFields,
    content: Option<&SharedContentHost>,
) -> Result<(), CharacterError> {
    let Some(content) = content else {
        return Ok(());
    };
    // index → target part names
    const TARGETS: [&[&str]; 6] = [
        &["Head"],
        &["UpperTorso", "LowerTorso", "Torso"],
        &["LeftUpperArm", "LeftLowerArm", "LeftHand", "Left Arm"],
        &["RightUpperArm", "RightLowerArm", "RightHand", "Right Arm"],
        &["LeftUpperLeg", "LeftLowerLeg", "LeftFoot", "Left Leg"],
        &["RightUpperLeg", "RightLowerLeg", "RightFoot", "Right Leg"],
    ];
    let mut swapped = false;
    for (index, id) in fields.body_parts.iter().enumerate() {
        if *id <= 0 {
            continue;
        }
        let Ok(asset) = content
            .borrow_mut()
            .load_model_reference(&format!("rbxassetid://{id}"), dom)
        else {
            continue;
        };
        rewrite_asset_references(&asset);
        if index == 0 && asset.class_name() == "SpecialMesh" {
            apply_head_mesh(dom, model, &asset)?;
            let _ = asset.destroy();
            swapped = true;
            continue;
        }
        let originals: Vec<Instance> = asset
            .descendants()
            .into_iter()
            .filter(|descendant| descendant.is_a("BasePart"))
            .collect();
        for target_name in TARGETS[index] {
            let Some(target) = find_part(model, target_name) else {
                continue;
            };
            let Some(source) = originals
                .iter()
                .find(|candidate| candidate.name() == *target_name)
            else {
                continue;
            };
            copy_part_geometry(&target, source)?;
            copy_attachments(dom, &target, source)?;
            swapped = true;
        }
        if asset.parent().is_none() && asset.referent() != model.referent() {
            let _ = asset.destroy();
        }
    }
    if swapped {
        build_rig_from_attachments(dom, model)?;
        layout_from_joints(model)?;
    }
    Ok(())
}

/// Applies a head `SpecialMesh` asset (a dynamic head) to the rig's head.
///
/// The asset's `Vector3Value` children are the head attachment positions.
fn apply_head_mesh(dom: &Dom, model: &Instance, mesh: &Instance) -> Result<(), CharacterError> {
    let Some(head) = find_part(model, "Head") else {
        return Ok(());
    };
    let special = match head
        .children()
        .into_iter()
        .find(|child| child.class_name() == "SpecialMesh")
    {
        Some(special) => special,
        None => {
            let special = create(dom, "SpecialMesh")?;
            set(&special, "Name", Variant::String("Mesh".to_owned()))?;
            special.set_parent(Some(&head)).map_err(character::reject)?;
            special
        }
    };
    for property in [
        "MeshId",
        "TextureId",
        "Scale",
        "Offset",
        "VertexColor",
        "MeshType",
    ] {
        if let Some(value) = mesh.get_property(property) {
            let target = if property == "TextureId" {
                "TextureId"
            } else {
                property
            };
            let _ = special.load_property(target, value);
        }
    }
    for value in mesh.children() {
        if value.class_name() != "Vector3Value" {
            continue;
        }
        let Some(Variant::Vector3(position)) = value.get_property("Value") else {
            continue;
        };
        let name = value.name();
        let existing = head
            .children()
            .into_iter()
            .find(|child| child.class_name() == "Attachment" && child.name() == name);
        match existing {
            Some(attachment) => set(
                &attachment,
                "CFrame",
                Variant::CFrame(CFrame::from_position(position)),
            )?,
            None => {
                add_attachment(dom, &head, &name, position)?;
            }
        }
    }
    // A replacement mesh has its own authored `Scale`; a later R15 head
    // rescale must record that value rather than the previous mesh's.
    if let Some(recorded) = special.find_first_child("OriginalMeshScale", false) {
        let _ = recorded.destroy();
    }
    Ok(())
}

/// Copies the mesh properties of one body part onto another.
fn copy_part_geometry(target: &Instance, source: &Instance) -> Result<(), CharacterError> {
    for property in ["MeshId", "MeshContent", "TextureID", "TextureContent"] {
        match source.get_property(property) {
            Some(value)
                if matches!(
                    value,
                    Variant::String(_) | Variant::Content(_) | Variant::ContentId(_)
                ) =>
            {
                let _ = target.load_property(property, value);
            }
            // A value the source does not carry must not leave the target's
            // own content reference in front of the copied one.
            _ => {
                let _ = target.clear_property_for_load(property);
            }
        }
    }
    if let Some(Variant::Vector3(size)) = source.get_property("Size") {
        set(target, "Size", Variant::Vector3(size))?;
        record_original_size_in_place(target, size)?;
    }
    Ok(())
}

/// Updates a part's recorded original size, if the rig carries one.
fn record_original_size_in_place(part: &Instance, size: Vector3) -> Result<(), CharacterError> {
    for attachment in part
        .children()
        .into_iter()
        .filter(|child| child.class_name() == "Attachment")
    {
        if let Some(original) = attachment.find_first_child("OriginalSize", false) {
            return set(&original, "Value", Variant::Vector3(size));
        }
    }
    Ok(())
}

/// Copies the source part's attachments onto the target, updating same-named
/// sockets in place.
fn copy_attachments(dom: &Dom, target: &Instance, source: &Instance) -> Result<(), CharacterError> {
    for attachment in source
        .children()
        .into_iter()
        .filter(|child| child.class_name() == "Attachment")
    {
        let name = attachment.name();
        let cframe = attachment_cframe(&attachment);
        match part_attachment(target, &name) {
            Some(existing) => {
                set(&existing, "CFrame", Variant::CFrame(cframe))?;
                let position = cframe.position();
                match existing.find_first_child("OriginalPosition", false) {
                    Some(original) => set(&original, "Value", Variant::Vector3(position))?,
                    None => {
                        let original = create(dom, "Vector3Value")?;
                        set(
                            &original,
                            "Name",
                            Variant::String("OriginalPosition".to_owned()),
                        )?;
                        set(&original, "Value", Variant::Vector3(position))?;
                        original
                            .set_parent(Some(&existing))
                            .map_err(character::reject)?;
                    }
                }
            }
            None => {
                add_attachment(dom, target, &name, cframe.position())?;
            }
        }
    }
    Ok(())
}

/// Applies the description's clothing descriptor instances.
///
/// A `Shirt`, `Pants` or `ShirtGraphic` instance is created under the model
/// for each non-zero ID. Their atlas template is resolved from the asset
/// model when the content backend can load it; the instance still exists when
/// it cannot, so scripts observe the same class tree.
fn apply_clothing(
    dom: &Dom,
    model: &Instance,
    fields: &DescriptionFields,
    content: Option<&SharedContentHost>,
) -> Result<(), CharacterError> {
    for child in model.children() {
        if matches!(child.class_name(), "Shirt" | "Pants" | "ShirtGraphic") {
            child.destroy().map_err(character::reject)?;
        }
    }
    let specs: [(&str, &str, i64); 3] = [
        ("Shirt", "ShirtTemplate", fields.clothing[0]),
        ("Pants", "PantsTemplate", fields.clothing[1]),
        ("ShirtGraphic", "Graphic", fields.clothing[2]),
    ];
    for (class, template_property, id) in specs {
        if id <= 0 {
            continue;
        }
        let loaded = content.and_then(|content| {
            content
                .borrow_mut()
                .load_model_reference(&format!("rbxassetid://{id}"), dom)
                .ok()
        });
        let descriptor = loaded.as_ref().and_then(|asset| {
            let candidates = std::iter::once(asset.clone()).chain(asset.descendants());
            candidates
                .into_iter()
                .find(|candidate| candidate.is_a(class))
        });
        let instance = match descriptor {
            Some(descriptor) => descriptor.clone_instance().map_err(character::reject)?,
            None => {
                let created = create(dom, class)?;
                set(
                    &created,
                    template_property,
                    Variant::ContentId(rbx_variant::ContentId(format!("rbxassetid://{id}"))),
                )?;
                Some(created)
            }
        };
        let Some(instance) = instance else {
            continue;
        };
        rewrite_asset_references(&instance);
        instance
            .set_parent(Some(model))
            .map_err(character::reject)?;
    }
    Ok(())
}

/// Loads and attaches every rigid accessory named by the description.
fn apply_accessories(
    dom: &Dom,
    model: &Instance,
    fields: &DescriptionFields,
    content: Option<&SharedContentHost>,
) -> Result<(), CharacterError> {
    for child in model.descendants() {
        if child.is_a("Accessory") {
            let _ = child.destroy();
        }
    }
    let Some(content) = content else {
        return Ok(());
    };
    const SLOT_TYPES: [u32; 8] = [41, 8, 46, 45, 47, 43, 44, 42];
    for (slot, text) in fields.accessories.iter().enumerate() {
        for id in text.split(',') {
            let Ok(id) = id.trim().parse::<i64>() else {
                continue;
            };
            if id <= 0 {
                continue;
            }
            let Ok(asset) = content
                .borrow_mut()
                .load_model_reference(&format!("rbxassetid://{id}"), dom)
            else {
                continue;
            };
            rewrite_asset_references(&asset);
            let accessory = std::iter::once(asset.clone())
                .chain(asset.descendants())
                .find(|candidate| candidate.is_a("Accessory"));
            let Some(accessory) = accessory else {
                let _ = asset.destroy();
                continue;
            };
            let is_root = accessory.referent() == asset.referent();
            if !is_root {
                let _ = accessory.set_parent(None);
            }
            let accessory_type = accessory_type_for_asset(SLOT_TYPES[slot]);
            let _ =
                accessory.load_property("AccessoryType", Variant::Enum(EnumValue(accessory_type)));
            attach_accessory(dom, model, &accessory)?;
            if !is_root {
                let _ = asset.destroy();
            }
        }
    }
    Ok(())
}

/// The `AccessoryType` for an `AssetType`.
pub fn accessory_type_for_asset(asset_type: u32) -> u32 {
    match asset_type {
        8 | 57 => 1,  // Hat (ears use the hat socket)
        41 => 2,      // Hair
        18 | 42 => 3, // Face
        43 => 4,      // Neck
        44 => 5,      // Shoulder
        45 => 6,      // Front
        46 => 7,      // Back
        47 => 8,      // Waist
        76 | 77 => 3, // Eyebrow, eyelash
        _ => 0,       // Unknown
    }
}

/// Parents an accessory to a character and welds it to the matching socket.
///
/// The accessory's `Handle` is moved so its attachment coincides with the
/// first same-named attachment on a character part, and a `Weld` records the
/// pair. Without a matching socket the accessory stays parented but
/// unattached, as the public `AddAccessory` contract describes.
pub fn attach_accessory(
    dom: &Dom,
    model: &Instance,
    accessory: &Instance,
) -> Result<(), CharacterError> {
    accessory
        .set_parent(Some(model))
        .map_err(character::reject)?;
    let Some(handle) = accessory
        .find_first_child("Handle", false)
        .filter(|child| child.is_a("BasePart"))
        .or_else(|| {
            accessory
                .descendants()
                .into_iter()
                .find(|child| child.is_a("BasePart"))
        })
    else {
        return Ok(());
    };
    let _ = handle.load_property("Anchored", Variant::Bool(false));
    let _ = handle.load_property("CanCollide", Variant::Bool(false));
    let attachments: Vec<Instance> = handle
        .children()
        .into_iter()
        .filter(|child| child.class_name() == "Attachment")
        .collect();
    for attachment in attachments {
        let name = attachment.name();
        let mut part = model.clone();
        let mut stack: Vec<Instance> = model.children();
        let mut found = None;
        while let Some(candidate) = stack.pop() {
            if candidate.is_a("BasePart")
                && !candidate.is_descendant_of(accessory)
                && candidate.referent() != handle.referent()
                && let Some(socket) = part_attachment(&candidate, &name)
            {
                part = candidate;
                found = Some(socket);
                break;
            }
            stack.extend(candidate.children());
        }
        let Some(socket) = found else {
            continue;
        };
        let socket_frame = attachment_cframe(&socket);
        let handle_frame = attachment_cframe(&attachment);
        let part_frame = match part.get_property("CFrame") {
            Some(Variant::CFrame(cframe)) => cframe,
            _ => CFrame::IDENTITY,
        };
        set(
            &handle,
            "CFrame",
            Variant::CFrame(part_frame * socket_frame * handle_frame.inverse()),
        )?;
        let weld = create(dom, "Weld")?;
        set(&weld, "Name", Variant::String("AccessoryWeld".to_owned()))?;
        set(&weld, "Part0", Variant::Ref(Some(part.referent())))?;
        set(&weld, "Part1", Variant::Ref(Some(handle.referent())))?;
        set(&weld, "C0", Variant::CFrame(socket_frame))?;
        set(&weld, "C1", Variant::CFrame(handle_frame))?;
        weld.set_parent(Some(&handle)).map_err(character::reject)?;
        break;
    }
    Ok(())
}
