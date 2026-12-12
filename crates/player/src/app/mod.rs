//! The Roblox Lua application shell as the client's front end.
//!
//! `player app` boots the app DataModel from the official
//! `rbxasset://places/Mobile.rbxl` placeholder, applies the `UniversalApp`
//! patch (Roblox's own `LuaAppStarterScript`, `RobloxGui` and `CorePackages`)
//! and drives it as a normal client: frames, input, GUI layout and offscreen
//! captures. The app's own scripts decide what the home page looks like; this
//! module supplies the engine services they call.
//!
//! Nothing here vendors Roblox code or assets. The place and patch come from
//! the caller's client content cache (or explicit paths), the patch modules are
//! translated with `rbx-bytecode`, and the web transport attaches the
//! caller's own credential only to Roblox hosts.
//!
//! The visible contract is `docs/spec/luaapp.md`.

pub mod cli;
mod launcher;
pub mod web;

use std::cell::RefCell;
use std::fmt;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use rbx_assets::{ClientPackages, ClientVersion};
use rbx_dom::Instance;
use rbx_math::Vector2;
use rbx_script::{
    NetworkError, NetworkEvent, NetworkService, RemoteArgs, RemoteCall, ScriptContextKind,
};
use rbx_variant::{Ref, Variant};

use crate::client::headless::{self, HeadlessOptions};
use crate::client::host::{HostOutput, PlayHost};
use crate::client::overlay::StoreImageResolver;
use crate::client::runner::PlayError;
use crate::engine::auth::{self, SessionCredential};
use crate::engine::{
    self, ClientFlagOptions, ClientPackageConfig, ContentConfig, Engine, EngineError, RemoteConfig,
    SharedContentHost, UreqPackageTransport,
};
use web::AppWeb;

/// The app's place reference in the client content package.
pub const APP_PLACE: &str = "places/Mobile.rbxl";

/// The app patch's model reference in the client content package.
pub const APP_PATCH: &str = "models/UniversalApp/UniversalApp.rbxm";

/// Everything the app host needs to boot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppOptions {
    /// Explicit `Mobile.rbxl` path; `None` reads the client content package.
    pub place: Option<PathBuf>,
    /// Explicit `UniversalApp.rbxm` path; `None` reads the content package.
    pub patch: Option<PathBuf>,
    /// Root that holds one directory per client version.
    pub content_cache_dir: PathBuf,
    /// Asset cache root.
    pub asset_cache_dir: PathBuf,
    /// Whether missing client packages may be downloaded.
    pub content_packages: bool,
    /// Whether public asset fetching is enabled.
    pub fetch_assets: bool,
    /// Overridden client deploy hash.
    pub client_version: Option<ClientVersion>,
    /// The client locale.
    pub locale: String,
    /// `--fflag NAME=VALUE` overrides.
    pub flag_overrides: Vec<(String, String)>,
    /// The caller's web session credential file.
    pub credential_file: Option<PathBuf>,
    /// A deep link delivered to the app once its linking receiver starts.
    pub deep_link: Option<String>,
    /// A synthetic local user when no credential authenticates.
    pub offline_user_id: i64,
}

impl AppOptions {
    /// Builds the defaults the command line uses.
    pub fn new() -> Self {
        Self {
            place: None,
            patch: None,
            content_cache_dir: PathBuf::from("rbx-corescripts-cache"),
            asset_cache_dir: PathBuf::from("rbx-assets-cache"),
            content_packages: true,
            fetch_assets: true,
            client_version: None,
            locale: "en-us".to_owned(),
            flag_overrides: Vec::new(),
            credential_file: None,
            deep_link: None,
            offline_user_id: 1,
        }
    }

    /// The client version this run targets.
    pub fn version(&self) -> ClientVersion {
        self.client_version
            .clone()
            .unwrap_or_else(ClientVersion::pinned)
    }

    /// The official client package settings for this run.
    pub fn packages(&self) -> ClientPackageConfig {
        ClientPackageConfig::new(
            self.content_packages,
            self.content_cache_dir.clone(),
            self.version(),
        )
    }
}

impl Default for AppOptions {
    fn default() -> Self {
        Self::new()
    }
}

/// The local user the app shell sees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalUser {
    /// Account id.
    pub id: i64,
    /// Account username.
    pub name: String,
    /// Display name.
    pub display_name: String,
    /// Whether the web session authenticated this user.
    pub authenticated: bool,
}

/// A booted app shell.
pub struct App {
    engine: Engine,
    content: SharedContentHost,
    web: Rc<AppWeb>,
    user: LocalUser,
    session_check: SessionCheckResult,
    warnings: Vec<String>,
}

/// The native session-check result the app's authentication store consumes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SessionCheckResult {
    status: &'static str,
    http_status: i32,
    error_status: Option<&'static str>,
}

impl SessionCheckResult {
    fn success() -> Self {
        Self {
            status: "Success",
            http_status: 200,
            error_status: None,
        }
    }

    fn unauthorized() -> Self {
        Self {
            status: "Failed",
            http_status: 401,
            error_status: Some("SessionCheck-Failure-401-Unauthenticated"),
        }
    }

    fn local_player_mismatch() -> Self {
        Self {
            status: "Failed",
            http_status: 200,
            error_status: Some("SessionCheckLocalPlayerMismatch"),
        }
    }
}

impl fmt::Debug for App {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("App")
            .field("user", &self.user)
            .field("warnings", &self.warnings.len())
            .finish_non_exhaustive()
    }
}

/// Why the app shell could not boot.
#[derive(Debug)]
pub enum AppError {
    /// Reading an explicit place, patch or client package failed.
    Io {
        /// The path that failed.
        path: PathBuf,
        /// The underlying reason.
        message: String,
    },
    /// The client content package could not be resolved.
    Package(String),
    /// A service the app DataModel needs is missing.
    Unavailable(&'static str),
    /// The app patch could not be read or installed.
    CoreGui(rbx_coregui::CoreGuiError),
    /// Loading the place or creating the script host failed.
    Engine(EngineError),
}

impl fmt::Display for AppError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, message } => write!(formatter, "{}: {message}", path.display()),
            Self::Package(message) => formatter.write_str(message),
            Self::Unavailable(service) => {
                write!(formatter, "the app DataModel has no {service} service")
            }
            Self::CoreGui(error) => write!(formatter, "app patch: {error}"),
            Self::Engine(error) => write!(formatter, "app engine: {error}"),
        }
    }
}

impl std::error::Error for AppError {}

impl From<EngineError> for AppError {
    fn from(error: EngineError) -> Self {
        Self::Engine(error)
    }
}

impl From<rbx_coregui::CoreGuiError> for AppError {
    fn from(error: rbx_coregui::CoreGuiError) -> Self {
        Self::CoreGui(error)
    }
}

impl App {
    /// Boots the app DataModel and starts `LuaAppStarterScript`.
    pub fn boot(options: &AppOptions) -> Result<Self, AppError> {
        let packages = open_packages(options)?;
        let place_bytes = read_package_file(&packages, APP_PLACE, options.place.as_deref())?;
        let patch_bytes = read_package_file(&packages, APP_PATCH, options.patch.as_deref())?;
        let bytecode_cache =
            engine::bytecode_cache_dir(&options.content_cache_dir, &options.version());
        let patch = rbx_coregui::app::load(&patch_bytes, Some(bytecode_cache.as_path()))?;
        Self::boot_with_patch(options, &place_bytes, patch)
    }

    /// Boots the app DataModel over explicit place bytes and a parsed patch.
    ///
    /// Tools and tests use this to supply a synthetic place and patch without
    /// reading the official content package.
    pub fn boot_with_patch(
        options: &AppOptions,
        place_bytes: &[u8],
        patch: rbx_coregui::app::AppPatch,
    ) -> Result<Self, AppError> {
        let loaded = engine::load_place(place_bytes)?;
        let config = ContentConfig::empty(project_root(options))
            .with_remote(RemoteConfig::new(
                options.fetch_assets,
                options.asset_cache_dir.clone(),
            ))
            .with_client_packages(options.packages());
        let content =
            engine::open_shared(&config).map_err(|error| AppError::Engine(error.into()))?;

        let credential = load_credential(options)?;
        let mut web = AppWeb::online(credential);
        let authenticated = web.authenticated_user();
        let user = authenticated.clone().map_or_else(
            || LocalUser {
                id: options.offline_user_id.max(1),
                name: "Player".to_owned(),
                display_name: "Player".to_owned(),
                authenticated: false,
            },
            |user| LocalUser {
                id: user.id.max(1),
                name: user.name,
                display_name: user.display_name,
                authenticated: true,
            },
        );
        if authenticated.is_none() {
            web = web.with_offline_identity(crate::app::web::AuthenticatedUser {
                id: user.id,
                name: user.name.clone(),
                display_name: user.display_name.clone(),
            });
        }
        let session_check = match &authenticated {
            None => SessionCheckResult::unauthorized(),
            Some(account) if account.id != user.id => SessionCheckResult::local_player_mismatch(),
            Some(_) => SessionCheckResult::success(),
        };
        let web = Rc::new(web);

        let mut warnings = patch.warnings().to_vec();

        let mut engine =
            Engine::with_content(loaded.dom, ScriptContextKind::Client, content.clone())?;
        engine.context_mut().set_web_api(web.clone());
        engine.set_locale(options.locale.clone());
        let settings = engine::load_client_flags(&ClientFlagOptions {
            place: options
                .place
                .clone()
                .unwrap_or_else(|| project_root(options).join("luaapp.rbxlx")),
            content_dir: None,
            content_cache_dir: options.content_cache_dir.clone(),
            client_version: options.version(),
            fetch: options.content_packages,
            command_line: options.flag_overrides.clone(),
        });
        engine.context_mut().apply_client_settings(&settings);
        engine
            .context_mut()
            .set_engine_feature("SessionCheckInEngineEnabled", true);
        engine.context_mut().set_flag_override(
            "EnableHandleEngineSessionCheckAtStartup",
            Variant::Bool(true),
        );
        engine.install_app_core_gui(&patch)?;
        warnings.extend(launcher::install(&mut engine, &options.version(), &patch)?);
        let player = install_local_player(engine.context().dom().as_ref(), &user)?;
        engine.context_mut().set_local_user_id(Some(user.id));
        // The app can ask the avatar API for the local user's or any public
        // user's description (the avatar editor's read path).
        let mut avatar = engine::AvatarHost::new(engine::AvatarConfig::new(
            options.fetch_assets,
            options.asset_cache_dir.clone(),
        ));
        avatar.set_identity(Some(user.id));
        engine.set_avatar_host(avatar);
        // The native shell seeds the home-page session's OmniSessionId before
        // the shell's first feed request; without it the app sends an empty
        // sessionId, which discovery rejects.
        let omni_session = engine.context().generate_guid();
        let request_id = engine.context().generate_guid();
        for session in [
            "HomePageSessionInfo",
            "homePageSessionInfo",
            "HomePageSession",
        ] {
            engine.context_mut().set_session_metadata(
                session,
                "OmniSessionId",
                omni_session.clone(),
            );
            engine
                .context_mut()
                .set_session_metadata(session, "RequestId", request_id.clone());
        }
        if user.authenticated {
            // The native `userDidLogin` notification is delivered by the
            // SessionService wrapper as a Level1 session carrying the user id.
            // Seeding it before the shell starts is what makes the app's page
            // session manager treat the client as signed in.
            for key in ["Metadata.User.UserId", "UserId", "userId"] {
                engine
                    .context_mut()
                    .set_session_metadata("level1", key, user.id.to_string());
            }
        }
        seed_app_storage(engine.context_mut(), &user, &options.locale);
        let network: Rc<RefCell<dyn NetworkService>> = Rc::new(RefCell::new(AppNetwork {
            local_player: player.referent(),
            pending_added: true,
        }));
        engine.context_mut().set_network_service(network);
        engine.install_package_fonts();
        engine.set_host_gui_layout();
        if let Some(link) = options.deep_link.as_deref() {
            engine
                .context_mut()
                .deliver_lua_url(link, None)
                .map_err(EngineError::from)?;
        }
        engine.boot();
        Ok(Self {
            engine,
            content,
            web,
            user,
            session_check,
            warnings,
        })
    }

    /// The app's script host.
    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    /// Mutable access to the app's script host.
    pub fn engine_mut(&mut self) -> &mut Engine {
        &mut self.engine
    }

    /// The local user the shell sees.
    pub fn user(&self) -> &LocalUser {
        &self.user
    }

    /// Whether the web session authenticated the user.
    pub fn web(&self) -> &AppWeb {
        &self.web
    }

    /// Patch loader warnings.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// The app's shared content host.
    pub fn content(&self) -> &SharedContentHost {
        &self.content
    }

    /// Answers the MessageBus requests the app's native shell would answer.
    ///
    /// The app calls several engine-only protocols over `MessageBusService`.
    /// This host has no native shell, so it answers the ones whose answer is
    /// known from the local DataModel. The credentials protocol is a passkey
    /// and keychain facility: the desktop host has none, so the app sees a
    /// well-formed "not available" answer instead of waiting for a native
    /// process that does not exist.
    fn answer_messages(&mut self) -> Result<(), EngineError> {
        let published = self.engine.context_mut().take_published_messages();
        for (message, _payload) in published {
            let response = match message.as_str() {
                "Credentials.isAvailableRequest" => {
                    let context = self.engine.context_mut();
                    let lua = |error: rbx_script::mlua::Error| {
                        EngineError::Script(rbx_script::ScriptError::from(error))
                    };
                    let table = context.create_table().map_err(lua)?;
                    table.set("isAvailable", false).map_err(lua)?;
                    let fido = context.create_table().map_err(lua)?;
                    fido.set("isAvailable", false).map_err(lua)?;
                    table.set("FIDO2", fido).map_err(lua)?;
                    ("Credentials.isAvailableResponse", table)
                }
                _ => continue,
            };
            self.engine
                .context_mut()
                .publish_message(response.0, &response.1)?;
        }
        Ok(())
    }
}

/// Runs `player app --headless`.
pub fn run_headless(
    options: &AppOptions,
    headless: HeadlessOptions,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<(), PlayError> {
    headless.validate()?;
    let app = App::boot(options).map_err(|error| PlayError::Config(error.to_string()))?;
    for warning in app.warnings() {
        writeln!(stderr, "warning: {warning}").map_err(PlayError::Output)?;
    }
    let content = Rc::clone(app.content());
    let mut renderer = headless::open_headless_renderer()?;
    let host: Box<dyn PlayHost> = Box::new(AppHost::new(app));
    let resolver: Box<dyn crate::client::overlay::ImageAssetResolver> =
        Box::new(StoreImageResolver::new(content));
    headless::run_headless_host(
        host,
        Some(resolver),
        headless,
        Some(&mut renderer),
        stdout,
        stderr,
    )
    .map(|_| ())
}

/// Opens the official client package source for this run.
fn open_packages(options: &AppOptions) -> Result<ClientPackages, AppError> {
    let config = options.packages();
    Ok(if config.enabled() {
        ClientPackages::online(
            config.cache_dir().to_path_buf(),
            config.version().clone(),
            Box::new(UreqPackageTransport::new()),
        )
    } else {
        ClientPackages::offline(config.cache_dir().to_path_buf(), config.version().clone())
    })
}

/// Reads one client content file, preferring an explicit path.
fn read_package_file(
    packages: &ClientPackages,
    relative: &str,
    explicit: Option<&Path>,
) -> Result<Vec<u8>, AppError> {
    if let Some(path) = explicit {
        return std::fs::read(path).map_err(|error| AppError::Io {
            path: path.to_path_buf(),
            message: error.to_string(),
        });
    }
    let candidates = rbx_assets::candidate_packages(relative);
    if candidates.is_empty() {
        return Err(AppError::Package(format!(
            "no client package carries {relative}"
        )));
    }
    let mut last_error = None;
    for package in candidates {
        match packages.ensure_package(package.name) {
            Ok(()) => {}
            Err(error) => {
                last_error = Some(format!("{}: {error}", package.name));
                continue;
            }
        }
        let path = packages.cache().extra_content_root().join(relative);
        match std::fs::read(&path) {
            Ok(bytes) => return Ok(bytes),
            Err(error) => last_error = Some(format!("{}: {error}", path.display())),
        }
    }
    Err(AppError::Package(last_error.unwrap_or_else(|| {
        format!("no client package carries {relative}")
    })))
}

/// Loads the caller's credential when one was supplied.
fn load_credential(options: &AppOptions) -> Result<Option<SessionCredential>, AppError> {
    let Some(file) = options.credential_file.as_deref() else {
        // The command line names a file; the environment variable is only
        // consulted when no file was named, which the auth loader does when
        // given `None`. For the app, an unset environment is not an error.
        if std::env::var_os(auth::CREDENTIAL_ENV).is_none() {
            return Ok(None);
        }
        return auth::load_credential(None)
            .map(Some)
            .map_err(|error| AppError::Io {
                path: PathBuf::from(auth::CREDENTIAL_ENV),
                message: error.to_string(),
            });
    };
    auth::load_credential(Some(file))
        .map(Some)
        .map_err(|error| AppError::Io {
            path: file.to_path_buf(),
            message: error.to_string(),
        })
}

/// The project root the content host resolves `rbxlocal://` against.
fn project_root(options: &AppOptions) -> PathBuf {
    options
        .asset_cache_dir
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Creates the app DataModel's `Players.LocalPlayer`.
fn install_local_player(dom: &rbx_dom::Dom, user: &LocalUser) -> Result<Instance, AppError> {
    let players = dom
        .root()
        .get_service("Players")
        .map_err(EngineError::from)?
        .ok_or(AppError::Unavailable("Players"))?;
    if let Some(existing) = players
        .children()
        .into_iter()
        .find(|child| child.is_a("Player"))
    {
        let _ = existing.load_property("UserId", Variant::Int64(user.id));
        let _ = existing.load_property("DisplayName", Variant::String(user.display_name.clone()));
        return Ok(existing);
    }
    let player = dom.create_for_load("Player").map_err(EngineError::Dom)?;
    player
        .load_property("Name", Variant::String(user.name.clone()))
        .map_err(EngineError::Dom)?;
    player
        .load_property("DisplayName", Variant::String(user.display_name.clone()))
        .map_err(EngineError::Dom)?;
    player
        .load_property("UserId", Variant::Int64(user.id))
        .map_err(EngineError::Dom)?;
    player
        .load_property("AccountAge", Variant::Int32(365))
        .map_err(EngineError::Dom)?;
    player
        .set_parent(Some(&players))
        .map_err(EngineError::Dom)?;
    if player.find_first_child("PlayerGui", false).is_none()
        && let Ok(player_gui) = dom.create_for_load("PlayerGui")
    {
        let _ = player_gui.set_name("PlayerGui");
        let _ = player_gui.set_parent(Some(&player));
    }
    Ok(player)
}

/// Restores the signed-in user into the app's persisted store before the
/// shell starts, as the native client does after login.
fn seed_app_storage(context: &mut rbx_script::ScriptContext, user: &LocalUser, locale: &str) {
    for (key, value) in [
        ("UserId", user.id.to_string()),
        ("Username", user.name.clone()),
        ("DisplayName", user.display_name.clone()),
        ("Membership", "None".to_owned()),
        ("IsUnder13", "false".to_owned()),
        ("WebLogin", "1".to_owned()),
        ("CountryCode", "US".to_owned()),
        ("RobloxLocaleId", locale.to_owned()),
        ("SignupActionRequired", "false".to_owned()),
    ] {
        context.set_local_storage_item(key, value);
    }
}

/// The app DataModel's networking seam: one local player, no transport.
struct AppNetwork {
    local_player: Ref,
    /// The local player's `PlayerAdded` signal is delivered on the first
    /// frame, as the native client does when login completes after boot.
    pending_added: bool,
}

impl NetworkService for AppNetwork {
    fn local_player(&self) -> Option<Ref> {
        Some(self.local_player)
    }

    fn receive(&mut self) -> Result<(), NetworkError> {
        Ok(())
    }

    fn take_events(&mut self) -> Vec<NetworkEvent> {
        if std::mem::take(&mut self.pending_added) {
            vec![NetworkEvent::PlayerAdded(self.local_player)]
        } else {
            Vec::new()
        }
    }

    fn send(&mut self) -> Result<(), NetworkError> {
        Ok(())
    }

    fn fire_server(
        &mut self,
        _remote: Ref,
        _args: RemoteArgs,
        _reliable: bool,
    ) -> Result<(), NetworkError> {
        Ok(())
    }

    fn fire_client(
        &mut self,
        _player: Ref,
        _remote: Ref,
        _args: RemoteArgs,
        _reliable: bool,
    ) -> Result<(), NetworkError> {
        Ok(())
    }

    fn fire_all_clients(
        &mut self,
        _remote: Ref,
        _args: RemoteArgs,
        _reliable: bool,
    ) -> Result<(), NetworkError> {
        Ok(())
    }

    fn invoke_server(
        &mut self,
        _remote: Ref,
        _args: RemoteArgs,
    ) -> Result<RemoteCall, NetworkError> {
        Err(NetworkError::Rejected(
            "the app DataModel is not connected to a server".to_owned(),
        ))
    }

    fn invoke_client(
        &mut self,
        _player: Ref,
        _remote: Ref,
        _args: RemoteArgs,
    ) -> Result<RemoteCall, NetworkError> {
        Err(NetworkError::Rejected(
            "the app DataModel is not connected to a server".to_owned(),
        ))
    }

    fn respond(
        &mut self,
        _call: RemoteCall,
        _result: Result<RemoteArgs, String>,
    ) -> Result<(), NetworkError> {
        Ok(())
    }

    fn set_event_handler(&mut self, _remote: Ref, _connected: bool) -> Result<(), NetworkError> {
        Ok(())
    }

    fn set_function_ready(&mut self, _remote: Ref, _ready: bool) -> Result<(), NetworkError> {
        Ok(())
    }
}

/// The app DataModel as a [`PlayHost`].
struct AppHost {
    app: App,
    session_check_subscribers: usize,
    session_check_delivered: bool,
}

impl AppHost {
    fn new(app: App) -> Self {
        Self {
            app,
            session_check_subscribers: 0,
            session_check_delivered: false,
        }
    }

    fn deliver_session_check(&mut self) {
        let subscribers = self
            .app
            .engine()
            .context()
            .message_subscription_count("SessionCheckStatusChanged");
        if subscribers == 0
            || (self.session_check_delivered && subscribers <= self.session_check_subscribers)
        {
            self.session_check_subscribers = subscribers;
            return;
        }
        let result = self.app.session_check;
        let Ok(payload) = self.app.engine().context().create_table() else {
            return;
        };
        let _ = payload.set("status", result.status);
        let _ = payload.set("httpStatusCode", result.http_status);
        if let Some(error) = result.error_status {
            let _ = payload.set("errorStatus", error);
        }
        if self
            .app
            .engine_mut()
            .context_mut()
            .publish_message("SessionCheckStatusChanged", &payload)
            .is_ok()
        {
            self.session_check_delivered = true;
        }
        self.session_check_subscribers = subscribers;
    }
}

impl PlayHost for AppHost {
    fn engine(&self) -> &Engine {
        self.app.engine()
    }

    fn engine_mut(&mut self) -> &mut Engine {
        self.app.engine_mut()
    }

    fn push_input(&mut self, events: Vec<rbx_input::HostEvent>) {
        self.app.engine_mut().push_input(events);
    }

    fn set_client_size(&mut self, size: Vector2) -> Result<(), PlayError> {
        self.app
            .engine_mut()
            .set_client_size(size)
            .map_err(PlayError::Engine)
    }

    fn set_gui_inset(&mut self, inset: Vector2) {
        self.app.engine_mut().set_gui_inset(inset);
    }

    fn advance(&mut self, delta: f64) {
        self.app.engine_mut().advance(delta);
        self.deliver_session_check();
        if let Err(error) = self.app.answer_messages() {
            eprintln!("app message bus: {error}");
        }
    }

    fn health(&mut self) -> Result<(), PlayError> {
        Ok(())
    }

    fn drain_output(&mut self) -> HostOutput {
        let mut output = HostOutput::default();
        for record in self.app.engine_mut().take_output() {
            match record.kind {
                rbx_script::OutputKind::Print => output.stdout.push(record.text),
                rbx_script::OutputKind::Warn => {
                    output.stderr.push(format!("warning: {}", record.text));
                }
            }
        }
        for record in self.app.engine_mut().take_errors() {
            output.stderr.push(format!("error: {}", record.message));
            let trace = record.trace.trim_end();
            if !trace.is_empty() {
                output.stderr.push(trace.to_owned());
            }
        }
        output
    }
}

/// Writes the app's captured output to the given streams.
pub fn emit_output(
    app: &mut App,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> io::Result<()> {
    for record in app.engine_mut().take_output() {
        match record.kind {
            rbx_script::OutputKind::Print => writeln!(stdout, "{}", record.text)?,
            rbx_script::OutputKind::Warn => writeln!(stderr, "warning: {}", record.text)?,
        }
    }
    for record in app.engine_mut().take_errors() {
        writeln!(stderr, "error: {}", record.message)?;
        let trace = record.trace.trim_end();
        if !trace.is_empty() {
            writeln!(stderr, "{trace}")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_options_target_the_pinned_client() {
        let options = AppOptions::new();
        assert!(options.content_packages);
        assert_eq!(
            options.packages().version().version(),
            rbx_assets::PINNED_CLIENT_VERSION
        );
    }

    /// A minimal place with only a Workspace service.
    fn synthetic_place() -> Vec<u8> {
        br#"<roblox version="4"><Item class="Workspace" referent="R1"><Properties><string name="Name">Workspace</string></Properties></Item></roblox>"#.to_vec()
    }

    #[test]
    fn a_synthetic_app_patch_boots_and_starts_the_starter() {
        let starter = r#"
            local players = game:GetService("Players")
            players:SetLocalPlayerInfo(42, "Probe", "Probe Display", 7, true)
            local marker = Instance.new("StringValue")
            marker.Name = "LuaAppStarted"
            marker.Value = tostring(players.LocalPlayer.UserId)
            marker.Parent = game:GetService("CoreGui")
        "#;
        let patch = rbx_coregui::app::AppPatch::from_text_entries([(
            "CoreScripts/LuaAppStarterScript".to_owned(),
            "ModuleScript".to_owned(),
            Some(starter.to_owned()),
        )]);
        let mut options = AppOptions::new();
        options.fetch_assets = false;
        options.content_packages = false;
        let app = App::boot_with_patch(&options, &synthetic_place(), patch).expect("app boot");
        assert!(
            app.engine().errors().is_empty(),
            "uncaught errors: {:?}",
            app.engine().errors()
        );
        let core = rbx_coregui::core_gui_root(&app.engine().context().dom())
            .expect("the app DataModel has CoreGui");
        assert!(
            core.descendants()
                .iter()
                .any(|node| node.name() == "LuaAppStarted"),
            "the starter script ran"
        );
        let dom = app.engine().context().dom();
        let players = dom
            .root()
            .get_service("Players")
            .expect("Players lookup")
            .expect("the app DataModel has Players");
        let player = players
            .find_first_child_which_is_a("Player", false)
            .expect("the app DataModel has a local player");
        assert_eq!(player.get_property("UserId"), Some(Variant::Int64(42)));
        assert!(
            core.descendants()
                .iter()
                .any(|node| node.name() == "LuaAppStarted"
                    && node.get_property("Value") == Some(Variant::String("42".to_owned()))),
            "SetLocalPlayerInfo reached the local player"
        );
    }

    #[test]
    fn the_host_answers_the_credentials_availability_request() {
        let starter = r#"
            local bus = game:GetService("MessageBusService")
            local response = bus:GetMessageId("Credentials", "isAvailableResponse")
            bus:Subscribe(response, function(payload)
                print("available", tostring(payload.isAvailable), tostring(payload.FIDO2 and payload.FIDO2.isAvailable))
            end, false, false)
            local request = bus:GetMessageId("Credentials", "isAvailableRequest")
            bus:Publish(request, { credentialType = "FIDO2" })
        "#;
        let patch = rbx_coregui::app::AppPatch::from_text_entries([(
            "CoreScripts/LuaAppStarterScript".to_owned(),
            "ModuleScript".to_owned(),
            Some(starter.to_owned()),
        )]);
        let mut options = AppOptions::new();
        options.fetch_assets = false;
        options.content_packages = false;
        let mut app = App::boot_with_patch(&options, &synthetic_place(), patch).expect("app boot");
        app.answer_messages().expect("host answers the bus");
        let printed: Vec<String> = app
            .engine_mut()
            .take_output()
            .into_iter()
            .map(|record| record.text)
            .collect();
        assert_eq!(printed, vec!["available false false"]);
        assert!(
            app.engine().errors().is_empty(),
            "{:?}",
            app.engine().errors()
        );
    }

    #[test]
    fn the_host_delivers_the_session_check_to_a_late_subscriber() {
        let starter = r#"
            local bus = game:GetService("MessageBusService")
            bus:Subscribe("SessionCheckStatusChanged", function(payload)
                print(payload.status, tostring(payload.httpStatusCode))
            end, false, false)
        "#;
        let patch = rbx_coregui::app::AppPatch::from_text_entries([(
            "CoreScripts/LuaAppStarterScript".to_owned(),
            "ModuleScript".to_owned(),
            Some(starter.to_owned()),
        )]);
        let mut options = AppOptions::new();
        options.fetch_assets = false;
        options.content_packages = false;
        let mut app = App::boot_with_patch(&options, &synthetic_place(), patch).expect("app boot");
        app.session_check = SessionCheckResult::success();
        let mut host = AppHost::new(app);
        host.deliver_session_check();
        let printed: Vec<String> = host
            .app
            .engine_mut()
            .take_output()
            .into_iter()
            .map(|record| record.text)
            .collect();
        assert_eq!(printed, vec!["Success 200"]);
        assert!(host.app.engine().errors().is_empty());
    }

    #[test]
    fn a_missing_credential_is_not_an_error() {
        let options = AppOptions::new();
        if std::env::var_os(auth::CREDENTIAL_ENV).is_none() {
            assert!(load_credential(&options).unwrap().is_none());
        }
    }
}
