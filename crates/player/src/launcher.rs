//! Launch-protocol and deep-link handling for the desktop client.
//!
//! The operating system hands a browser launch to rustblox as one
//! `roblox-player:` URI or one `roblox://` deep link. This module parses that
//! URI into a join request or an app navigation, owns the `player launch`
//! command, and forwards a second launch to the instance that already runs.
//! `docs/spec/launcher.md` is the behavioural specification.
//!
//! # Privacy
//!
//! A `roblox-player:` URI can carry an account authentication ticket in its
//! `gameinfo` field and identity-bearing private-server codes. [`JoinLaunch`]
//! stores them in zeroized buffers, redacts them from `Debug`, never prints
//! them in the launch plan and drops them with the launch. The raw URI is not
//! retained after parsing except as the app deep link, which never carries a
//! ticket.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::rc::Rc;
use std::time::Duration;

use zeroize::Zeroizing;

use crate::client::{HeadlessCapture, PlayOptions};
use crate::engine::auth::{
    self, AccountTicket, JobId, PlaceTarget, SessionCredential, TicketProvider,
};
use crate::engine::{ClientPackageConfig, ContentConfig, ContentHost, RemoteConfig};
use rbx_assets::ClientVersion;

/// Largest accepted launch URI, in bytes.
pub const MAX_LAUNCH_URI_BYTES: usize = 16 * 1024;

/// Largest accepted decoded `launchData`, in bytes.
pub const MAX_LAUNCH_DATA_BYTES: usize = 200;

/// Largest accepted private-server access or link code, in bytes.
pub const MAX_SERVER_CODE_BYTES: usize = 256;

/// Largest accepted locale or channel value, in bytes.
pub const MAX_TOKEN_BYTES: usize = 64;

/// Largest accepted join attempt id, in bytes.
pub const MAX_JOIN_ATTEMPT_BYTES: usize = 128;

/// The default number of headless frames a launch runs after the join.
pub const DEFAULT_JOIN_FRAMES: u64 = 60;

/// The environment variable that overrides the single-instance socket path.
pub const LAUNCH_SOCKET_ENV: &str = "RUSTBLOX_LAUNCH_SOCKET";

/// The environment variable that overrides the child binary a supervisor runs.
pub const LAUNCH_BIN_ENV: &str = "RUSTBLOX_PLAYER_BIN";

/// Hosts a `placelauncherurl` may name.
const LAUNCH_URL_HOSTS: [&str; 2] = ["www.roblox.com", "assetgame.roblox.com"];

/// The keys the `roblox-player:` payload understands.
const KNOWN_PLAYER_KEYS: [&str; 10] = [
    "launchmode",
    "gameinfo",
    "launchtime",
    "placelauncherurl",
    "browsertrackerid",
    "robloxlocale",
    "gamelocale",
    "channel",
    "launchexp",
    "roblox-player",
];

/// The default authentication URL of the stock launcher.
///
/// It is recorded in the specification as the value a launch ticket would be
/// negotiated against. rustblox never contacts it.
pub const DEFAULT_AUTHENTICATION_URL: &str = "https://www.roblox.com/Login/Negotiate.ashx";

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// A launch URI that cannot be turned into a [`LaunchAction`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchError {
    /// The URI is empty or only whitespace.
    EmptyUri,
    /// The URI exceeds [`MAX_LAUNCH_URI_BYTES`].
    TooLong,
    /// The scheme is neither `roblox-player:` nor `roblox:`.
    UnknownScheme,
    /// A `roblox-player:` URI does not start with protocol version `1`.
    UnsupportedVersion,
    /// A key/value pair is malformed.
    Malformed(&'static str),
    /// A key appears twice.
    DuplicateKey(&'static str),
    /// A required key is missing.
    MissingKey(&'static str),
    /// The launch mode is not one a player handles.
    UnknownLaunchMode,
    /// A Studio launch mode (edit, plugin, build) was requested.
    StudioMode,
    /// The `request` query value is not a known place-launcher request.
    UnsupportedRequest,
    /// A numeric field is not a positive number of the expected shape.
    InvalidNumber(&'static str),
    /// A job id is not a bounded header- and JSON-safe value.
    InvalidJobId,
    /// The `gameinfo` value is empty when it must carry a ticket.
    InvalidTicket,
    /// The `gameinfo` ticket exceeds the account-ticket cap.
    TicketTooLarge,
    /// The `placelauncherurl` is not an absolute HTTPS URL.
    InvalidUrl,
    /// The `placelauncherurl` host is not an allowed launch host.
    HostNotAllowed,
    /// A percent escape or percent-decoded text is not valid UTF-8.
    InvalidEncoding,
    /// The decoded `launchData` exceeds [`MAX_LAUNCH_DATA_BYTES`].
    LaunchDataTooLong,
}

impl fmt::Display for LaunchError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyUri => formatter.write_str("the launch URI is empty"),
            Self::TooLong => write!(
                formatter,
                "the launch URI exceeds {MAX_LAUNCH_URI_BYTES} bytes"
            ),
            Self::UnknownScheme => {
                formatter.write_str("the URI is neither roblox-player: nor roblox://")
            }
            Self::UnsupportedVersion => {
                formatter.write_str("only roblox-player protocol version 1 is supported")
            }
            Self::Malformed(reason) => write!(formatter, "malformed launch URI ({reason})"),
            Self::DuplicateKey(key) => write!(formatter, "launch URI key `{key}` appears twice"),
            Self::MissingKey(key) => write!(formatter, "launch URI key `{key}` is missing"),
            Self::UnknownLaunchMode => formatter.write_str("unknown launch mode"),
            Self::StudioMode => {
                formatter.write_str("Studio launch modes are not handled by the player")
            }
            Self::UnsupportedRequest => {
                formatter.write_str("unsupported place-launcher request kind")
            }
            Self::InvalidNumber(field) => write!(formatter, "`{field}` is not a valid number"),
            Self::InvalidJobId => formatter.write_str("the job id is invalid"),
            Self::InvalidTicket => formatter.write_str("the launch authentication ticket is empty"),
            Self::TicketTooLarge => {
                formatter.write_str("the launch authentication ticket is too large")
            }
            Self::InvalidUrl => write!(formatter, "the place-launcher URL is invalid"),
            Self::HostNotAllowed => {
                formatter.write_str("the place-launcher URL host is not an allowed launch host")
            }
            Self::InvalidEncoding => formatter.write_str("the launch URI encoding is invalid"),
            Self::LaunchDataTooLong => write!(
                formatter,
                "launchData exceeds {MAX_LAUNCH_DATA_BYTES} decoded bytes"
            ),
        }
    }
}

impl std::error::Error for LaunchError {}

// ---------------------------------------------------------------------------
// Parsed launch
// ---------------------------------------------------------------------------

/// The action one launch URI performs.
#[derive(Debug)]
pub enum LaunchAction {
    /// Join a place through the live join flow.
    Join(Box<JoinLaunch>),
    /// Run or navigate the Lua app shell.
    App(AppLaunch),
}

/// A `roblox://` navigation deep link for the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppLaunch {
    /// The URI delivered to `LinkingService.OnLuaUrl`, if the launch names a
    /// navigation route. A bare `launchmode:app` launch has none.
    pub deep_link: Option<String>,
}

/// The place-launcher request family of a launch URI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchRequestKind {
    /// Matchmake a server for the place.
    Matchmaking,
    /// Join one server job id.
    Job,
    /// Follow a user into their current server.
    FollowUser,
    /// Join a private server by access code.
    PrivateServer,
    /// Join a reserved server (the launch half of a teleport).
    ReservedServer,
}

impl fmt::Display for LaunchRequestKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Matchmaking => "matchmaking",
            Self::Job => "job",
            Self::FollowUser => "follow-user",
            Self::PrivateServer => "private-server",
            Self::ReservedServer => "reserved-server",
        })
    }
}

/// Whether the current join provider can execute a parsed launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinSupport {
    /// The target maps to a supported Game Join request.
    Ready,
    /// A `placeId` is required and absent.
    MissingPlaceId,
    /// Following a user needs the server the user is in, which a launch URI
    /// does not carry.
    FollowUserNeedsServer,
    /// A private server link code must be resolved by the web API first.
    LinkCodeNeedsResolution,
    /// The current join provider has no private-server route.
    PrivateServerUnsupported,
    /// The current join provider has no reserved-server route.
    ReservedServerUnsupported,
}

impl fmt::Display for JoinSupport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Ready => "ready",
            Self::MissingPlaceId => "missing placeId",
            Self::FollowUserNeedsServer => "following a user needs a server job id",
            Self::LinkCodeNeedsResolution => "a private-server linkCode needs resolving",
            Self::PrivateServerUnsupported => "the join provider has no private-server route",
            Self::ReservedServerUnsupported => "the join provider has no reserved-server route",
        })
    }
}

/// One parsed join request.
///
/// Access codes, link codes and the launch ticket are zeroized on drop and
/// redacted from `Debug`; the accessors expose the codes to the join executor.
pub struct JoinLaunch {
    place_id: Option<i64>,
    job_id: Option<JobId>,
    access_code: Option<Zeroizing<String>>,
    link_code: Option<Zeroizing<String>>,
    follow_user_id: Option<i64>,
    launch_data: Option<String>,
    browser_tracker_id: Option<i64>,
    join_attempt_id: Option<String>,
    join_attempt_origin: Option<String>,
    locale: Option<String>,
    game_locale: Option<String>,
    channel: Option<String>,
    launch_time_ms: Option<u64>,
    launch_exp: Option<String>,
    teleport: bool,
    request: LaunchRequestKind,
    game_info: Option<AccountTicket>,
}

impl JoinLaunch {
    /// The requested place id.
    pub fn place_id(&self) -> Option<i64> {
        self.place_id
    }

    /// The requested server job id.
    pub fn job_id(&self) -> Option<&JobId> {
        self.job_id.as_ref()
    }

    /// The private-server access code.
    pub fn access_code(&self) -> Option<&str> {
        self.access_code.as_ref().map(|value| value.as_str())
    }

    /// The private-server link code.
    pub fn link_code(&self) -> Option<&str> {
        self.link_code.as_ref().map(|value| value.as_str())
    }

    /// The user to follow, when the request is a follow-user join.
    pub fn follow_user_id(&self) -> Option<i64> {
        self.follow_user_id
    }

    /// The custom launch data, when present.
    pub fn launch_data(&self) -> Option<&str> {
        self.launch_data.as_deref()
    }

    /// The client install id carried by the launch.
    pub fn browser_tracker_id(&self) -> Option<i64> {
        self.browser_tracker_id
    }

    /// The client-generated join attempt id.
    pub fn join_attempt_id(&self) -> Option<&str> {
        self.join_attempt_id.as_deref()
    }

    /// The provenance the website assigned to the join.
    pub fn join_attempt_origin(&self) -> Option<&str> {
        self.join_attempt_origin.as_deref()
    }

    /// The client locale of the launch, such as `en_us`.
    pub fn locale(&self) -> Option<&str> {
        self.locale.as_deref()
    }

    /// The game locale of the launch, such as `en_us`.
    pub fn game_locale(&self) -> Option<&str> {
        self.game_locale.as_deref()
    }

    /// The deployment channel, such as `zCanary`.
    pub fn channel(&self) -> Option<&str> {
        self.channel.as_deref()
    }

    /// The launch timestamp in Unix milliseconds.
    pub fn launch_time_ms(&self) -> Option<u64> {
        self.launch_time_ms
    }

    /// The `LaunchExp` marker.
    pub fn launch_exp(&self) -> Option<&str> {
        self.launch_exp.as_deref()
    }

    /// Whether the join is a teleport or reserved-server join.
    pub fn is_teleport(&self) -> bool {
        self.teleport
    }

    /// The request family.
    pub fn request(&self) -> LaunchRequestKind {
        self.request
    }

    /// Whether the URI carried an account authentication ticket.
    pub fn has_auth_ticket(&self) -> bool {
        self.game_info.is_some()
    }

    /// The opaque `gameinfo` ticket, when the URI carried one.
    ///
    /// The ticket is never redeemed, logged or written to disk.
    pub fn auth_ticket(&self) -> Option<&AccountTicket> {
        self.game_info.as_ref()
    }

    /// Builds the live join target, when the launch names a place.
    pub fn place_target(&self) -> Option<PlaceTarget> {
        self.place_id.map(|place_id| PlaceTarget {
            place_id,
            job_id: self.job_id.clone(),
            teleport: self.teleport,
        })
    }

    /// Whether the current join provider can execute this launch.
    pub fn support(&self) -> JoinSupport {
        if self.place_id.is_none() {
            return JoinSupport::MissingPlaceId;
        }
        match self.request {
            LaunchRequestKind::Matchmaking | LaunchRequestKind::Job => JoinSupport::Ready,
            LaunchRequestKind::FollowUser => JoinSupport::FollowUserNeedsServer,
            LaunchRequestKind::PrivateServer => {
                if self.access_code.is_none() {
                    JoinSupport::LinkCodeNeedsResolution
                } else {
                    JoinSupport::PrivateServerUnsupported
                }
            }
            LaunchRequestKind::ReservedServer => JoinSupport::ReservedServerUnsupported,
        }
    }
}

impl fmt::Debug for JoinLaunch {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("JoinLaunch")
            .field("place_id", &self.place_id)
            .field("job_id", &self.job_id)
            .field(
                "access_code",
                &self.access_code.as_ref().map(|_| "<redacted>"),
            )
            .field("link_code", &self.link_code.as_ref().map(|_| "<redacted>"))
            .field("follow_user_id", &self.follow_user_id)
            .field(
                "launch_data",
                &self.launch_data.as_ref().map(|value| value.len()),
            )
            .field("browser_tracker_id", &self.browser_tracker_id)
            .field("join_attempt_id", &self.join_attempt_id)
            .field("join_attempt_origin", &self.join_attempt_origin)
            .field("locale", &self.locale)
            .field("game_locale", &self.game_locale)
            .field("channel", &self.channel)
            .field("launch_time_ms", &self.launch_time_ms)
            .field("launch_exp", &self.launch_exp)
            .field("teleport", &self.teleport)
            .field("request", &self.request)
            .field("game_info", &self.game_info.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

// ---------------------------------------------------------------------------
// URI parsing
// ---------------------------------------------------------------------------

/// Parses one launch URI.
pub fn parse(raw: &str) -> Result<LaunchAction, LaunchError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(LaunchError::EmptyUri);
    }
    if trimmed.len() > MAX_LAUNCH_URI_BYTES {
        return Err(LaunchError::TooLong);
    }
    if trimmed.bytes().any(|byte| byte < 0x20 || byte == 0x7f) {
        return Err(LaunchError::InvalidEncoding);
    }
    if starts_with_ignore_case(trimmed, "roblox-player:") {
        parse_player(&trimmed["roblox-player:".len()..])
    } else if starts_with_ignore_case(trimmed, "roblox:") {
        parse_deep_link(trimmed)
    } else {
        Err(LaunchError::UnknownScheme)
    }
}

fn starts_with_ignore_case(text: &str, prefix: &str) -> bool {
    text.get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

/// One parsed `roblox-player:` payload.
fn parse_player(payload: &str) -> Result<LaunchAction, LaunchError> {
    let Some(pairs) = payload.strip_prefix("1+") else {
        return Err(LaunchError::UnsupportedVersion);
    };
    let pairs = parse_plus_pairs(pairs)?;
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    for (key, value) in pairs {
        if map.insert(key.clone(), value).is_some() {
            return Err(LaunchError::DuplicateKey(leak_key(&key)));
        }
    }
    let launchmode = map
        .get("launchmode")
        .ok_or(LaunchError::MissingKey("launchmode"))?;
    match launchmode.to_ascii_lowercase().as_str() {
        "play" => parse_play(&map),
        "app" => Ok(LaunchAction::App(AppLaunch { deep_link: None })),
        "edit" | "plugin" | "build" => Err(LaunchError::StudioMode),
        _ => Err(LaunchError::UnknownLaunchMode),
    }
}

/// A static spelling for a duplicate key error.
///
/// Only keys the parser understands are reported by name; an extension key
/// reports `extension`. This keeps user text out of errors.
fn leak_key(key: &str) -> &'static str {
    match key {
        "launchmode" => "launchmode",
        "gameinfo" => "gameinfo",
        "launchtime" => "launchtime",
        "placelauncherurl" => "placelauncherurl",
        "browsertrackerid" => "browsertrackerid",
        "robloxlocale" => "robloxlocale",
        "gamelocale" => "gamelocale",
        "channel" => "channel",
        "launchexp" => "launchexp",
        _ => "extension",
    }
}

fn parse_play(map: &BTreeMap<String, String>) -> Result<LaunchAction, LaunchError> {
    let url = map
        .get("placelauncherurl")
        .ok_or(LaunchError::MissingKey("placelauncherurl"))?;
    let url = decode_outer_value(url)?;
    let launcher = PlaceLauncher::parse(&url)?;
    let game_info = match map.get("gameinfo") {
        Some(value) if !value.is_empty() && value != "0" => Some(
            AccountTicket::from_launch_bytes(value.as_bytes().to_vec()).map_err(|error| {
                if matches!(error, auth::TicketError::TicketTooLarge { .. }) {
                    LaunchError::TicketTooLarge
                } else {
                    LaunchError::InvalidTicket
                }
            })?,
        ),
        _ => None,
    };
    let launch_time_ms = match map.get("launchtime").map(String::as_str) {
        Some("") | None => None,
        Some(value) => Some(
            value
                .parse::<u64>()
                .map_err(|_| LaunchError::InvalidNumber("launchtime"))?,
        ),
    };
    let browser_tracker_id = match map.get("browsertrackerid").map(String::as_str) {
        Some("") | None => None,
        Some(value) => Some(
            value
                .parse::<i64>()
                .map_err(|_| LaunchError::InvalidNumber("browsertrackerid"))?,
        ),
    };
    let locale = optional_token(map.get("robloxlocale"), "robloxLocale")?;
    let game_locale = optional_token(map.get("gamelocale"), "gameLocale")?;
    let channel = optional_token(map.get("channel"), "channel")?;
    let launch_exp = optional_token(map.get("launchexp"), "LaunchExp")?;
    launcher.into_join(JoinContext {
        browser_tracker_id,
        locale,
        game_locale,
        channel,
        launch_time_ms,
        launch_exp,
        game_info,
    })
}

/// The top-level fields a `placelauncherurl` inherits from its URI.
struct JoinContext {
    browser_tracker_id: Option<i64>,
    locale: Option<String>,
    game_locale: Option<String>,
    channel: Option<String>,
    launch_time_ms: Option<u64>,
    launch_exp: Option<String>,
    game_info: Option<AccountTicket>,
}

/// Splits a `key:value+key:value` payload.
///
/// A `+` that is not followed by a plausible key continues the previous value.
/// That preserves the `+` characters of base64 tickets and form-encoded URLs
/// while keeping the stock key/value grammar.
fn parse_plus_pairs(input: &str) -> Result<Vec<(String, String)>, LaunchError> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for segment in input.split('+') {
        if segment.is_empty() {
            continue;
        }
        if let Some((key, value)) = segment.split_once(':')
            && plausible_key(key)
        {
            pairs.push((key.to_ascii_lowercase(), value.to_owned()));
            continue;
        }
        let Some(last) = pairs.last_mut() else {
            return Err(LaunchError::Malformed("the first token is not a key"));
        };
        last.1.push('+');
        last.1.push_str(segment);
    }
    if pairs.is_empty() {
        return Err(LaunchError::MissingKey("launchmode"));
    }
    // Duplicate detection happens after the merged values are decoded.
    let mut seen = BTreeMap::new();
    for (key, value) in &mut pairs {
        if seen.insert(key.clone(), ()).is_some() && KNOWN_PLAYER_KEYS.contains(&key.as_str()) {
            return Err(LaunchError::DuplicateKey(leak_key(key)));
        }
        *value = decode_outer_value(value)?;
    }
    Ok(pairs)
}

fn plausible_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= MAX_TOKEN_BYTES
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
}

fn decode_outer_value(value: &str) -> Result<String, LaunchError> {
    // A raw URL is already in its final form; decoding its `%25` escapes here
    // would double-decode the query in `parse_query`. An encoded URL
    // (`https%3A...`) and every non-URL value are decoded exactly once.
    if starts_with_ignore_case(value, "https:") {
        Ok(value.to_owned())
    } else {
        percent_decode(value, false)
    }
}

// ---------------------------------------------------------------------------
// Place-launcher URL
// ---------------------------------------------------------------------------

/// The query of one `placelauncherurl`.
struct PlaceLauncher {
    query: BTreeMap<String, String>,
}

impl PlaceLauncher {
    fn parse(raw: &str) -> Result<Self, LaunchError> {
        if !starts_with_ignore_case(raw, "https://") || raw.len() == 8 {
            return Err(LaunchError::InvalidUrl);
        }
        let rest = &raw[8..];
        if rest.contains('#') || rest.contains('@') {
            return Err(LaunchError::InvalidUrl);
        }
        let (authority_path, query) = match rest.split_once('?') {
            Some((head, query)) => (head, query),
            None => (rest, ""),
        };
        let (authority, path) = match authority_path.split_once('/') {
            Some((authority, path)) => (authority, path),
            None => (authority_path, ""),
        };
        let authority = authority.strip_suffix(":443").unwrap_or(authority);
        let host = authority.to_ascii_lowercase();
        if !LAUNCH_URL_HOSTS.contains(&host.as_str()) {
            return Err(LaunchError::HostNotAllowed);
        }
        let file = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
        if file != "placelauncher.ashx" {
            return Err(LaunchError::InvalidUrl);
        }
        Ok(Self {
            query: parse_query(query)?,
        })
    }

    fn into_join(self, context: JoinContext) -> Result<LaunchAction, LaunchError> {
        let request = self
            .query
            .get("request")
            .ok_or(LaunchError::MissingKey("request"))?;
        let request = match request.to_ascii_lowercase().as_str() {
            "requestgame" => LaunchRequestKind::Matchmaking,
            "requestgamejob" => LaunchRequestKind::Job,
            "requestfollowuser" => LaunchRequestKind::FollowUser,
            "requestprivategame" => LaunchRequestKind::PrivateServer,
            "requestreservedgame" => LaunchRequestKind::ReservedServer,
            _ => return Err(LaunchError::UnsupportedRequest),
        };
        let place_id = match self.query.get("placeid") {
            Some(value) => Some(validate_place_id(value)?),
            None => None,
        };
        if place_id.is_none() && request != LaunchRequestKind::FollowUser {
            return Err(LaunchError::MissingKey("placeId"));
        }
        let job_id = self
            .query
            .get("gameid")
            .map(|value| JobId::new(value.as_str()).map_err(|_| LaunchError::InvalidJobId))
            .transpose()?;
        if request == LaunchRequestKind::Job && job_id.is_none() {
            return Err(LaunchError::MissingKey("gameId"));
        }
        let follow_user_id = match self.query.get("userid") {
            Some(value) => Some(validate_positive(value, "userId")?),
            None => None,
        };
        if request == LaunchRequestKind::FollowUser && follow_user_id.is_none() {
            return Err(LaunchError::MissingKey("userId"));
        }
        let access_code = match self.query.get("accesscode") {
            Some(value) => Some(Zeroizing::new(validate_server_code(value, "accessCode")?)),
            None => match self.query.get("reservedserveraccesscode") {
                Some(value) => Some(Zeroizing::new(validate_server_code(
                    value,
                    "reservedServerAccessCode",
                )?)),
                None => None,
            },
        };
        let link_code = self
            .query
            .get("linkcode")
            .map(|value| validate_server_code(value, "linkCode").map(Zeroizing::new))
            .transpose()?;
        if request == LaunchRequestKind::PrivateServer
            && access_code.is_none()
            && link_code.is_none()
        {
            return Err(LaunchError::MissingKey("accessCode"));
        }
        if request == LaunchRequestKind::ReservedServer && access_code.is_none() {
            return Err(LaunchError::MissingKey("accessCode"));
        }
        let launch_data = match self.query.get("launchdata") {
            Some(value) => Some(validate_launch_data(value)?),
            None => None,
        };
        let query_tracker = match self.query.get("browsertrackerid") {
            Some(value) => Some(
                value
                    .parse::<i64>()
                    .map_err(|_| LaunchError::InvalidNumber("browserTrackerId"))?,
            ),
            None => None,
        };
        let join_attempt_id = match self.query.get("joinattemptid") {
            Some(value) => Some(validate_token(value, "joinAttemptId")?),
            None => None,
        };
        let join_attempt_origin = match self.query.get("joinattemptorigin") {
            Some(value) => Some(validate_token(value, "joinAttemptOrigin")?),
            None => None,
        };
        let teleport = request == LaunchRequestKind::ReservedServer
            || match self
                .query
                .get("isteleport")
                .or_else(|| self.query.get("teleport"))
            {
                Some(value) => parse_bool(value)?,
                None => false,
            };
        Ok(LaunchAction::Join(Box::new(JoinLaunch {
            place_id,
            job_id,
            access_code,
            link_code,
            follow_user_id,
            launch_data,
            browser_tracker_id: context.browser_tracker_id.or(query_tracker),
            join_attempt_id,
            join_attempt_origin,
            locale: context.locale,
            game_locale: context.game_locale,
            channel: context.channel,
            launch_time_ms: context.launch_time_ms,
            launch_exp: context.launch_exp,
            teleport,
            request,
            game_info: context.game_info,
        })))
    }
}

// ---------------------------------------------------------------------------
// Deep links
// ---------------------------------------------------------------------------

fn parse_deep_link(raw: &str) -> Result<LaunchAction, LaunchError> {
    let rest = &raw["roblox:".len()..];
    let rest = rest.strip_prefix("//").unwrap_or(rest);
    if rest.contains('#') {
        return Err(LaunchError::InvalidUrl);
    }
    let (head, query) = match rest.split_once('?') {
        Some((head, query)) => (head, query),
        None => (rest, ""),
    };
    let route = head.to_ascii_lowercase();
    if route == "experiences/start" || route == "experiences/start/" {
        return parse_experiences_start(query);
    }
    if route.starts_with("placeid=") {
        let combined = rest.replacen('?', "&", 1);
        return parse_experiences_start(&combined);
    }
    Ok(LaunchAction::App(AppLaunch {
        deep_link: Some(normalize_deep_link(raw)?),
    }))
}

fn normalize_deep_link(raw: &str) -> Result<String, LaunchError> {
    let rest = &raw["roblox:".len()..];
    let rest = rest.strip_prefix("//").unwrap_or(rest);
    Ok(format!("roblox://{rest}"))
}

fn parse_experiences_start(query: &str) -> Result<LaunchAction, LaunchError> {
    let query = parse_query(query)?;
    let place_id = match query.get("placeid") {
        Some(value) => Some(validate_place_id(value)?),
        None => None,
    };
    let follow_user_id = match query.get("userid") {
        Some(value) => Some(validate_positive(value, "userId")?),
        None => None,
    };
    if place_id.is_none() && follow_user_id.is_none() {
        return Err(LaunchError::MissingKey("placeId"));
    }
    let job_id = query
        .get("gameinstanceid")
        .or_else(|| query.get("gameid"))
        .map(|value| JobId::new(value.as_str()).map_err(|_| LaunchError::InvalidJobId))
        .transpose()?;
    let reserved = query.get("reservedserveraccesscode");
    let access_code = match query.get("accesscode").or(reserved) {
        Some(value) => Some(Zeroizing::new(validate_server_code(value, "accessCode")?)),
        None => None,
    };
    let link_code = query
        .get("linkcode")
        .map(|value| validate_server_code(value, "linkCode").map(Zeroizing::new))
        .transpose()?;
    let launch_data = match query.get("launchdata") {
        Some(value) => Some(validate_launch_data(value)?),
        None => None,
    };
    let browser_tracker_id = query
        .get("browsertrackerid")
        .map(|value| {
            value
                .parse::<i64>()
                .map_err(|_| LaunchError::InvalidNumber("browserTrackerId"))
        })
        .transpose()?;
    let join_attempt_id = match query.get("joinattemptid") {
        Some(value) => Some(validate_token(value, "joinAttemptId")?),
        None => None,
    };
    let join_attempt_origin = match query.get("joinattemptorigin") {
        Some(value) => Some(validate_token(value, "joinAttemptOrigin")?),
        None => None,
    };
    let request = if reserved.is_some() {
        LaunchRequestKind::ReservedServer
    } else if follow_user_id.is_some() {
        LaunchRequestKind::FollowUser
    } else if access_code.is_some() || link_code.is_some() {
        LaunchRequestKind::PrivateServer
    } else if job_id.is_some() {
        LaunchRequestKind::Job
    } else {
        LaunchRequestKind::Matchmaking
    };
    let teleport = request == LaunchRequestKind::ReservedServer
        || match query.get("isteleport") {
            Some(value) => parse_bool(value)?,
            None => false,
        };
    Ok(LaunchAction::Join(Box::new(JoinLaunch {
        place_id,
        job_id,
        access_code,
        link_code,
        follow_user_id,
        launch_data,
        browser_tracker_id,
        join_attempt_id,
        join_attempt_origin,
        locale: None,
        game_locale: None,
        channel: None,
        launch_time_ms: None,
        launch_exp: None,
        teleport,
        request,
        game_info: None,
    })))
}

// ---------------------------------------------------------------------------
// Value validation
// ---------------------------------------------------------------------------

fn validate_place_id(value: &str) -> Result<i64, LaunchError> {
    validate_positive(value, "placeId")
}

fn validate_positive(value: &str, field: &'static str) -> Result<i64, LaunchError> {
    let parsed = value
        .parse::<i64>()
        .map_err(|_| LaunchError::InvalidNumber(field))?;
    if parsed <= 0 {
        return Err(LaunchError::InvalidNumber(field));
    }
    Ok(parsed)
}

fn validate_server_code(value: &str, field: &'static str) -> Result<String, LaunchError> {
    if value.is_empty()
        || value.len() > MAX_SERVER_CODE_BYTES
        || value
            .bytes()
            .any(|byte| !byte.is_ascii_graphic() || matches!(byte, b'"' | b'\\' | b';'))
    {
        return Err(LaunchError::Malformed(field));
    }
    Ok(value.to_owned())
}

/// An optional token: an empty value is absent, as the website writes
/// `+channel:` for the default channel.
fn optional_token(
    value: Option<&String>,
    field: &'static str,
) -> Result<Option<String>, LaunchError> {
    match value.map(String::as_str) {
        Some("") | None => Ok(None),
        Some(value) => validate_token(value, field).map(Some),
    }
}

fn validate_token(value: &str, field: &'static str) -> Result<String, LaunchError> {
    if value.is_empty()
        || value.len() > MAX_TOKEN_BYTES
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b'/'))
    {
        return Err(LaunchError::Malformed(field));
    }
    Ok(value.to_owned())
}

fn validate_launch_data(value: &str) -> Result<String, LaunchError> {
    if value.len() > MAX_LAUNCH_DATA_BYTES {
        return Err(LaunchError::LaunchDataTooLong);
    }
    if value.chars().any(|character| character.is_control()) {
        return Err(LaunchError::Malformed("launchData"));
    }
    Ok(value.to_owned())
}

fn parse_bool(value: &str) -> Result<bool, LaunchError> {
    match value.to_ascii_lowercase().as_str() {
        "" | "0" | "false" | "no" | "off" => Ok(false),
        "1" | "true" | "yes" | "on" => Ok(true),
        _ => Err(LaunchError::InvalidNumber("isTeleport")),
    }
}

/// Parses a `&`-separated query into decoded keys and values.
///
/// A duplicate key is rejected: the launch URI is machine generated and a
/// duplicate could be used to smuggle a different target past a reader.
fn parse_query(query: &str) -> Result<BTreeMap<String, String>, LaunchError> {
    let mut map = BTreeMap::new();
    for segment in query.split('&') {
        if segment.is_empty() {
            continue;
        }
        let (key, value) = match segment.split_once('=') {
            Some((key, value)) => (key, value),
            None => (segment, ""),
        };
        let key = percent_decode(key, true)?.to_ascii_lowercase();
        if key.is_empty() {
            return Err(LaunchError::Malformed("empty query key"));
        }
        let value = percent_decode(value, true)?;
        if map.insert(key, value).is_some() {
            return Err(LaunchError::Malformed("duplicate query key"));
        }
    }
    Ok(map)
}

/// Decodes `%XX` escapes. When `plus_as_space` is set, `+` becomes a space,
/// as in a form-encoded query value.
fn percent_decode(input: &str, plus_as_space: bool) -> Result<String, LaunchError> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' => {
                if index + 2 >= bytes.len() {
                    return Err(LaunchError::InvalidEncoding);
                }
                let high = hex_digit(bytes[index + 1])?;
                let low = hex_digit(bytes[index + 2])?;
                out.push(high << 4 | low);
                index += 3;
            }
            b'+' if plus_as_space => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| LaunchError::InvalidEncoding)
}

fn hex_digit(byte: u8) -> Result<u8, LaunchError> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(LaunchError::InvalidEncoding),
    }
}

// ---------------------------------------------------------------------------
// Launch plan
// ---------------------------------------------------------------------------

/// Writes the redacted launch plan.
///
/// The output never includes the launch ticket, private-server codes or the
/// custom launch data; it reports whether they are present and how large the
/// launch data is.
pub fn write_plan(action: &LaunchAction, out: &mut dyn Write) -> io::Result<()> {
    match action {
        LaunchAction::Join(join) => {
            writeln!(out, "launch: join")?;
            writeln!(out, "  request: {}", join.request)?;
            match join.place_id {
                Some(place_id) => writeln!(out, "  place_id: {place_id}")?,
                None => writeln!(out, "  place_id: none")?,
            }
            writeln!(
                out,
                "  job_id: {}",
                if join.job_id.is_some() {
                    "present"
                } else {
                    "none"
                }
            )?;
            writeln!(
                out,
                "  access_code: {}",
                if join.access_code.is_some() {
                    "present"
                } else {
                    "none"
                }
            )?;
            writeln!(
                out,
                "  link_code: {}",
                if join.link_code.is_some() {
                    "present"
                } else {
                    "none"
                }
            )?;
            match join.follow_user_id {
                Some(user_id) => writeln!(out, "  follow_user_id: {user_id}")?,
                None => writeln!(out, "  follow_user_id: none")?,
            }
            match &join.launch_data {
                Some(value) => writeln!(out, "  launch_data: {} bytes", value.len())?,
                None => writeln!(out, "  launch_data: none")?,
            }
            match join.browser_tracker_id {
                Some(tracker) => writeln!(out, "  browser_tracker_id: {tracker}")?,
                None => writeln!(out, "  browser_tracker_id: none")?,
            }
            writeln!(out, "  teleport: {}", join.teleport)?;
            match &join.locale {
                Some(locale) => writeln!(out, "  locale: {locale}")?,
                None => writeln!(out, "  locale: none")?,
            }
            match &join.game_locale {
                Some(locale) => writeln!(out, "  game_locale: {locale}")?,
                None => writeln!(out, "  game_locale: none")?,
            }
            match &join.channel {
                Some(channel) => writeln!(out, "  channel: {channel}")?,
                None => writeln!(out, "  channel: none")?,
            }
            match join.launch_time_ms {
                Some(time) => writeln!(out, "  launch_time_ms: {time}")?,
                None => writeln!(out, "  launch_time_ms: none")?,
            }
            match &join.launch_exp {
                Some(value) => writeln!(out, "  launch_exp: {value}")?,
                None => writeln!(out, "  launch_exp: none")?,
            }
            writeln!(
                out,
                "  gameinfo: {}",
                if join.game_info.is_some() {
                    "present"
                } else {
                    "none"
                }
            )?;
            writeln!(out, "  support: {}", join.support())?;
        }
        LaunchAction::App(app) => {
            writeln!(out, "launch: app")?;
            match &app.deep_link {
                Some(link) => {
                    let path = link.split('?').next().unwrap_or(link);
                    writeln!(out, "  deep_link: {path}")?;
                }
                None => writeln!(out, "  deep_link: none")?,
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Command line
// ---------------------------------------------------------------------------

const HELP: &str = "\
rustblox player launch: handle a roblox-player: launch URI or deep link

Usage:
  player launch <URI> [options]
  player launch --help

The URI is one the operating system hands to the protocol handler:
  roblox-player:1+launchmode:play+gameinfo:<ticket>+...
  roblox-player:1+launchmode:app
  roblox://experiences/start?placeId=<id>&...
  roblox://navigation/<route>?...
A second launch is forwarded to the rustblox instance that already runs.

Launch options:
  --headless         Run the client offscreen; do not open a window
  --frames <N>       Headless frames (join default 60; app default 600)
  --dt <SECONDS>     Headless timestep (default 1/60)
  --credential-file <FILE>  Web session for the place join
                     (default: RUSTBLOX_ROBLOX_COOKIE)
  --dry-run          Parse the URI and print the redacted plan, then exit
  --foreground       Run in this process instead of supervising (internal)

Content options:
  --content-dir <DIR>  Local content directory (default <asset cache>/content)
  --fetch-assets <on|off>  Fetch public assets (default on)
  --asset-cache-dir <DIR>  Asset cache (default rbx-assets-cache)
  --content-packages <on|off>  Fetch client content packages (default on)
  --content-cache-dir <DIR>  Client package cache (default rbx-corescripts-cache)
  --client-version-upload <HASH>  Override the pinned client deploy hash
  --locale <ID>      Client locale (default en-us)
  --fflag <NAME=VALUE>  Override one fast flag (repeatable)

Window options:
  --width <PIXELS>   Window client width (default 1280)
  --height <PIXELS>  Window client height (default 720)
  --fps-cap <N>      Frames per second cap; 0 disables the cap (default 60)
  --mute             Mute the system audio output

App headless options (accepted for a roblox:// app deep link):
  --size <WxH>       Offscreen render size in pixels (default 1280x720)
  --input-script <FILE>  Scripted input timeline; text or JSON
  --capture <FRAME>:<PATH.png>  Capture one frame; repeatable
  --capture-every <N>  Capture frames 0, N, 2N, ...
  --capture-dir <DIR>  Directory for interval and mark captures
  --capture-on-input-mark  Capture at each `mark` line in the input script
  --until-input-done Run through the last frame named by the input script
  --profile-frames   Print a per-frame phase timing table
  -h, --help         Print this help
";

/// The `player launch` options.
struct Options {
    uri: String,
    headless: bool,
    frames: Option<u64>,
    dt: Option<f64>,
    credential_file: Option<PathBuf>,
    dry_run: bool,
    foreground: bool,
    width: u32,
    height: u32,
    fps_cap: u32,
    mute: bool,
    content_dir: Option<PathBuf>,
    fetch_assets: bool,
    asset_cache_dir: PathBuf,
    content_packages: bool,
    content_cache_dir: PathBuf,
    client_version_upload: Option<String>,
    locale: Option<String>,
    flags: Vec<(String, String)>,
    size: (u32, u32),
    size_set: bool,
    captures: Vec<HeadlessCapture>,
    capture_every: Option<u64>,
    capture_dir: Option<PathBuf>,
    capture_on_input_mark: bool,
    input_script: Option<PathBuf>,
    until_input_done: bool,
    profile_frames: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            uri: String::new(),
            headless: false,
            frames: None,
            dt: None,
            credential_file: None,
            dry_run: false,
            foreground: false,
            width: 1280,
            height: 720,
            fps_cap: 60,
            mute: false,
            content_dir: None,
            fetch_assets: true,
            asset_cache_dir: PathBuf::from("rbx-assets-cache"),
            content_packages: true,
            content_cache_dir: PathBuf::from("rbx-corescripts-cache"),
            client_version_upload: None,
            locale: None,
            flags: Vec::new(),
            size: (1280, 720),
            size_set: false,
            captures: Vec::new(),
            capture_every: None,
            capture_dir: None,
            capture_on_input_mark: false,
            input_script: None,
            until_input_done: false,
            profile_frames: false,
        }
    }
}

/// Runs `player launch`.
pub fn run(
    args: &[OsString],
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<ExitCode, String> {
    if args.iter().any(|argument| {
        argument
            .to_str()
            .is_some_and(|text| text == "-h" || text == "--help")
    }) {
        stdout
            .write_all(HELP.as_bytes())
            .map_err(|error| error.to_string())?;
        return Ok(ExitCode::SUCCESS);
    }
    let options = parse_options(args)?;
    let action = parse(&options.uri).map_err(|error| error.to_string())?;
    validate_launch_options(&action, &options)?;
    if options.dry_run {
        write_plan(&action, stdout).map_err(|error| error.to_string())?;
        return Ok(ExitCode::SUCCESS);
    }
    if options.foreground {
        return execute(action, &options, stdout, stderr);
    }
    supervise(action, &options, stdout, stderr)
}

/// Rejects options only the app headless renderer understands for a live join.
fn validate_launch_options(action: &LaunchAction, options: &Options) -> Result<(), String> {
    if matches!(action, LaunchAction::Join(_))
        && (options.size_set
            || !options.captures.is_empty()
            || options.capture_every.is_some()
            || options.capture_dir.is_some()
            || options.capture_on_input_mark
            || options.input_script.is_some()
            || options.until_input_done
            || options.profile_frames)
    {
        return Err(
            "frame captures, input scripts and --size are app options; a live launch cannot use them"
                .to_owned(),
        );
    }
    Ok(())
}

fn parse_options(args: &[OsString]) -> Result<Options, String> {
    let mut options = Options::default();
    let mut args = args.iter();
    while let Some(argument) = args.next() {
        let Some(text) = argument.to_str() else {
            return Err("launch options must be valid UTF-8".to_owned());
        };
        if text == "-h" || text == "--help" {
            return Err("help is handled before parsing".to_owned());
        }
        if !text.starts_with('-') {
            if !options.uri.is_empty() {
                return Err("launch takes exactly one URI".to_owned());
            }
            options.uri = text.to_owned();
            continue;
        }
        let (name, inline) = match text.split_once('=') {
            Some((name, value)) => (name, Some(value.to_owned())),
            None => (text, None),
        };
        let mut value = |flag: &str| -> Result<String, String> {
            if let Some(value) = inline.clone() {
                return Ok(value);
            }
            let Some(next) = args.next() else {
                return Err(format!("{flag} needs a value"));
            };
            next.to_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("{flag} must be valid UTF-8"))
        };
        match name {
            "--headless" => options.headless = true,
            "--frames" => {
                options.frames = Some(
                    value("--frames")?
                        .parse()
                        .map_err(|_| "--frames expects a non-negative integer".to_owned())?,
                );
            }
            "--dt" => {
                options.dt = Some(
                    value("--dt")?
                        .parse()
                        .map_err(|_| "--dt expects a positive number".to_owned())?,
                );
            }
            "--credential-file" => {
                options.credential_file = Some(PathBuf::from(value("--credential-file")?));
            }
            "--dry-run" => options.dry_run = true,
            "--foreground" => options.foreground = true,
            "--width" => options.width = positive(&value("--width")?, "--width")?,
            "--height" => options.height = positive(&value("--height")?, "--height")?,
            "--fps-cap" => {
                options.fps_cap = value("--fps-cap")?
                    .parse()
                    .map_err(|_| "--fps-cap expects a non-negative integer".to_owned())?;
            }
            "--mute" => options.mute = true,
            "--content-dir" => options.content_dir = Some(PathBuf::from(value("--content-dir")?)),
            "--fetch-assets" => options.fetch_assets = on_off(&value("--fetch-assets")?)?,
            "--asset-cache-dir" => {
                options.asset_cache_dir = PathBuf::from(value("--asset-cache-dir")?);
            }
            "--content-packages" => {
                options.content_packages = on_off(&value("--content-packages")?)?;
            }
            "--content-cache-dir" => {
                options.content_cache_dir = PathBuf::from(value("--content-cache-dir")?);
            }
            "--client-version-upload" => {
                let upload = value("--client-version-upload")?;
                ClientVersion::from_upload(&upload).map_err(|error| error.to_string())?;
                options.client_version_upload = Some(upload);
            }
            "--locale" => options.locale = Some(value("--locale")?),
            "--fflag" => {
                let pair = value("--fflag")?;
                let (flag, value) = pair
                    .split_once('=')
                    .ok_or_else(|| "--fflag expects NAME=VALUE".to_owned())?;
                options.flags.push((flag.to_owned(), value.to_owned()));
            }
            "--size" => {
                options.size = size(&value("--size")?)?;
                options.size_set = true;
            }
            "--input-script" => {
                options.input_script = Some(PathBuf::from(value("--input-script")?))
            }
            "--capture" => options.captures.push(capture(&value("--capture")?)?),
            "--capture-every" => {
                options.capture_every = Some(
                    value("--capture-every")?
                        .parse()
                        .map_err(|_| "--capture-every expects a positive integer".to_owned())?,
                );
            }
            "--capture-dir" => options.capture_dir = Some(PathBuf::from(value("--capture-dir")?)),
            "--capture-on-input-mark" => options.capture_on_input_mark = true,
            "--until-input-done" => options.until_input_done = true,
            "--profile-frames" => options.profile_frames = true,
            other => return Err(format!("unknown launch option `{other}`")),
        }
    }
    if options.uri.is_empty() {
        return Err("missing launch URI".to_owned());
    }
    if !options.headless
        && (options.frames.is_some()
            || options.dt.is_some()
            || !options.captures.is_empty()
            || options.capture_every.is_some()
            || options.capture_dir.is_some()
            || options.capture_on_input_mark
            || options.input_script.is_some()
            || options.until_input_done)
    {
        return Err("headless-only options require --headless".to_owned());
    }
    if options.dt.is_some_and(|dt| !dt.is_finite() || dt <= 0.0) {
        return Err("--dt expects a finite positive number".to_owned());
    }
    if options.capture_every == Some(0) {
        return Err("--capture-every requires a positive interval".to_owned());
    }
    if options.capture_on_input_mark && options.input_script.is_none() {
        return Err("--capture-on-input-mark requires --input-script".to_owned());
    }
    if options.until_input_done && options.input_script.is_none() {
        return Err("--until-input-done requires --input-script".to_owned());
    }
    Ok(options)
}

fn positive(value: &str, flag: &str) -> Result<u32, String> {
    let parsed: u32 = value
        .parse()
        .map_err(|_| format!("{flag} expects a positive integer"))?;
    if parsed == 0 {
        return Err(format!("{flag} expects a positive integer"));
    }
    Ok(parsed)
}

fn on_off(value: &str) -> Result<bool, String> {
    match value.to_ascii_lowercase().as_str() {
        "on" | "true" | "yes" | "1" => Ok(true),
        "off" | "false" | "no" | "0" => Ok(false),
        _ => Err(format!("expected on or off, got `{value}`")),
    }
}

fn size(value: &str) -> Result<(u32, u32), String> {
    let Some((width, height)) = value.split_once('x') else {
        return Err("--size expects WxH".to_owned());
    };
    Ok((positive(width, "--size")?, positive(height, "--size")?))
}

fn capture(value: &str) -> Result<HeadlessCapture, String> {
    let Some((frame, path)) = value.split_once(':') else {
        return Err("--capture expects FRAME:PATH.png".to_owned());
    };
    let frame: u64 = frame
        .parse()
        .map_err(|_| "--capture expects a frame number".to_owned())?;
    if path.is_empty() {
        return Err("--capture needs a destination path".to_owned());
    }
    Ok(HeadlessCapture {
        frame,
        path: PathBuf::from(path),
    })
}

impl Options {
    /// The flags a supervised child or the app shell inherits.
    fn forwarded(&self) -> Vec<OsString> {
        let mut args = Vec::new();
        if self.headless {
            push_arg(&mut args, "--headless");
        }
        if let Some(frames) = self.frames {
            push_value(&mut args, "--frames", frames.to_string());
        }
        if let Some(dt) = self.dt {
            push_value(&mut args, "--dt", format!("{dt}"));
        }
        if let Some(path) = &self.credential_file {
            args.push(OsString::from("--credential-file"));
            args.push(path.clone().into_os_string());
        }
        push_value(&mut args, "--width", self.width.to_string());
        push_value(&mut args, "--height", self.height.to_string());
        push_value(&mut args, "--fps-cap", self.fps_cap.to_string());
        if self.mute {
            push_arg(&mut args, "--mute");
        }
        if let Some(path) = &self.content_dir {
            args.push(OsString::from("--content-dir"));
            args.push(path.clone().into_os_string());
        }
        push_value(
            &mut args,
            "--fetch-assets",
            on_off_string(self.fetch_assets),
        );
        args.push(OsString::from("--asset-cache-dir"));
        args.push(self.asset_cache_dir.clone().into_os_string());
        push_value(
            &mut args,
            "--content-packages",
            on_off_string(self.content_packages),
        );
        args.push(OsString::from("--content-cache-dir"));
        args.push(self.content_cache_dir.clone().into_os_string());
        if let Some(upload) = &self.client_version_upload {
            push_value(&mut args, "--client-version-upload", upload.clone());
        }
        if let Some(locale) = &self.locale {
            push_value(&mut args, "--locale", locale.clone());
        }
        for (flag, value) in &self.flags {
            push_value(&mut args, "--fflag", format!("{flag}={value}"));
        }
        if self.headless {
            push_value(
                &mut args,
                "--size",
                format!("{}x{}", self.size.0, self.size.1),
            );
            if let Some(path) = &self.input_script {
                args.push(OsString::from("--input-script"));
                args.push(path.clone().into_os_string());
            }
            for capture in &self.captures {
                push_value(
                    &mut args,
                    "--capture",
                    format!("{}:{}", capture.frame, capture.path.display()),
                );
            }
            if let Some(every) = self.capture_every {
                push_value(&mut args, "--capture-every", every.to_string());
            }
            if let Some(path) = &self.capture_dir {
                args.push(OsString::from("--capture-dir"));
                args.push(path.clone().into_os_string());
            }
            if self.capture_on_input_mark {
                push_arg(&mut args, "--capture-on-input-mark");
            }
            if self.until_input_done {
                push_arg(&mut args, "--until-input-done");
            }
            if self.profile_frames {
                push_arg(&mut args, "--profile-frames");
            }
        }
        args
    }

    /// The argument vector a supervised child runs.
    fn child_args(&self, uri: &str) -> Vec<OsString> {
        let mut args = vec![
            OsString::from("launch"),
            OsString::from(uri),
            OsString::from("--foreground"),
        ];
        args.extend(self.forwarded());
        args
    }

    /// The argument vector the app shell runs for an app deep link.
    fn app_args(&self, deep_link: Option<&str>) -> Vec<OsString> {
        let mut args = Vec::new();
        if let Some(link) = deep_link {
            args.push(OsString::from("--deep-link"));
            args.push(OsString::from(link));
        }
        args.extend(self.forwarded());
        args
    }
}

fn push_arg(args: &mut Vec<OsString>, name: &str) {
    args.push(OsString::from(name));
}

fn push_value(args: &mut Vec<OsString>, name: &str, value: String) {
    args.push(OsString::from(name));
    args.push(OsString::from(value));
}

fn on_off_string(value: bool) -> String {
    if value {
        "on".to_owned()
    } else {
        "off".to_owned()
    }
}

// ---------------------------------------------------------------------------
// Launch ticket redemption
// ---------------------------------------------------------------------------

/// The user agent the stock player sends on the web join routes.
pub const LAUNCH_USER_AGENT: &str = "Roblox/WinInet";

/// The endpoint that turns one account authentication ticket into a session.
const REDEEM_URL: &str = "https://auth.roblox.com/v1/authentication-ticket/redeem";

/// The custom header the redeem route requires.
const NEGOTIATION_HEADER: &str = "RBXAuthenticationNegotiation";

/// A failure while redeeming a launch URI's authentication ticket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedeemError {
    /// The ticket is not valid UTF-8 or cannot be sent as JSON.
    MalformedTicket,
    /// The service rejected the ticket as missing, expired or already used.
    Unauthenticated,
    /// The CSRF token was rejected after the one allowed retry.
    CsrfRejected,
    /// The route requires `RBXAuthenticationNegotiation`.
    MissingNegotiationHeader,
    /// The service asked us to slow down.
    RateLimited {
        /// The HTTP status.
        status: u16,
    },
    /// The service returned a terminal status.
    Rejected {
        /// The HTTP status.
        status: u16,
    },
    /// A transient service failure.
    Transient {
        /// The HTTP status.
        status: u16,
    },
    /// A success response did not carry a session cookie.
    MalformedResponse,
    /// A TLS, DNS or socket failure.
    Network,
}

impl fmt::Display for RedeemError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MalformedTicket => formatter.write_str("the launch ticket is not a JSON string"),
            Self::Unauthenticated => {
                formatter.write_str("the launch ticket was rejected (expired, used or invalid)")
            }
            Self::CsrfRejected => formatter.write_str("the CSRF token was rejected"),
            Self::MissingNegotiationHeader => {
                formatter.write_str("the redeem route requires RBXAuthenticationNegotiation")
            }
            Self::RateLimited { status } => write!(formatter, "rate limited (HTTP {status})"),
            Self::Rejected { status } => {
                write!(formatter, "the redeem request was rejected (HTTP {status})")
            }
            Self::Transient { status } => {
                write!(formatter, "the redeem service failed (HTTP {status})")
            }
            Self::MalformedResponse => {
                formatter.write_str("the redeem response did not carry a session cookie")
            }
            Self::Network => formatter.write_str("the redeem request failed"),
        }
    }
}

impl std::error::Error for RedeemError {}

/// One request to the injectable redeem exchange.
struct RedeemRequest {
    headers: Vec<(String, String)>,
    body: Zeroizing<Vec<u8>>,
}

impl RedeemRequest {
    fn new(body: Zeroizing<Vec<u8>>) -> Self {
        Self {
            headers: Vec::new(),
            body,
        }
    }

    fn header(&mut self, name: &str, value: &str) {
        self.headers.push((name.to_owned(), value.to_owned()));
    }
}

impl fmt::Debug for RedeemRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RedeemRequest")
            .field("headers", &self.headers.len())
            .field("body_len", &self.body.len())
            .finish()
    }
}

impl Drop for RedeemRequest {
    fn drop(&mut self) {
        for (_, value) in &mut self.headers {
            zeroize::Zeroize::zeroize(value);
        }
    }
}

/// One response from the injectable redeem exchange.
struct RedeemResponse {
    status: u16,
    headers: Vec<(String, String)>,
    body: Zeroizing<Vec<u8>>,
}

impl RedeemResponse {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.headers
            .iter()
            .filter(move |(header, _)| header.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

impl fmt::Debug for RedeemResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RedeemResponse")
            .field("status", &self.status)
            .field("headers", &self.headers.len())
            .field("body_len", &self.body.len())
            .finish()
    }
}

impl Drop for RedeemResponse {
    fn drop(&mut self) {
        for (_, value) in &mut self.headers {
            zeroize::Zeroize::zeroize(value);
        }
    }
}

/// The socket boundary of one ticket redemption.
trait RedeemExchange {
    fn execute(&mut self, request: RedeemRequest) -> Result<RedeemResponse, RedeemError>;
}

/// The production `ureq` exchange.
struct UreqRedeemExchange {
    agent: ureq::Agent,
}

impl UreqRedeemExchange {
    fn new() -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(auth::CONNECT_TIMEOUT)
            .timeout(auth::REQUEST_TIMEOUT)
            .redirects(0)
            .build();
        Self { agent }
    }
}

impl RedeemExchange for UreqRedeemExchange {
    fn execute(&mut self, request: RedeemRequest) -> Result<RedeemResponse, RedeemError> {
        let mut call = self.agent.post(REDEEM_URL);
        for (name, value) in &request.headers {
            call = call.set(name, value);
        }
        let response = match call.send_bytes(&request.body) {
            Ok(response) => response,
            Err(ureq::Error::Status(_, response)) => response,
            Err(_) => return Err(RedeemError::Network),
        };
        let status = response.status();
        let mut names = Vec::new();
        for name in response.headers_names() {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        let mut headers = Vec::new();
        for name in names {
            for value in response.all(&name) {
                headers.push((name.clone(), value.to_owned()));
            }
        }
        let mut body = Vec::new();
        let reader = response.into_reader();
        reader
            .take(auth::JSON_BODY_MAX_BYTES.saturating_add(1) as u64)
            .read_to_end(&mut body)
            .map_err(|_| RedeemError::Network)?;
        if body.len() > auth::JSON_BODY_MAX_BYTES {
            return Err(RedeemError::MalformedResponse);
        }
        Ok(RedeemResponse {
            status,
            headers,
            body: Zeroizing::new(body),
        })
    }
}

/// Redeems one launch URI authentication ticket for an in-memory session.
///
/// The session exists only to acquire the place ticket of this run; it is
/// never written, logged or reused. A rejected ticket is terminal.
pub fn redeem_account_ticket(ticket: &AccountTicket) -> Result<SessionCredential, RedeemError> {
    let mut exchange = UreqRedeemExchange::new();
    redeem_with(&mut exchange, ticket)
}

fn redeem_with(
    exchange: &mut dyn RedeemExchange,
    ticket: &AccountTicket,
) -> Result<SessionCredential, RedeemError> {
    let ticket_text =
        std::str::from_utf8(ticket.as_bytes()).map_err(|_| RedeemError::MalformedTicket)?;
    let body = serde_json::json!({ "authenticationTicket": ticket_text });
    let body = serde_json::to_vec(&body).map_err(|_| RedeemError::MalformedTicket)?;
    let body = Zeroizing::new(body);
    let mut csrf: Option<Zeroizing<String>> = None;
    loop {
        let mut request = build_redeem_request(&body);
        if let Some(token) = &csrf {
            request.header("X-CSRF-TOKEN", token.as_str());
        }
        let response = exchange.execute(request)?;
        match response.status {
            200 => return extract_session_cookie(&response),
            403 => {
                if let Some(token) = response.header("x-csrf-token")
                    && csrf.is_none()
                {
                    let mut token = token.to_owned();
                    if token.len() > 4096 {
                        zeroize::Zeroize::zeroize(&mut token);
                        return Err(RedeemError::CsrfRejected);
                    }
                    csrf = Some(Zeroizing::new(token));
                    continue;
                }
                if let Some(code) = error_code(&response.body)
                    && matches!(code, 3 | 4)
                {
                    return Err(RedeemError::Unauthenticated);
                }
                return Err(if csrf.is_some() {
                    RedeemError::CsrfRejected
                } else {
                    RedeemError::Unauthenticated
                });
            }
            400 => {
                if error_code(&response.body) == Some(1) {
                    return Err(RedeemError::MissingNegotiationHeader);
                }
                return Err(RedeemError::Rejected { status: 400 });
            }
            401 => return Err(RedeemError::Unauthenticated),
            429 => return Err(RedeemError::RateLimited { status: 429 }),
            500..=599 => {
                return Err(RedeemError::Transient {
                    status: response.status,
                });
            }
            status => return Err(RedeemError::Rejected { status }),
        }
    }
}

fn build_redeem_request(body: &Zeroizing<Vec<u8>>) -> RedeemRequest {
    let mut request = RedeemRequest::new(Zeroizing::new(body.to_vec()));
    request.header("Content-Type", "application/json");
    request.header("Accept", "application/json");
    request.header(NEGOTIATION_HEADER, "1");
    request.header("User-Agent", LAUNCH_USER_AGENT);
    request.header("Origin", "https://www.roblox.com");
    request.header("Referer", "https://www.roblox.com/my/account");
    request
}

fn extract_session_cookie(response: &RedeemResponse) -> Result<SessionCredential, RedeemError> {
    for header in response.all("set-cookie") {
        let pair = header.split(';').next().unwrap_or("");
        let Some((name, value)) = pair.split_once('=') else {
            continue;
        };
        if name.trim().eq_ignore_ascii_case(".ROBLOSECURITY") && !value.is_empty() {
            return SessionCredential::new(value.trim().as_bytes().to_vec())
                .map_err(|_| RedeemError::MalformedResponse);
        }
    }
    Err(RedeemError::MalformedResponse)
}

/// Reads the numeric `errors[0].code` without storing any message text.
fn error_code(body: &[u8]) -> Option<i32> {
    let value: serde_json::Value = serde_json::from_slice(body).ok()?;
    value
        .get("errors")?
        .as_array()?
        .first()?
        .get("code")?
        .as_i64()
        .and_then(|code| i32::try_from(code).ok())
}

// ---------------------------------------------------------------------------
// Execution
// ---------------------------------------------------------------------------

fn execute(
    action: LaunchAction,
    options: &Options,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<ExitCode, String> {
    match action {
        LaunchAction::App(app) => {
            let args = options.app_args(app.deep_link.as_deref());
            crate::app::cli::run(&args, stdout, stderr).map_err(|error| error.to_string())
        }
        LaunchAction::Join(join) => execute_join(*join, options, stdout, stderr),
    }
}

fn execute_join(
    join: JoinLaunch,
    options: &Options,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<ExitCode, String> {
    let support = join.support();
    if support != JoinSupport::Ready {
        return Err(format!("cannot join: {support}"));
    }
    let target = join
        .place_target()
        .ok_or_else(|| "cannot join: missing placeId".to_owned())?;
    let credential = load_join_credential(&join, options)?;
    // The stock client identifies itself to the web join routes as
    // `Roblox/WinInet`. The spec records the user agent as an open service
    // acceptance question; the community-observed value is the one that
    // receives a real join response.
    let mut provider =
        auth::LiveTicketProvider::new(auth::UreqTicketHttp::new(), auth::SystemTicketClock)
            .with_user_agent(LAUNCH_USER_AGENT);
    let ticket = provider
        .place_ticket(&credential, &target)
        .map_err(|error| error.to_string())?;
    let content = live_content_host(options)?;
    let locale = options
        .locale
        .clone()
        .or_else(|| {
            join.locale
                .as_ref()
                .map(|locale| locale.replace('_', "-").to_ascii_lowercase())
        })
        .unwrap_or_else(|| "en-us".to_owned());
    if options.headless {
        let mut client = crate::engine::live::LiveClient::connect_with_content(&ticket, content)
            .map_err(|error| error.to_string())?;
        writeln!(
            stdout,
            "joined: place_id={} player_id={} peer_id={} mtu={}",
            client.place_id(),
            client.player_id(),
            client.peer_id(),
            client
                .mtu()
                .map_or_else(|| "none".to_owned(), |mtu| mtu.to_string())
        )
        .map_err(|error| error.to_string())?;
        write_live_output(&mut client, stdout, stderr)?;
        let dt = options.dt.unwrap_or(1.0 / 60.0);
        let frames = options.frames.unwrap_or(DEFAULT_JOIN_FRAMES);
        for _ in 0..frames {
            client.advance(dt);
            write_live_output(&mut client, stdout, stderr)?;
        }
        return Ok(ExitCode::SUCCESS);
    }
    let play = PlayOptions {
        place: PathBuf::new(),
        width: options.width,
        height: options.height,
        fps_cap: options.fps_cap,
        session_clients: 1,
        content_dir: options.content_dir.clone(),
        fetch_assets: options.fetch_assets,
        asset_cache_dir: options.asset_cache_dir.clone(),
        user_id: None,
        credential_file: None,
        content_packages: options.content_packages,
        content_cache_dir: options.content_cache_dir.clone(),
        client_version: client_version(options)?,
        mute: options.mute,
        audio: crate::client::AudioMode::default(),
        audio_capture: None,
        corescripts_dir: None,
        corescripts_source: None,
        corescripts_origin: rbx_coregui::CoreScriptOrigin::default(),
        playerscripts: crate::engine::PlayerScriptsMode::default(),
        locale,
        flag_overrides: options.flags.clone(),
        touch: false,
        max_frames: None,
    };
    let client =
        crate::engine::live::LiveClient::connect_with_content_and_player_module(&ticket, content)
            .map_err(|error| error.to_string())?;
    writeln!(
        stdout,
        "joined: place_id={} player_id={} peer_id={} mtu={}",
        client.place_id(),
        client.player_id(),
        client.peer_id(),
        client
            .mtu()
            .map_or_else(|| "none".to_owned(), |mtu| mtu.to_string())
    )
    .map_err(|error| error.to_string())?;
    crate::client::run_play_live(client, play, stdout, stderr)
        .map_err(|error| error.to_string())?;
    Ok(ExitCode::SUCCESS)
}

fn load_join_credential(join: &JoinLaunch, options: &Options) -> Result<SessionCredential, String> {
    match &options.credential_file {
        Some(path) => auth::load_credential(Some(path)).map_err(|error| error.to_string()),
        None => match auth::load_credential(None) {
            Ok(credential) => Ok(credential),
            Err(auth::CredentialError::NoSource) => match join.auth_ticket() {
                Some(ticket) => redeem_account_ticket(ticket)
                    .map_err(|error| format!("could not redeem the launch ticket: {error}")),
                None => Err(format!(
                    "no session credential: pass --credential-file FILE or set {}",
                    auth::CREDENTIAL_ENV
                )),
            },
            Err(error) => Err(error.to_string()),
        },
    }
}

fn client_version(options: &Options) -> Result<Option<ClientVersion>, String> {
    match &options.client_version_upload {
        Some(upload) => ClientVersion::from_upload(upload)
            .map(Some)
            .map_err(|error| error.to_string()),
        None => Ok(None),
    }
}

fn live_content_host(options: &Options) -> Result<crate::engine::SharedContentHost, String> {
    let cache_place = options.asset_cache_dir.join("live-launch.rbxlx");
    let config = ContentConfig::resolve(&cache_place, options.content_dir.clone())
        .map_err(|error| error.to_string())?
        .with_remote(RemoteConfig::new(
            options.fetch_assets,
            options.asset_cache_dir.clone(),
        ))
        .with_client_packages(ClientPackageConfig::new(
            options.content_packages,
            options.content_cache_dir.clone(),
            client_version(options)?.unwrap_or_else(ClientVersion::pinned),
        ));
    Ok(Rc::new(std::cell::RefCell::new(
        ContentHost::new(&config).map_err(|error| error.to_string())?,
    )))
}

fn write_live_output(
    client: &mut crate::engine::live::LiveClient,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<(), String> {
    for record in client.take_output() {
        match record.kind {
            rbx_script::OutputKind::Print => {
                writeln!(stdout, "[client1] {}", record.text).map_err(|error| error.to_string())?;
            }
            rbx_script::OutputKind::Warn => {
                writeln!(stderr, "warning: [client1] {}", record.text)
                    .map_err(|error| error.to_string())?;
            }
        }
    }
    for record in client.take_errors() {
        writeln!(stderr, "error: [client1] {}", record.message)
            .map_err(|error| error.to_string())?;
        let trace = record.trace.trim_end();
        if !trace.is_empty() {
            writeln!(stderr, "{trace}").map_err(|error| error.to_string())?;
        }
    }
    for error in client.take_network_errors() {
        writeln!(stderr, "warning: [client1] network: {error}")
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Single instance
// ---------------------------------------------------------------------------

/// Runs the launch directly when single-instance forwarding is unavailable.
#[cfg(not(unix))]
fn supervise(
    action: LaunchAction,
    options: &Options,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<ExitCode, String> {
    execute(action, options, stdout, stderr)
}

/// Owns the launch socket for the lifetime of this process.
#[cfg(unix)]
struct LaunchListener {
    socket: std::os::unix::net::UnixDatagram,
    path: PathBuf,
}

#[cfg(unix)]
fn launch_socket_path() -> PathBuf {
    if let Some(path) = std::env::var_os(LAUNCH_SOCKET_ENV) {
        return PathBuf::from(path);
    }
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
        .unwrap_or_else(std::env::temp_dir);
    let user = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USER"))
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut hash = 0xcbf29ce484222325u64;
    for byte in user.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    base.join(format!("rustblox-player-{hash:016x}.sock"))
}

#[cfg(unix)]
impl LaunchListener {
    /// Binds a fresh launch socket, or returns the sender when one is live.
    fn acquire() -> Result<Self, AcquireError> {
        use std::os::unix::fs::PermissionsExt;

        let path = launch_socket_path();
        if let Some(parent) = path.parent()
            && let Err(error) = std::fs::create_dir_all(parent)
        {
            return Err(AcquireError::Io(error));
        }
        match std::os::unix::net::UnixDatagram::bind(&path) {
            Ok(socket) => {
                let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
                socket.set_nonblocking(true).map_err(AcquireError::Io)?;
                Ok(Self { socket, path })
            }
            Err(error) if error.kind() == io::ErrorKind::AddrInUse => {
                let probe =
                    std::os::unix::net::UnixDatagram::unbound().map_err(AcquireError::Io)?;
                match probe.send_to(b"", &path) {
                    Ok(_) => Err(AcquireError::Running(path)),
                    Err(_) => {
                        let _ = std::fs::remove_file(&path);
                        Self::bind_fresh(&path)
                    }
                }
            }
            Err(error) => Err(AcquireError::Io(error)),
        }
    }

    fn bind_fresh(path: &Path) -> Result<Self, AcquireError> {
        use std::os::unix::fs::PermissionsExt;

        let socket = std::os::unix::net::UnixDatagram::bind(path).map_err(AcquireError::Io)?;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        socket.set_nonblocking(true).map_err(AcquireError::Io)?;
        Ok(Self {
            socket,
            path: path.to_owned(),
        })
    }

    /// Receives one forwarded launch URI, if one is waiting.
    fn receive(&self) -> Option<String> {
        let mut buffer = [0u8; MAX_LAUNCH_URI_BYTES + 1];
        let count = self.socket.recv(&mut buffer).ok()?;
        if count == 0 || count > MAX_LAUNCH_URI_BYTES {
            return None;
        }
        std::str::from_utf8(&buffer[..count])
            .ok()
            .map(str::to_owned)
    }
}

#[cfg(unix)]
impl Drop for LaunchListener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(unix)]
#[derive(Debug)]
enum AcquireError {
    Running(PathBuf),
    Io(io::Error),
}

#[cfg(unix)]
fn forward_launch(path: &Path, uri: &str) -> io::Result<()> {
    let socket = std::os::unix::net::UnixDatagram::unbound()?;
    socket.send_to(uri.as_bytes(), path)?;
    Ok(())
}

/// Supervises one client for this invocation and forwards later launches to
/// the same supervisor.
#[cfg(unix)]
fn supervise(
    action: LaunchAction,
    options: &Options,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<ExitCode, String> {
    // The child receives the raw URI; the supervisor never needs the parsed
    // action and drops its copy of the ticket before the child starts.
    drop(action);
    let listener = match LaunchListener::acquire() {
        Ok(listener) => listener,
        Err(AcquireError::Running(path)) => {
            return match forward_launch(&path, &options.uri) {
                Ok(()) => {
                    writeln!(stdout, "launch: forwarded to the running rustblox client")
                        .map_err(|error| error.to_string())?;
                    Ok(ExitCode::SUCCESS)
                }
                Err(error) => Err(format!("could not forward the launch: {error}")),
            };
        }
        Err(AcquireError::Io(error)) => {
            return Err(format!("could not create the launch socket: {error}"));
        }
    };
    let mut child = spawn_child(&options.uri, options)?;
    loop {
        if let Some(uri) = listener.receive() {
            match parse(&uri) {
                Ok(next) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    writeln!(stdout, "launch: switching to the forwarded launch")
                        .map_err(|error| error.to_string())?;
                    drop(next);
                    child = spawn_child(&uri, options)?;
                }
                Err(error) => {
                    writeln!(stderr, "error: forwarded launch: {error}")
                        .map_err(|error| error.to_string())?;
                }
            }
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                // A launch that arrived just before the child exited still
                // belongs to this supervisor.
                if let Some(uri) = listener.receive()
                    && let Ok(next) = parse(&uri)
                {
                    drop(next);
                    child = spawn_child(&uri, options)?;
                    continue;
                }
                return Ok(ExitCode::from(
                    status.code().unwrap_or(1).clamp(0, 255) as u8
                ));
            }
            Ok(None) => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(error) => {
                let _ = child.kill();
                return Err(format!("could not wait for the client: {error}"));
            }
        }
    }
}

#[cfg(unix)]
fn spawn_child(uri: &str, options: &Options) -> Result<Child, String> {
    let executable = std::env::var_os(LAUNCH_BIN_ENV)
        .map(PathBuf::from)
        .map(Ok)
        .unwrap_or_else(std::env::current_exe)
        .map_err(|error| format!("could not find the player binary: {error}"))?;
    Command::new(executable)
        .args(options.child_args(uri))
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|error| format!("could not start the client: {error}"))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_join(raw: &str) -> JoinLaunch {
        match parse(raw).expect("parse") {
            LaunchAction::Join(join) => *join,
            LaunchAction::App(app) => panic!("expected a join, got {app:?}"),
        }
    }

    fn player_uri(extra: &str) -> String {
        format!("roblox-player:1+launchmode:play+{extra}")
    }

    fn escape_url(url: &str) -> String {
        let mut out = String::new();
        for byte in url.bytes() {
            match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    out.push(byte as char)
                }
                _ => out.push_str(&format!("%{byte:02X}")),
            }
        }
        out
    }

    fn launcher_url(query: &str) -> String {
        format!("https%3A%2F%2Fwww.roblox.com%2FGame%2FPlaceLauncher.ashx%3F{query}")
    }

    #[test]
    fn parses_a_canonical_play_uri() {
        let url = launcher_url(
            "request%3DRequestGame%26browserTrackerId%3D42%26placeId%3D1818%26isPlayTogetherGame%3Dfalse",
        );
        let raw = player_uri(&format!(
            "gameinfo:AbC%2Bd%2F%3D+launchtime:1700000000000+placelauncherurl:{url}\
             +browsertrackerid:42+robloxLocale:en_us+gameLocale:pt_br+channel:zCanary+LaunchExp:InApp"
        ));
        let join = parse_join(&raw);
        assert_eq!(join.place_id(), Some(1818));
        assert_eq!(join.job_id(), None);
        assert_eq!(join.request(), LaunchRequestKind::Matchmaking);
        assert_eq!(join.browser_tracker_id(), Some(42));
        assert_eq!(join.locale(), Some("en_us"));
        assert_eq!(join.game_locale(), Some("pt_br"));
        assert_eq!(join.channel(), Some("zCanary"));
        assert_eq!(join.launch_time_ms(), Some(1_700_000_000_000));
        assert_eq!(join.launch_exp(), Some("InApp"));
        assert!(join.has_auth_ticket());
        assert!(!join.is_teleport());
        assert_eq!(join.support(), JoinSupport::Ready);
        let target = join.place_target().expect("target");
        assert_eq!(target.place_id, 1818);
        assert_eq!(target.job_id, None);
        assert!(!target.teleport);
    }

    #[test]
    fn a_ticket_with_plus_characters_is_kept_opaque() {
        let url = launcher_url("request%3DRequestGame%26placeId%3D1");
        let raw = player_uri(&format!(
            "gameinfo:AAA%2BBBB%2FCCC%3D+placelauncherurl:{url}"
        ));
        let join = parse_join(&raw);
        assert_eq!(
            join.auth_ticket().expect("ticket").as_bytes(),
            b"AAA+BBB/CCC="
        );
    }

    #[test]
    fn a_raw_place_launcher_url_is_accepted() {
        let raw = player_uri(
            "gameinfo:0+placelauncherurl:https://www.roblox.com/Game/PlaceLauncher.ashx\
             ?request=RequestGame&browserTrackerId=7&placeId=99&isPlayTogetherGame=false",
        );
        let join = parse_join(&raw);
        assert_eq!(join.place_id(), Some(99));
        assert_eq!(join.browser_tracker_id(), Some(7));
        assert!(!join.has_auth_ticket());
    }

    #[test]
    fn a_job_request_carries_the_job_id() {
        let raw = player_uri(
            "placelauncherurl:https://www.roblox.com/Game/PlaceLauncher.ashx\
             ?request=RequestGameJob&placeId=5&gameId=00000000-0000-0000-0000-000000000001",
        );
        let join = parse_join(&raw);
        assert_eq!(join.request(), LaunchRequestKind::Job);
        assert_eq!(
            join.job_id().map(JobId::as_str),
            Some("00000000-0000-0000-0000-000000000001")
        );
        let target = join.place_target().expect("target");
        assert_eq!(
            target.job_id.as_ref().map(JobId::as_str),
            Some("00000000-0000-0000-0000-000000000001")
        );
    }

    #[test]
    fn a_private_server_request_maps_the_codes() {
        let raw = player_uri(
            "placelauncherurl:https://www.roblox.com/Game/PlaceLauncher.ashx\
             ?request=RequestPrivateGame&placeId=7&accessCode=abc-123&linkCode=link-456",
        );
        let join = parse_join(&raw);
        assert_eq!(join.request(), LaunchRequestKind::PrivateServer);
        assert_eq!(join.access_code(), Some("abc-123"));
        assert_eq!(join.link_code(), Some("link-456"));
        assert_eq!(join.support(), JoinSupport::PrivateServerUnsupported);
    }

    #[test]
    fn a_link_code_without_an_access_code_is_not_ready() {
        let raw = player_uri(
            "placelauncherurl:https://www.roblox.com/Game/PlaceLauncher.ashx\
             ?request=RequestPrivateGame&placeId=7&linkCode=link-456",
        );
        let join = parse_join(&raw);
        assert_eq!(join.access_code(), None);
        assert_eq!(join.support(), JoinSupport::LinkCodeNeedsResolution);
    }

    #[test]
    fn a_follow_user_request_maps_the_user() {
        let raw = player_uri(
            "placelauncherurl:https://www.roblox.com/Game/PlaceLauncher.ashx\
             ?request=RequestFollowUser&placeId=7&userId=1234",
        );
        let join = parse_join(&raw);
        assert_eq!(join.request(), LaunchRequestKind::FollowUser);
        assert_eq!(join.follow_user_id(), Some(1234));
        assert_eq!(join.support(), JoinSupport::FollowUserNeedsServer);
    }

    #[test]
    fn an_unknown_request_is_rejected() {
        let raw = player_uri(
            "placelauncherurl:https://www.roblox.com/Game/PlaceLauncher.ashx?request=RequestMagic&placeId=7",
        );
        assert_eq!(parse(&raw).unwrap_err(), LaunchError::UnsupportedRequest);
    }

    #[test]
    fn a_non_launcher_path_or_host_is_rejected() {
        for url in [
            "https://www.roblox.com/Login/Negotiate.ashx?ticket=x",
            "https://evil.example/Game/PlaceLauncher.ashx?request=RequestGame&placeId=1",
            "http://www.roblox.com/Game/PlaceLauncher.ashx?request=RequestGame&placeId=1",
        ] {
            let raw = player_uri(&format!("placelauncherurl:{}", escape_url(url)));
            assert!(
                matches!(
                    parse(&raw).unwrap_err(),
                    LaunchError::InvalidUrl | LaunchError::HostNotAllowed
                ),
                "{url} should be rejected"
            );
        }
    }

    #[test]
    fn app_mode_has_no_deep_link() {
        match parse("roblox-player:1+launchmode:app").expect("app") {
            LaunchAction::App(app) => assert_eq!(app.deep_link, None),
            LaunchAction::Join(join) => panic!("expected an app launch, got {join:?}"),
        }
    }

    #[test]
    fn studio_modes_are_rejected() {
        for mode in ["edit", "plugin", "build"] {
            let raw = format!("roblox-player:1+launchmode:{mode}");
            assert_eq!(parse(&raw).unwrap_err(), LaunchError::StudioMode);
        }
    }

    #[test]
    fn a_deep_link_joins_a_place_and_carries_launch_data() {
        let join = parse_join(
            "roblox://experiences/start?placeId=1818&gameInstanceId=abc-123\
             &launchData=%7B%22room%22%3A%202%7D&accessCode=SECRET&linkCode=LINK\
             &joinAttemptId=attempt-1&joinAttemptOrigin=ShareLink&browserTrackerId=77",
        );
        assert_eq!(join.place_id(), Some(1818));
        assert_eq!(join.job_id().map(JobId::as_str), Some("abc-123"));
        assert_eq!(join.request(), LaunchRequestKind::PrivateServer);
        assert_eq!(join.access_code(), Some("SECRET"));
        assert_eq!(join.link_code(), Some("LINK"));
        assert_eq!(join.launch_data(), Some("{\"room\": 2}"));
        assert_eq!(join.join_attempt_id(), Some("attempt-1"));
        assert_eq!(join.join_attempt_origin(), Some("ShareLink"));
        assert_eq!(join.browser_tracker_id(), Some(77));
        assert_eq!(join.support(), JoinSupport::PrivateServerUnsupported);
    }

    #[test]
    fn a_deep_link_follows_a_user_when_only_a_user_id_is_known() {
        let join = parse_join("roblox://experiences/start?userId=42");
        assert_eq!(join.place_id(), None);
        assert_eq!(join.follow_user_id(), Some(42));
        assert_eq!(join.request(), LaunchRequestKind::FollowUser);
        assert_eq!(join.support(), JoinSupport::MissingPlaceId);
    }

    #[test]
    fn a_deep_link_reserved_server_is_a_teleport() {
        let join =
            parse_join("roblox://experiences/start?placeId=9&reservedServerAccessCode=reserved");
        assert_eq!(join.request(), LaunchRequestKind::ReservedServer);
        assert!(join.is_teleport());
        assert_eq!(join.access_code(), Some("reserved"));
    }

    #[test]
    fn the_legacy_place_id_deep_link_joins() {
        let join = parse_join("roblox://placeId=1818&launchData=custom");
        assert_eq!(join.place_id(), Some(1818));
        assert_eq!(join.launch_data(), Some("custom"));
    }

    #[test]
    fn navigation_routes_are_app_links() {
        for (raw, expected) in [
            ("roblox://navigation/games", "roblox://navigation/games"),
            (
                "roblox://navigation/game_details?placeId=1818",
                "roblox://navigation/game_details?placeId=1818",
            ),
            ("roblox://", "roblox://"),
        ] {
            match parse(raw).expect("app") {
                LaunchAction::App(app) => assert_eq!(app.deep_link.as_deref(), Some(expected)),
                LaunchAction::Join(join) => panic!("expected an app launch, got {join:?}"),
            }
        }
    }

    #[test]
    fn missing_required_fields_are_reported() {
        assert_eq!(
            parse("roblox-player:1").unwrap_err(),
            LaunchError::UnsupportedVersion
        );
        assert_eq!(
            parse("roblox-player:1+launchmode:play").unwrap_err(),
            LaunchError::MissingKey("placelauncherurl")
        );
        assert_eq!(
            parse("roblox-player:1+launchmode:play+placelauncherurl:https%3A%2F%2Fwww.roblox.com%2FGame%2FPlaceLauncher.ashx")
                .unwrap_err(),
            LaunchError::MissingKey("request")
        );
        assert_eq!(
            parse("roblox://experiences/start").unwrap_err(),
            LaunchError::MissingKey("placeId")
        );
    }

    #[test]
    fn malformed_encodings_are_rejected() {
        for raw in [
            "roblox-player:1+launchmode:play+placelauncherurl:%zz",
            "roblox://experiences/start?placeId=1&launchData=%GG",
            "roblox://experiences/start?placeId=1&launchData=%FF",
        ] {
            assert_eq!(parse(raw).unwrap_err(), LaunchError::InvalidEncoding);
        }
    }

    #[test]
    fn duplicate_keys_are_rejected() {
        let url = launcher_url("request%3DRequestGame%26placeId%3D1");
        let raw = player_uri(&format!("placelauncherurl:{url}+placelauncherurl:{url}"));
        assert_eq!(
            parse(&raw).unwrap_err(),
            LaunchError::DuplicateKey("placelauncherurl")
        );
        assert_eq!(
            parse("roblox://experiences/start?placeId=1&placeId=2").unwrap_err(),
            LaunchError::Malformed("duplicate query key")
        );
    }

    #[test]
    fn launch_data_is_bounded() {
        let long = "a".repeat(MAX_LAUNCH_DATA_BYTES + 1);
        let raw = format!("roblox://experiences/start?placeId=1&launchData={long}");
        assert_eq!(parse(&raw).unwrap_err(), LaunchError::LaunchDataTooLong);
    }

    #[test]
    fn other_schemes_are_rejected() {
        assert_eq!(
            parse("https://www.roblox.com").unwrap_err(),
            LaunchError::UnknownScheme
        );
        assert_eq!(parse("   ").unwrap_err(), LaunchError::EmptyUri);
        assert_eq!(
            parse(&format!(
                "roblox://placeId=1&launchData={}",
                "x".repeat(MAX_LAUNCH_URI_BYTES)
            ))
            .unwrap_err(),
            LaunchError::TooLong
        );
    }

    #[test]
    fn debug_and_the_plan_redact_secrets() {
        let raw = player_uri(
            "gameinfo:TICKET-SECRET+placelauncherurl:https://www.roblox.com/Game/PlaceLauncher.ashx\
             ?request=RequestPrivateGame&placeId=7&accessCode=ACCESS-SECRET&linkCode=LINK-SECRET\
             &launchData=DATA-SECRET",
        );
        let join = parse_join(&raw);
        let debug = format!("{join:?}");
        for secret in [
            "TICKET-SECRET",
            "ACCESS-SECRET",
            "LINK-SECRET",
            "DATA-SECRET",
        ] {
            assert!(!debug.contains(secret), "debug leaked {secret}");
        }
        let mut plan = Vec::new();
        write_plan(&LaunchAction::Join(Box::new(join)), &mut plan).expect("plan");
        let plan = String::from_utf8(plan).expect("utf8");
        for secret in [
            "TICKET-SECRET",
            "ACCESS-SECRET",
            "LINK-SECRET",
            "DATA-SECRET",
        ] {
            assert!(!plan.contains(secret), "plan leaked {secret}");
        }
        assert!(plan.contains("gameinfo: present"));
        assert!(plan.contains("access_code: present"));
        assert!(plan.contains("launch_data: 11 bytes"));
    }

    #[test]
    fn the_child_argv_keeps_the_uri_and_forwarded_options() {
        let options = Options {
            uri: "roblox://navigation/games".to_owned(),
            headless: true,
            frames: Some(5),
            credential_file: Some(PathBuf::from("/tmp/credential")),
            ..Options::default()
        };
        let args: Vec<String> = options
            .child_args(&options.uri)
            .into_iter()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args[0], "launch");
        assert_eq!(args[1], "roblox://navigation/games");
        assert_eq!(args[2], "--foreground");
        assert!(args.contains(&"--headless".to_owned()));
        assert!(args.contains(&"--frames".to_owned()));
        assert!(args.contains(&"5".to_owned()));
        assert!(args.contains(&"/tmp/credential".to_owned()));
        assert!(!args.contains(&"--dry-run".to_owned()));
        let app = options.app_args(Some("roblox://navigation/games"));
        assert_eq!(app[0], "--deep-link");
        assert_eq!(app[1], "roblox://navigation/games");
    }

    #[cfg(unix)]
    #[test]
    fn a_second_instance_forwards_the_uri() {
        let directory = std::env::temp_dir().join(format!(
            "rustblox-launcher-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&directory).expect("dir");
        let path = directory.join("launch.sock");
        let listener = LaunchListener::bind_fresh(&path).expect("listener");
        forward_launch(&path, "roblox://navigation/games").expect("forward");
        let mut received = None;
        for _ in 0..100 {
            if let Some(uri) = listener.receive() {
                received = Some(uri);
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(received.as_deref(), Some("roblox://navigation/games"));
        drop(listener);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn launch_data_plus_is_a_space_in_deep_links() {
        let join = parse_join("roblox://experiences/start?placeId=1&launchData=a+b");
        assert_eq!(join.launch_data(), Some("a b"));
    }

    #[test]
    fn empty_optional_values_are_absent() {
        let url = launcher_url("request%3DRequestGame%26placeId%3D1");
        let raw = player_uri(&format!(
            "gameinfo:0+launchtime:+placelauncherurl:{url}\
             +robloxLocale:+gameLocale:+channel:+LaunchExp:"
        ));
        let join = parse_join(&raw);
        assert_eq!(join.place_id(), Some(1));
        assert_eq!(join.locale(), None);
        assert_eq!(join.game_locale(), None);
        assert_eq!(join.channel(), None);
        assert_eq!(join.launch_exp(), None);
        assert_eq!(join.launch_time_ms(), None);
        assert_eq!(join.browser_tracker_id(), None);
    }

    #[test]
    fn schemes_are_case_insensitive() {
        assert!(matches!(
            parse("ROBLOX-PLAYER:1+launchmode:app").expect("upper player"),
            LaunchAction::App(_)
        ));
        match parse("ROBLOX://navigation/games").expect("upper deep link") {
            LaunchAction::App(app) => {
                assert_eq!(app.deep_link.as_deref(), Some("roblox://navigation/games"));
            }
            LaunchAction::Join(join) => panic!("expected an app launch, got {join:?}"),
        }
    }

    #[test]
    fn app_only_headless_options_are_rejected_for_a_join() {
        let join = "roblox://experiences/start?placeId=1";
        assert!(parse_options(&[OsString::from(join), OsString::from("--headless")]).is_ok());
        for extra in [
            vec!["--headless", "--capture", "1:capture.png"],
            vec!["--headless", "--input-script", "input.txt"],
            vec!["--headless", "--size", "640x480"],
            vec!["--headless", "--profile-frames"],
        ] {
            let mut args = vec![OsString::from(join)];
            args.extend(extra.iter().map(OsString::from));
            let options = parse_options(&args).expect("options");
            let action = parse(&options.uri).expect("action");
            assert!(
                validate_launch_options(&action, &options).is_err(),
                "{extra:?} should be rejected for a join"
            );
        }
    }

    #[test]
    fn frames_require_headless() {
        assert!(
            parse_options(&[
                OsString::from("roblox://navigation/games"),
                OsString::from("--frames"),
                OsString::from("1"),
            ])
            .is_err()
        );
    }

    #[test]
    fn percent_escapes_are_decoded_exactly_once() {
        let join = parse_join("roblox://experiences/start?placeId=1&launchData=a%2525b");
        assert_eq!(join.launch_data(), Some("a%25b"));
        let raw = player_uri(
            "placelauncherurl:https://www.roblox.com/Game/PlaceLauncher.ashx\
             ?request=RequestGame&placeId=1&launchData=a%2525b",
        );
        let join = parse_join(&raw);
        assert_eq!(join.launch_data(), Some("a%25b"));
        let encoded = player_uri(&format!(
            "placelauncherurl:{}",
            escape_url(
                "https://www.roblox.com/Game/PlaceLauncher.ashx\
                 ?request=RequestGame&placeId=1&launchData=a%2525b"
            )
        ));
        let join = parse_join(&encoded);
        assert_eq!(join.launch_data(), Some("a%25b"));
    }

    type RecordedRedeem = (Vec<(String, String)>, Vec<u8>);

    /// A scripted redeem exchange that records requests and replays responses.
    #[derive(Debug)]
    struct FakeRedeem {
        responses: std::collections::VecDeque<RedeemResponse>,
        requests: Vec<RecordedRedeem>,
    }

    impl FakeRedeem {
        fn new(responses: Vec<RedeemResponse>) -> Self {
            Self {
                responses: responses.into(),
                requests: Vec::new(),
            }
        }

        fn request_header(&self, index: usize, name: &str) -> Option<&str> {
            self.requests[index]
                .0
                .iter()
                .find(|(header, _)| header.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.as_str())
        }
    }

    impl RedeemExchange for FakeRedeem {
        fn execute(&mut self, request: RedeemRequest) -> Result<RedeemResponse, RedeemError> {
            self.requests
                .push((request.headers.clone(), request.body.to_vec()));
            Ok(self
                .responses
                .pop_front()
                .expect("scripted redeem response"))
        }
    }

    fn redeem_response(status: u16) -> RedeemResponse {
        RedeemResponse {
            status,
            headers: Vec::new(),
            body: Zeroizing::new(Vec::new()),
        }
    }

    fn session_cookie_response() -> RedeemResponse {
        let mut response = redeem_response(200);
        response.headers.push((
            "set-cookie".to_owned(),
            "RBXSessionTracker=abc; Path=/".to_owned(),
        ));
        response.headers.push((
            "set-cookie".to_owned(),
            ".ROBLOSECURITY=COOKIE-SECRET; Domain=.roblox.com; Path=/; Secure".to_owned(),
        ));
        response
    }

    fn account_ticket(value: &[u8]) -> AccountTicket {
        AccountTicket::from_launch_bytes(value.to_vec()).expect("ticket")
    }

    #[test]
    fn redemption_retries_once_with_the_csrf_challenge_token() {
        let mut first = redeem_response(403);
        first
            .headers
            .push(("x-csrf-token".to_owned(), "FAKE-CSRF-TOKEN".to_owned()));
        first.body = Zeroizing::new(
            br#"{"errors":[{"code":0,"message":"Token Validation Failed"}]}"#.to_vec(),
        );
        let mut exchange = FakeRedeem::new(vec![first, session_cookie_response()]);
        let ticket = account_ticket(b"TICKET-SECRET");
        let credential = redeem_with(&mut exchange, &ticket).expect("redeem");
        assert_eq!(credential.len(), "COOKIE-SECRET".len());
        assert_eq!(exchange.requests.len(), 2);
        assert_eq!(exchange.request_header(0, "X-CSRF-TOKEN"), None);
        assert_eq!(
            exchange.request_header(1, "X-CSRF-TOKEN"),
            Some("FAKE-CSRF-TOKEN")
        );
        for index in 0..2 {
            assert_eq!(
                exchange.request_header(index, "RBXAuthenticationNegotiation"),
                Some("1")
            );
            assert_eq!(
                exchange.request_header(index, "User-Agent"),
                Some(LAUNCH_USER_AGENT)
            );
            assert_eq!(
                exchange.request_header(index, "Content-Type"),
                Some("application/json")
            );
            assert!(
                String::from_utf8(exchange.requests[index].1.clone())
                    .expect("utf8")
                    .contains("TICKET-SECRET")
            );
        }
        let debug = format!("{exchange:?}");
        assert!(debug.contains("FakeRedeem"));
    }

    #[test]
    fn a_redeem_without_a_session_cookie_is_malformed() {
        let mut exchange = FakeRedeem::new(vec![redeem_response(200)]);
        let ticket = account_ticket(b"TICKET-SECRET");
        assert_eq!(
            redeem_with(&mut exchange, &ticket).unwrap_err(),
            RedeemError::MalformedResponse
        );
    }

    #[test]
    fn a_rejected_ticket_is_unauthenticated() {
        let mut response = redeem_response(403);
        response.body = Zeroizing::new(br#"{"errors":[{"code":4}]}"#.to_vec());
        let mut exchange = FakeRedeem::new(vec![response]);
        let ticket = account_ticket(b"TICKET-SECRET");
        assert_eq!(
            redeem_with(&mut exchange, &ticket).unwrap_err(),
            RedeemError::Unauthenticated
        );
    }

    #[test]
    fn a_missing_negotiation_header_is_classified() {
        let mut response = redeem_response(400);
        response.body = Zeroizing::new(br#"{"errors":[{"code":1}]}"#.to_vec());
        let mut exchange = FakeRedeem::new(vec![response]);
        let ticket = account_ticket(b"TICKET-SECRET");
        assert_eq!(
            redeem_with(&mut exchange, &ticket).unwrap_err(),
            RedeemError::MissingNegotiationHeader
        );
    }

    #[test]
    fn rate_limits_and_service_failures_are_typed() {
        let ticket = account_ticket(b"TICKET-SECRET");
        let mut exchange = FakeRedeem::new(vec![redeem_response(429)]);
        assert_eq!(
            redeem_with(&mut exchange, &ticket).unwrap_err(),
            RedeemError::RateLimited { status: 429 }
        );
        let mut exchange = FakeRedeem::new(vec![redeem_response(503)]);
        assert_eq!(
            redeem_with(&mut exchange, &ticket).unwrap_err(),
            RedeemError::Transient { status: 503 }
        );
    }

    #[test]
    fn a_non_utf8_ticket_is_malformed() {
        let mut exchange = FakeRedeem::new(vec![session_cookie_response()]);
        let ticket = account_ticket(&[0xff, 0xfe]);
        assert_eq!(
            redeem_with(&mut exchange, &ticket).unwrap_err(),
            RedeemError::MalformedTicket
        );
    }

    #[test]
    fn redeem_debug_never_prints_the_body_or_headers() {
        let mut request = RedeemRequest::new(Zeroizing::new(b"BODY-SECRET".to_vec()));
        request.header("X-CSRF-TOKEN", "TOKEN-SECRET");
        let debug = format!("{request:?}");
        assert!(!debug.contains("BODY-SECRET"));
        assert!(!debug.contains("TOKEN-SECRET"));
        let mut response = redeem_response(200);
        response
            .headers
            .push(("set-cookie".to_owned(), "COOKIE-SECRET".to_owned()));
        let debug = format!("{response:?}");
        assert!(!debug.contains("COOKIE-SECRET"));
    }
}
