//! The `player` command line: a headless rustblox place runner and the
//! windowed `play` client.

mod corescripts;

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration as RetryDuration;

use std::cell::RefCell;
use std::rc::Rc;

use player::client::{
    self, HeadlessCapture, HeadlessLimit, HeadlessOptions, PlayError, PlayOptions,
};
use player::engine::auth::{self, JobId, PlaceTarget, TicketProvider};
use player::engine::live::TransportChoice;
use player::engine::{
    self, AvatarConfig, AvatarHost, ClientPackageConfig, ContentConfig, ContentHost, Engine,
    EngineError, RemoteConfig, ServicesConfig, ServicesHost, Session,
};
use rbx_assets::ClientVersion;
use rbx_coregui::CoreScriptOrigin;
use rbx_script::{OutputKind, ScriptContextKind};
use rbx_services::{BudgetPolicy, MarketplacePolicy, TeleportPolicy};

/// Frames advanced after boot when `--frames` is absent.
const DEFAULT_FRAMES: u64 = 60;
/// Simulated seconds per frame when `--dt` is absent.
const DEFAULT_DT: f64 = 1.0 / 60.0;
/// Window client width when `--width` is absent.
const DEFAULT_WIDTH: u32 = 1280;
/// Window client height when `--height` is absent.
const DEFAULT_HEIGHT: u32 = 720;
/// Frame-rate cap when `--fps-cap` is absent.
const DEFAULT_FPS_CAP: u32 = client::timing::DEFAULT_FPS_CAP;
/// In-process clients when `--session-clients` is absent.
const DEFAULT_SESSION_CLIENTS: usize = 1;

const HELP: &str = "\
rustblox player: headless place runner and windowed client

Usage:
  player run <place.rbxl|place.rbxlx|model.rbxm|model.rbxmx> [options]
  player session <place> [options]
  player play <place> [options]
  player play <place> --headless [--size WxH] [--frames N | --until-input-done]
  player play --join <ID> [options]
  player auth-ticket --place <ID> [--credential-file <FILE>]
  player join <PLACE_ID> [--credential-file <FILE>] [--job <ID>] [--teleport]
              [--frames N] [--headless [--size WxH] [--input-script F]
              [--capture N:PATH] [--corescripts roblox]]
  player join --place <ID> [options]   (equivalent)
  player app [--headless]
  player launch <URI> [options]
  player corescripts list --from <FILE|DIR> [--packages <FILE|DIR>]
  player corescripts extract --from <FILE|DIR> [--out <DIR>]
  player corescripts fetch-source [--version <V>] [--cache-dir <DIR>]

Launch options (`player launch --help` lists them all):
  --headless         Run the launched client offscreen
  --frames <N>       Headless frames after the join
  --credential-file <FILE>  Web session for the join (not needed with a
                     redeemable launch URI ticket)
  --dry-run          Parse and print the redacted launch plan

Run options:
  --frames <N>       Frames to advance after boot (default 60)
  --dt <SECONDS>     Simulated seconds per frame (default 1/60)
  --context <KIND>   Script context: server or client (default server)
  --content-dir <DIR>  Local content directory (default <place-directory>/content)
  --fetch-assets <on|off>  Fetch public assets from Roblox (default on for play, off otherwise)
  --asset-cache-dir <DIR>  Asset cache directory (default ./rbx-assets-cache)
  --user-id <ID>     Public Roblox user whose avatar the first player receives
  --credential-file <FILE>  Send the session cookie to Roblox asset and avatar
                     hosts (memory only; default anonymous)
  --content-packages <on|off>  Fetch official client content packages on demand
                     (default on for play, off otherwise)
  --content-cache-dir <DIR>  Client package cache (default ./rbx-corescripts-cache)
  --fflag <NAME=VALUE>  Override one fast flag (repeatable; Roblox core scripts only)
  --client-version-upload <HASH>  Override the pinned client deploy hash
  --corescripts-dir <DIR>  Load *.luau core scripts from DIR instead of the embedded set
  --corescripts <MODE>  Core UI source: roblox, rustblox or auto (default auto)
  --corescripts-source <MODE>  Modules the Studio package omits: studio, compiled or auto
                     (default auto: compiled when the player patch is present)
  --playerscripts <MODE>  Default player scripts: roblox, rustblox or auto (default auto)
  --locale <ID>      Client locale for LocalizationService (default en-us)
  --data-dir <DIR>   Root of persistent service state (default ./rbx-data)
  --data-reset       Delete rustblox-owned service state before start
  --test-mode        Deterministic service clock and seeded randomness
  --seed <N>         Deterministic RNG seed (decimal or 0x hex)
  --clock-epoch-ms <N>  Service-time origin
  --budget-policy <enforce|off>  DataStore budget policy (default enforce)
  --memorystore-quota <enforce|off>  MemoryStore quotas (default off)
  --http-allow       Permit real sockets (default off)
  --http-enabled     Initial HttpService.HttpEnabled (default off)
  --teleport-policy <deny|local>  Teleport offline policy (default deny)
  --marketplace-policy <deny|local>  Marketplace offline policy (default deny)
  --places-manifest <FILE>  Local place catalogue for teleports
  --marketplace-catalog <FILE>  Local product catalogue
  --shutdown-timeout <SECONDS>  BindToClose wait budget (default 30)
  --exit-on-empty    Close with ServerEmpty when the last player leaves
  --strict           Exit with status 3 when a script error was uncaught
  --verbose          Report import skips and notes on stderr
  --join <ID>        Join this live place and run its client replica
  -h, --help         Print this help

Auth-ticket and join options:
  --place <ID>       Target place id (required for auth-ticket and join)
  --credential-file <FILE>
                     Read the .ROBLOSECURITY value from FILE (default: RUSTBLOX_ROBLOX_COOKIE)
  --join-ticket-key-file <FILE>
                     Open EncryptedServerFields with a caller-supplied 32-byte
                     P-256 scalar (base64 or hex); the official scalar's source
                     is OPEN and this hook is for interop with supplied material
  --job <ID>         Join a specific server job
  --teleport         Mark the join as a teleport
  --transport <MODE> auto, raknet or rtcio (default auto: RbxTransport)
                     RtcIo knobs (environment): RUSTBLOX_RTCIO_ITEM_WRAPPER=1
                     (<type>:<seq>), RUSTBLOX_RTCIO_LOG_BYTES=1
  --join <ID>        Join this live place and run its client replica
  --frames <N>       Frames to advance after the live join (default 60)
  --headless         Render the live replica offscreen (join only)
  --size WxH         Offscreen size for `join --headless` (default 1280x720)
  --input-script F   Input timeline for `join --headless`
  --capture N:PATH   Capture frame N to PATH for `join --headless`
  --corescripts MODE Core UI source for `join --headless`: roblox, rustblox or auto
  -h, --help         Print this help

Session options:
  --clients <N>      Client contexts to join (default 1)
  --frames <N>       Frames to advance (default 60)
  --dt <SECONDS>     Simulated seconds per frame (default 1/60)
  --content-dir <DIR>  Local content directory (default <place-directory>/content)
  --fetch-assets <on|off>  Fetch public assets from Roblox (default on for play, off otherwise)
  --asset-cache-dir <DIR>  Asset cache directory (default ./rbx-assets-cache)
  --user-id <ID>     Public Roblox user whose avatar the first player receives
  --credential-file <FILE>  Send the session cookie to Roblox asset and avatar
                     hosts (memory only; default anonymous)
  --content-packages <on|off>  Fetch official client content packages on demand
                     (default on for play, off otherwise)
  --content-cache-dir <DIR>  Client package cache (default ./rbx-corescripts-cache)
  --fflag <NAME=VALUE>  Override one fast flag (repeatable; Roblox core scripts only)
  --client-version-upload <HASH>  Override the pinned client deploy hash
  --corescripts-dir <DIR>  Load *.luau core scripts from DIR instead of the embedded set
  --corescripts <MODE>  Core UI source: roblox, rustblox or auto (default auto)
  --corescripts-source <MODE>  Modules the Studio package omits: studio, compiled or auto
                     (default auto: compiled when the player patch is present)
  --playerscripts <MODE>  Default player scripts: roblox, rustblox or auto (default auto)
  --locale <ID>      Client locale for LocalizationService (default en-us)
  --data-dir <DIR>   Root of persistent service state (default ./rbx-data)
  --data-reset       Delete rustblox-owned service state before start
  --test-mode        Deterministic service clock and seeded randomness
  --seed <N>         Deterministic RNG seed (decimal or 0x hex)
  --clock-epoch-ms <N>  Service-time origin
  --budget-policy <enforce|off>  DataStore budget policy (default enforce)
  --memorystore-quota <enforce|off>  MemoryStore quotas (default off)
  --http-allow       Permit real sockets (default off)
  --http-enabled     Initial HttpService.HttpEnabled (default off)
  --teleport-policy <deny|local>  Teleport offline policy (default deny)
  --marketplace-policy <deny|local>  Marketplace offline policy (default deny)
  --places-manifest <FILE>  Local place catalogue for teleports
  --marketplace-catalog <FILE>  Local product catalogue
  --shutdown-timeout <SECONDS>  BindToClose wait budget (default 30)
  --exit-on-empty    Close with ServerEmpty when the last player leaves
  --strict           Exit with status 3 when a script error was uncaught
  --verbose          Report import skips and notes on stderr
  --join <ID>        Join this live place and run its client replica
  -h, --help         Print this help

CoreScripts pack:
  --from <PATH>      Client executable, model, extracontent-models.zip, APK or install directory
  --packages <PATH>  ExtraContent directory or extracontent-models.zip
  --out <DIR>        Output tree (default rbx-corescripts-cache/<version>/tree)
  --cache-dir <DIR>  Cache root for fetch-source (default rbx-corescripts-cache)
  --version <V>      Version for the default path, cache lookup or Studio build

Play options:
  --width <PIXELS>   Window client width in logical pixels (default 1280)
  --height <PIXELS>  Window client height in logical pixels (default 720)
  --fps-cap <N>      Frames per second cap; 0 disables the cap (default 60)
  --session-clients <N>
                     Client contexts to join; at least 1 (default 1)
  --mute             Mute the system audio output
  --audio <auto|null>  Mixer output: a system device, or no device
  --audio-capture <FILE.wav>  Record the mixed stereo output (null backend)
  --content-dir <DIR>  Local content directory (default <place-directory>/content)
  --fetch-assets <on|off>  Fetch public assets from Roblox (default on for play, off otherwise)
  --asset-cache-dir <DIR>  Asset cache directory (default ./rbx-assets-cache)
  --user-id <ID>     Public Roblox user whose avatar the first player receives
  --credential-file <FILE>  Send the session cookie to Roblox asset and avatar
                     hosts (memory only; default anonymous)
  --content-packages <on|off>  Fetch official client content packages on demand
                     (default on for play, off otherwise)
  --content-cache-dir <DIR>  Client package cache (default ./rbx-corescripts-cache)
  --fflag <NAME=VALUE>  Override one fast flag (repeatable; Roblox core scripts only)
  --client-version-upload <HASH>  Override the pinned client deploy hash
  --corescripts-dir <DIR>  Load *.luau core scripts from DIR instead of the embedded set
  --corescripts <MODE>  Core UI source: roblox, rustblox or auto (default auto)
  --corescripts-source <MODE>  Modules the Studio package omits: studio, compiled or auto
                     (default auto: compiled when the player patch is present)
  --playerscripts <MODE>  Default player scripts: roblox, rustblox or auto (default auto)
  --locale <ID>      Client locale for LocalizationService (default en-us)
  --data-dir <DIR>   Root of persistent service state (default ./rbx-data)
  --data-reset       Delete rustblox-owned service state before start
  --test-mode        Deterministic service clock and seeded randomness
  --seed <N>         Deterministic RNG seed (decimal or 0x hex)
  --clock-epoch-ms <N>  Service-time origin
  --budget-policy <enforce|off>  DataStore budget policy (default enforce)
  --memorystore-quota <enforce|off>  MemoryStore quotas (default off)
  --http-allow       Permit real sockets (default off)
  --http-enabled     Initial HttpService.HttpEnabled (default off)
  --teleport-policy <deny|local>  Teleport offline policy (default deny)
  --marketplace-policy <deny|local>  Marketplace offline policy (default deny)
  --places-manifest <FILE>  Local place catalogue for teleports
  --marketplace-catalog <FILE>  Local product catalogue
  --shutdown-timeout <SECONDS>  BindToClose wait budget (default 30)
  --exit-on-empty    Close with ServerEmpty when the last player leaves
  --join <ID>        Join this live place and open its client replica
  --headless         Render offscreen; no window or display is opened
  --size <WxH>       Offscreen render size in pixels (default 1280x720)
  --profile-frames   Print a per-frame phase timing table after the run
                     (also RUSTBLOX_PROFILE_FRAMES=1)
  --frames <N>       Headless frames to render (default 60)
  --until-input-done Run through the last frame named by the input script
  --dt <SECONDS>     Fixed headless timestep (default 1/60)
  --input-script <FILE>  Scripted input timeline; text or JSON
  --capture <FRAME>:<PATH.png>  Capture one frame; repeatable
  --capture-every <N>  Capture frames 0, N, 2N, ... into --capture-dir
  --capture-dir <DIR>  Directory for interval and mark captures
  --capture-on-input-mark  Capture at each `mark` line in the input script
  -h, --help         Print this help
";

fn main() -> ExitCode {
    let mut stdout = io::stdout();
    let mut stderr = io::stderr();
    match dispatch(std::env::args_os().skip(1), &mut stdout, &mut stderr) {
        Ok(code) => code,
        Err(CliError::Usage(message)) => {
            let _ = writeln!(stderr, "error: {message}");
            let _ = writeln!(stderr, "\n{HELP}");
            ExitCode::from(2)
        }
        Err(CliError::Engine(error)) => {
            let _ = writeln!(stderr, "error: {error}");
            ExitCode::from(1)
        }
        Err(CliError::Play(error)) => {
            let _ = writeln!(stderr, "error: {error}");
            ExitCode::from(1)
        }
        Err(CliError::Credential(error)) => {
            let _ = writeln!(stderr, "error: {error}");
            ExitCode::from(1)
        }
        Err(CliError::JoinTicketKey(error)) => {
            let _ = writeln!(stderr, "error: {error}");
            ExitCode::from(1)
        }
        Err(CliError::Auth(error)) => {
            let _ = writeln!(stderr, "error: {error}");
            ExitCode::from(1)
        }
        Err(CliError::Live(error)) => {
            let _ = writeln!(stderr, "error: {error}");
            ExitCode::from(1)
        }
        Err(CliError::Output(error)) => {
            let _ = writeln!(stderr, "error: {error}");
            ExitCode::from(1)
        }
        Err(CliError::Corescripts(error)) => {
            let _ = writeln!(stderr, "error: {error}");
            ExitCode::from(1)
        }
        Err(CliError::App(error)) => {
            let _ = writeln!(stderr, "error: {error}");
            ExitCode::from(1)
        }
        Err(CliError::Launch(error)) => {
            let _ = writeln!(stderr, "error: {error}");
            ExitCode::from(1)
        }
    }
}

/// A command line or runtime failure.
#[derive(Debug)]
enum CliError {
    /// The arguments do not form a valid invocation.
    Usage(String),
    /// Loading or booting the place failed.
    Engine(EngineError),
    /// The windowed client could not open or run.
    Play(PlayError),
    /// The caller-supplied credential could not be loaded.
    Credential(auth::CredentialError),
    /// The caller-supplied join ticket scalar could not be loaded.
    JoinTicketKey(auth::JoinTicketKeyError),
    /// Ticket acquisition failed.
    Auth(auth::TicketError),
    /// The live client join or run failed.
    Live(engine::live::LiveError),
    /// Writing host output failed.
    Output(io::Error),
    /// Reading or writing a CoreScripts pack failed.
    Corescripts(String),
    /// The Lua app shell failed.
    App(String),
    /// The launcher URI or launch client failed.
    Launch(String),
}

/// A parsed invocation.
#[derive(Debug)]
enum Invocation {
    /// Print the help text and exit successfully.
    Help,
    /// Run a place with these options.
    Run(RunOptions),
    /// Run one server and its clients in-process.
    Session(SessionOptions),
    /// Open a window over an in-process client session.
    Play(PlayOptions, ServiceOptions),
    /// Render an in-process client session offscreen.
    PlayHeadless(PlayOptions, ServiceOptions, HeadlessOptions),
    /// Acquire a ticket, join the live place and open its client window.
    PlayJoin(LivePlayOptions),
    /// Acquire and print one place ticket.
    AuthTicket(TicketOptions),
    /// Acquire a ticket and run the live client replica.
    Join(TicketOptions),
    /// Acquire a ticket and render the live replica offscreen.
    JoinHeadless(LiveJoinOptions),
}

/// Options for the ticket-acquisition commands.
#[derive(Debug)]
struct TicketOptions {
    place_id: i64,
    credential_file: Option<PathBuf>,
    join_ticket_key: Option<PathBuf>,
    job_id: Option<JobId>,
    teleport: bool,
    frames: u64,
    transport: TransportChoice,
}

impl TicketOptions {
    /// Builds the place target described by the flags.
    fn target(&self) -> PlaceTarget {
        PlaceTarget {
            place_id: self.place_id,
            job_id: self.job_id.clone(),
            teleport: self.teleport,
        }
    }
}

/// Options for a windowed live join.
#[derive(Debug)]
struct LivePlayOptions {
    /// Ticket acquisition and the target place.
    ticket: TicketOptions,
    /// Window, render and audio settings; `play.place` is unused and the
    /// presented-frame limit comes from `play.max_frames`.
    play: PlayOptions,
}

/// Options for `player join --headless`.
#[derive(Debug)]
struct LiveJoinOptions {
    /// Ticket acquisition and the target place.
    ticket: TicketOptions,
    /// Content, core scripts, locale and audio; `play.place` is unused.
    play: PlayOptions,
    /// Offscreen size, input script, captures and frame limit.
    headless: HeadlessOptions,
}

/// Options for one headless run.
#[derive(Debug)]
struct RunOptions {
    place: PathBuf,
    credential_file: Option<PathBuf>,
    frames: u64,
    dt: f64,
    kind: ScriptContextKind,
    content_dir: Option<PathBuf>,
    fetch_assets: bool,
    asset_cache_dir: PathBuf,
    user_id: Option<i64>,
    content_packages: bool,
    content_cache_dir: PathBuf,
    client_version: Option<ClientVersion>,
    corescripts_dir: Option<PathBuf>,
    corescripts_source: Option<PathBuf>,
    corescripts_origin: CoreScriptOrigin,
    locale: String,
    flag_overrides: Vec<(String, String)>,
    services: ServiceOptions,
    strict: bool,
    verbose: bool,
}

/// Whether a command accepts the offscreen-play options.
///
/// `join --headless` renders the live replica through the same frame, input
/// and capture machinery as `play --headless`, so the two commands share the
/// option set. A plain `join` rejects them after parsing.
fn play_like(command: Command) -> bool {
    matches!(command, Command::Play | Command::Join)
}

/// Host settings for the local server data services.
#[derive(Debug, Clone, Default)]
struct ServiceOptions {
    data_dir: Option<PathBuf>,
    data_reset: bool,
    test_mode: bool,
    seed: Option<u64>,
    clock_epoch_ms: Option<i64>,
    budget_policy: Option<BudgetPolicy>,
    memorystore_quota: bool,
    http_allow: bool,
    http_enabled: bool,
    teleport_policy: Option<TeleportPolicy>,
    marketplace_policy: Option<MarketplacePolicy>,
    places_manifest: Option<PathBuf>,
    marketplace_catalog: Option<PathBuf>,
    shutdown_timeout: Option<f64>,
    exit_on_empty: bool,
}

impl ServiceOptions {
    /// Builds the service configuration from the parsed flags.
    fn config(&self) -> ServicesConfig {
        let mut config = ServicesConfig::default();
        if let Some(data_dir) = &self.data_dir {
            config.data_dir = data_dir.clone();
        }
        config.test_mode = self.test_mode;
        if let Some(seed) = self.seed {
            config.seed = seed;
        }
        config.clock_epoch_ms = self.clock_epoch_ms;
        if let Some(policy) = self.budget_policy {
            config.budget_policy = policy;
        }
        config.memorystore_quota = self.memorystore_quota;
        config.http_allow = self.http_allow;
        config.http_enabled = self.http_enabled;
        if let Some(policy) = self.teleport_policy {
            config.teleport_policy = policy;
        }
        if let Some(policy) = self.marketplace_policy {
            config.marketplace_policy = policy;
        }
        config.places_manifest = self.places_manifest.clone();
        config.marketplace_catalog = self.marketplace_catalog.clone();
        if let Some(timeout) = self.shutdown_timeout {
            config.shutdown_timeout_secs = timeout;
        }
        config
    }
}

/// Options for one in-process client/server session.
#[derive(Debug)]
struct SessionOptions {
    place: PathBuf,
    credential_file: Option<PathBuf>,
    clients: usize,
    frames: u64,
    dt: f64,
    content_dir: Option<PathBuf>,
    fetch_assets: bool,
    asset_cache_dir: PathBuf,
    user_id: Option<i64>,
    content_packages: bool,
    content_cache_dir: PathBuf,
    client_version: Option<ClientVersion>,
    corescripts_dir: Option<PathBuf>,
    corescripts_source: Option<PathBuf>,
    corescripts_origin: CoreScriptOrigin,
    locale: String,
    flag_overrides: Vec<(String, String)>,
    services: ServiceOptions,
    strict: bool,
    verbose: bool,
}

fn dispatch(
    args: impl IntoIterator<Item = OsString>,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> Result<ExitCode, CliError> {
    let args: Vec<OsString> = args.into_iter().collect();
    if args
        .first()
        .and_then(|argument| argument.to_str())
        .is_some_and(|command| command == "corescripts")
    {
        return corescripts::run(&args[1..], stdout);
    }
    if args
        .first()
        .and_then(|argument| argument.to_str())
        .is_some_and(|command| command == "app")
    {
        return player::app::cli::run(&args[1..], stdout, stderr).map_err(CliError::App);
    }
    if args
        .first()
        .and_then(|argument| argument.to_str())
        .is_some_and(|command| command == "launch")
    {
        return player::launcher::run(&args[1..], stdout, stderr).map_err(CliError::Launch);
    }
    match parse(args).map_err(CliError::Usage)? {
        Invocation::Help => {
            stdout
                .write_all(HELP.as_bytes())
                .map_err(CliError::Output)?;
            Ok(ExitCode::SUCCESS)
        }
        Invocation::Run(options) => execute(options, stdout, stderr),
        Invocation::Session(options) => execute_session(options, stdout, stderr),
        Invocation::Play(options, services) => execute_play(options, services, stdout, stderr),
        Invocation::PlayHeadless(options, services, headless) => {
            execute_play_headless(options, services, headless, stdout, stderr)
        }
        Invocation::PlayJoin(options) => execute_play_join(options, stdout, stderr),
        Invocation::AuthTicket(options) => execute_auth_ticket(options, stdout),
        Invocation::Join(options) => execute_join(options, stdout, stderr),
        Invocation::JoinHeadless(options) => execute_join_headless(options, stdout, stderr),
    }
}

/// Acquires one place ticket and prints the redacted diagnostic report.
fn execute_auth_ticket(
    options: TicketOptions,
    stdout: &mut impl Write,
) -> Result<ExitCode, CliError> {
    let credential =
        auth::load_credential(options.credential_file.as_deref()).map_err(CliError::Credential)?;
    let mut provider =
        auth::LiveTicketProvider::new(auth::UreqTicketHttp::new(), auth::SystemTicketClock);
    let ticket = provider
        .place_ticket(&credential, &options.target())
        .map_err(CliError::Auth)?;
    auth::write_ticket_report(&ticket, stdout).map_err(CliError::Output)?;
    Ok(ExitCode::SUCCESS)
}

/// Loads a caller-supplied join ticket scalar and opens the envelope.
///
/// The scalar is never logged or stored beyond this call. A successful open
/// prints only that fact; the decrypted fields stay inside the ticket.
fn apply_join_ticket_key(
    ticket: auth::PlaceTicket,
    key_file: Option<&Path>,
    stdout: &mut impl Write,
) -> Result<auth::PlaceTicket, CliError> {
    let Some(path) = key_file else {
        return Ok(ticket);
    };
    let scalar = auth::load_join_ticket_key(path).map_err(CliError::JoinTicketKey)?;
    let ticket = ticket
        .with_join_ticket_key(&scalar)
        .map_err(CliError::Auth)?;
    writeln!(stdout, "join ticket: EncryptedServerFields opened").map_err(CliError::Output)?;
    Ok(ticket)
}

/// Acquires one ticket, joins the live place and runs its client replica.
fn execute_join(
    options: TicketOptions,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> Result<ExitCode, CliError> {
    let credential =
        auth::load_credential(options.credential_file.as_deref()).map_err(CliError::Credential)?;
    let mut provider =
        auth::LiveTicketProvider::new(auth::UreqTicketHttp::new(), auth::SystemTicketClock);
    let ticket = provider
        .place_ticket(&credential, &options.target())
        .map_err(CliError::Auth)?;
    let ticket = apply_join_ticket_key(ticket, options.join_ticket_key.as_deref(), stdout)?;
    let content = live_content_host(
        None,
        true,
        PathBuf::from("rbx-assets-cache"),
        ClientPackageConfig::new(true, "rbx-corescripts-cache", ClientVersion::pinned()),
    )
    .map_err(EngineError::from)
    .map_err(CliError::Engine)?;
    let boot = engine::live::LiveBootConfig::default();
    let mut client = engine::live::LiveClient::connect_with_content_and_boot_config_and_transport(
        &ticket,
        content,
        boot,
        options.transport,
    )
    .map_err(CliError::Live)?;
    let live_user = client.player_id();
    install_avatar_host(
        client.engine_mut(),
        true,
        Path::new("rbx-assets-cache"),
        Some(live_user),
        None,
    );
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
    .map_err(CliError::Output)?;
    write_live_output(&mut client, stdout, stderr)?;
    for _ in 0..options.frames {
        client.advance(DEFAULT_DT);
        write_live_output(&mut client, stdout, stderr)?;
    }
    Ok(ExitCode::SUCCESS)
}

/// Acquires a ticket, joins the live place and renders it offscreen.
///
/// The live client is built with the same content host, Roblox core scripts,
/// merged client flags, localizations and scripted player module the local
/// `play --headless` path uses; only the replica source differs (the server's
/// join snapshot instead of a place file).
/// Live join attempts one command may spend on a fresh ticket.
///
/// The RbxTransport edge is bimodal under load: one attempt reaches 1-RTT and
/// the join reply, the next answers only the QUIC handshake. A retry costs one
/// more single-use ticket and a few seconds; a silent first attempt otherwise
/// fails the whole command. `RUSTBLOX_JOIN_ATTEMPTS` overrides the count.
const JOIN_ATTEMPTS: u32 = 2;

/// Delay between two live join attempts.
const JOIN_RETRY_DELAY: RetryDuration = RetryDuration::from_secs(6);

fn join_attempts() -> u32 {
    std::env::var("RUSTBLOX_JOIN_ATTEMPTS")
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|value| *value > 0)
        .unwrap_or(JOIN_ATTEMPTS)
}

/// Whether a failed join left no server-side answer and is worth a retry.
///
/// A rejection is the server's verdict, and a configuration, security or
/// snapshot error repeats identically; only a transport-level failure (silent
/// edge, dead connection, expired join budget) is retried.
fn join_failure_is_transient(error: &engine::live::LiveError) -> bool {
    matches!(
        error,
        engine::live::LiveError::Timeout
            | engine::live::LiveError::Disconnected(_)
            | engine::live::LiveError::Rtcio(_)
            | engine::live::LiveError::RbxTransport(_)
    )
}

fn execute_join_headless(
    options: LiveJoinOptions,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> Result<ExitCode, CliError> {
    let credential = auth::load_credential(options.ticket.credential_file.as_deref())
        .map_err(CliError::Credential)?;
    let mut provider =
        auth::LiveTicketProvider::new(auth::UreqTicketHttp::new(), auth::SystemTicketClock);
    let version = options
        .play
        .client_version
        .clone()
        .unwrap_or_else(ClientVersion::pinned);
    let content = live_content_host(
        options.play.content_dir.clone(),
        options.play.fetch_assets,
        options.play.asset_cache_dir.clone(),
        ClientPackageConfig::new(
            options.play.content_packages,
            options.play.content_cache_dir.clone(),
            version.clone(),
        ),
    )
    .map_err(EngineError::from)
    .map_err(CliError::Engine)?;
    let core_localizations = match content.borrow().load_core_localizations() {
        Ok(tables) => tables.unwrap_or_default(),
        Err(error) => {
            writeln!(stderr, "warning: core localization tables: {error}")
                .map_err(CliError::Output)?;
            Vec::new()
        }
    };
    let client_settings = engine::load_client_flags(&engine::ClientFlagOptions {
        place: options.play.asset_cache_dir.join("live-join.rbxlx"),
        content_dir: options.play.content_dir.clone(),
        content_cache_dir: options.play.content_cache_dir.clone(),
        client_version: version.clone(),
        fetch: options.play.fetch_assets,
        command_line: options.play.flag_overrides.clone(),
    });
    let (player_scripts_source, character_scripts) =
        client::default_scripts(&options.play).map_err(CliError::Play)?;
    let boot = engine::live::LiveBootConfig {
        corescripts_dir: options.play.corescripts_dir.clone(),
        corescripts_source: options.play.corescripts_source.clone(),
        corescripts_origin: options.play.corescripts_origin,
        locale: Some(options.play.locale.clone()),
        core_localizations,
        client_settings: Some(client_settings),
        bytecode_cache: options
            .play
            .corescripts_source
            .as_ref()
            .map(|_| engine::bytecode_cache_dir(&options.play.content_cache_dir, &version)),
        touchscreen: options.play.touch,
        scripted_player_module: true,
        player_scripts_source,
        character_scripts,
    };
    // A live join can fail before the server answers: the edge goes silent,
    // the QUIC connection dies during the handshake, or the join reply never
    // arrives. Each attempt takes a fresh ticket, because a place ticket is
    // single-use (`docs/spec/join-ticket-encryption.md` §5).
    let attempts = join_attempts();
    let mut attempt = 0;
    let mut client = loop {
        attempt += 1;
        let ticket = provider
            .place_ticket(&credential, &options.ticket.target())
            .map_err(CliError::Auth)?;
        let ticket =
            apply_join_ticket_key(ticket, options.ticket.join_ticket_key.as_deref(), stdout)?;
        match engine::live::LiveClient::connect_with_content_and_boot_config_and_transport(
            &ticket,
            Rc::clone(&content),
            boot.clone(),
            options.ticket.transport,
        ) {
            Ok(client) => break client,
            Err(error) if attempt < attempts && join_failure_is_transient(&error) => {
                writeln!(
                    stderr,
                    "warning: live join attempt {attempt} of {attempts} failed ({error}); retrying"
                )
                .map_err(CliError::Output)?;
                std::thread::sleep(JOIN_RETRY_DELAY);
            }
            Err(error) => return Err(CliError::Live(error)),
        }
    };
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
    .map_err(CliError::Output)?;
    write_live_output(&mut client, stdout, stderr)?;
    client::run_join_headless(client, options.headless, stdout, stderr).map_err(CliError::Play)?;
    Ok(ExitCode::SUCCESS)
}

/// Streams one live client's capture, using the session context tag.
fn write_live_output(
    client: &mut engine::live::LiveClient,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> Result<(), CliError> {
    for record in client.take_output() {
        match record.kind {
            OutputKind::Print => {
                writeln!(stdout, "[client1] {}", record.text).map_err(CliError::Output)?;
            }
            OutputKind::Warn => {
                writeln!(stderr, "warning: [client1] {}", record.text).map_err(CliError::Output)?;
            }
        }
    }
    for record in client.take_errors() {
        writeln!(stderr, "error: [client1] {}", record.message).map_err(CliError::Output)?;
        let trace = record.trace.trim_end();
        if !trace.is_empty() {
            writeln!(stderr, "{trace}").map_err(CliError::Output)?;
        }
    }
    for error in client.take_network_errors() {
        writeln!(stderr, "warning: [client1] network: {error}").map_err(CliError::Output)?;
    }
    Ok(())
}

/// Installs the avatar fetcher on one engine.
/// Loads the explicit session credential for authenticated fetches.
///
/// Only an explicit `--credential-file` is used; an absent file keeps every
/// fetch anonymous. The value lives in memory for this run only.
fn load_fetch_auth(path: Option<&Path>) -> Result<Option<auth::FetchAuth>, CliError> {
    let Some(path) = path else {
        return Ok(None);
    };
    auth::load_credential(Some(path))
        .map(|credential| Some(auth::FetchAuth::new(credential)))
        .map_err(CliError::Credential)
}

/// Installs the avatar fetcher on one engine.
fn install_avatar_host(
    engine: &mut Engine,
    fetch_assets: bool,
    cache_dir: &Path,
    identity: Option<i64>,
    auth: Option<auth::FetchAuth>,
) {
    let mut host =
        AvatarHost::new(AvatarConfig::new(fetch_assets, cache_dir.to_path_buf()).with_auth(auth));
    host.set_identity(identity);
    engine.set_avatar_host(host);
}

/// Loads the place, boots the chosen script context and advances its frames,
/// streaming captured output as it is produced.
fn execute(
    options: RunOptions,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> Result<ExitCode, CliError> {
    let loaded = engine::load_place_file(&options.place).map_err(CliError::Engine)?;
    if options.verbose {
        for line in engine::import_report_lines(&loaded.report) {
            writeln!(stderr, "import: {line}").map_err(CliError::Output)?;
        }
        for line in engine::diagnostic_lines(&loaded.diagnostics) {
            writeln!(stderr, "{line}").map_err(CliError::Output)?;
        }
    }

    let fetch_auth = load_fetch_auth(options.credential_file.as_deref())?;
    let config = ContentConfig::resolve(&options.place, options.content_dir.clone())
        .map_err(EngineError::from)
        .map_err(CliError::Engine)?
        .with_remote(
            RemoteConfig::new(options.fetch_assets, options.asset_cache_dir.clone())
                .with_auth(fetch_auth.clone()),
        )
        .with_client_packages(ClientPackageConfig::new(
            options.content_packages,
            options.content_cache_dir.clone(),
            options
                .client_version
                .clone()
                .unwrap_or_else(ClientVersion::pinned),
        ));
    if options.verbose
        && let Some(note) = config.note()
    {
        writeln!(stderr, "{note}").map_err(CliError::Output)?;
    }
    let content = Rc::new(RefCell::new(
        ContentHost::new(&config)
            .map_err(EngineError::from)
            .map_err(CliError::Engine)?,
    ));
    if options.verbose {
        for warning in content.borrow().warnings() {
            writeln!(stderr, "content: {warning}").map_err(CliError::Output)?;
        }
    }
    let mut engine = Engine::with_content(loaded.dom, options.kind, Rc::clone(&content))
        .map_err(CliError::Engine)?;
    engine.context_mut().set_local_user_id(options.user_id);
    install_avatar_host(
        &mut engine,
        options.fetch_assets,
        &options.asset_cache_dir,
        options.user_id,
        fetch_auth,
    );
    let service_config = options.services.config();
    if options.services.data_reset {
        engine::reset_data_root(&service_config.data_dir)
            .map_err(EngineError::from)
            .map_err(CliError::Engine)?;
    }
    let services = ServicesHost::new(service_config)
        .map_err(EngineError::from)
        .map_err(CliError::Engine)?;
    engine.install_services(services);
    if let Some(source) = options.corescripts_source.clone() {
        engine.set_core_scripts_source(Some(source));
    } else {
        engine.set_core_scripts_dir(options.corescripts_dir.clone());
    }
    engine.set_core_scripts_origin(options.corescripts_origin);
    engine.set_locale(options.locale.clone());
    match content.borrow().load_core_localizations() {
        Ok(Some(tables)) => engine.set_core_localizations(tables),
        Ok(None) => {}
        Err(error) => eprintln!("warning: core localization tables: {error}"),
    }
    if options.corescripts_source.is_some() {
        let version = options
            .client_version
            .clone()
            .unwrap_or_else(ClientVersion::pinned);
        let settings = engine::load_client_flags(&engine::ClientFlagOptions {
            place: options.place.clone(),
            content_dir: options.content_dir.clone(),
            content_cache_dir: options.content_cache_dir.clone(),
            client_version: version.clone(),
            fetch: options.fetch_assets,
            command_line: options.flag_overrides.clone(),
        });
        if options.verbose {
            for note in settings.notes() {
                writeln!(stderr, "flags: {note}").map_err(CliError::Output)?;
            }
        }
        engine.set_core_scripts_bytecode_cache(Some(engine::bytecode_cache_dir(
            &options.content_cache_dir,
            &version,
        )));
        engine.context_mut().apply_client_settings(&settings);
    }
    engine.boot();
    emit_core_warnings(&engine, stderr)?;
    let mut uncaught = emit(&mut engine, stdout, stderr)?;
    for _ in 0..options.frames {
        engine.advance(options.dt);
        uncaught += emit(&mut engine, stdout, stderr)?;
    }
    let reason = close_reason(&engine, options.services.exit_on_empty);
    engine.shutdown(reason);
    uncaught += emit(&mut engine, stdout, stderr)?;

    if options.strict && uncaught > 0 {
        return Ok(ExitCode::from(3));
    }
    Ok(ExitCode::SUCCESS)
}

/// The close reason for an end-of-run shutdown: `ServerEmpty` only when the
/// host asked for it and no players remain.
fn close_reason(engine: &Engine, exit_on_empty: bool) -> u32 {
    if !exit_on_empty {
        return 2;
    }
    let data_model = engine.data_model();
    let empty = data_model
        .get_service("Players")
        .ok()
        .flatten()
        .is_none_or(|players| {
            !players
                .children()
                .iter()
                .any(|child| child.class_name() == "Player")
        });
    if empty { 4 } else { 2 }
}

/// Writes every record captured since the previous call, in capture order.
///
/// Returns the number of uncaught-error records written.
fn emit(
    engine: &mut Engine,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> Result<usize, CliError> {
    let output = engine.take_output();
    let errors = engine.take_errors();
    let uncaught = errors.len();
    for record in &output {
        engine::write_output(record, stdout, stderr).map_err(CliError::Output)?;
    }
    for record in &errors {
        engine::write_error(record, stderr).map_err(CliError::Output)?;
    }
    Ok(uncaught)
}

/// Loads the place and drives one server plus its clients in-process.
fn execute_session(
    options: SessionOptions,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> Result<ExitCode, CliError> {
    let loaded = engine::load_place_file(&options.place).map_err(CliError::Engine)?;
    if options.verbose {
        for line in engine::import_report_lines(&loaded.report) {
            writeln!(stderr, "import: {line}").map_err(CliError::Output)?;
        }
        for line in engine::diagnostic_lines(&loaded.diagnostics) {
            writeln!(stderr, "{line}").map_err(CliError::Output)?;
        }
    }

    let fetch_auth = load_fetch_auth(options.credential_file.as_deref())?;
    let config = ContentConfig::resolve(&options.place, options.content_dir.clone())
        .map_err(EngineError::from)
        .map_err(CliError::Engine)?
        .with_remote(
            RemoteConfig::new(options.fetch_assets, options.asset_cache_dir.clone())
                .with_auth(fetch_auth.clone()),
        )
        .with_client_packages(ClientPackageConfig::new(
            options.content_packages,
            options.content_cache_dir.clone(),
            options
                .client_version
                .clone()
                .unwrap_or_else(ClientVersion::pinned),
        ));
    if options.verbose
        && let Some(note) = config.note()
    {
        writeln!(stderr, "{note}").map_err(CliError::Output)?;
    }
    let content = Rc::new(RefCell::new(
        ContentHost::new(&config)
            .map_err(EngineError::from)
            .map_err(CliError::Engine)?,
    ));
    if options.verbose {
        for warning in content.borrow().warnings() {
            writeln!(stderr, "content: {warning}").map_err(CliError::Output)?;
        }
    }
    let service_config = options.services.config();
    if options.services.data_reset {
        engine::reset_data_root(&service_config.data_dir)
            .map_err(EngineError::from)
            .map_err(CliError::Engine)?;
    }
    let services = ServicesHost::new(service_config)
        .map_err(EngineError::from)
        .map_err(CliError::Engine)?;
    let corescripts_dir = options.corescripts_dir.clone();
    let corescripts_source = options.corescripts_source.clone();
    let corescripts_origin = options.corescripts_origin;
    let locale = options.locale.clone();
    let core_localizations = match content.borrow().load_core_localizations() {
        Ok(tables) => tables.unwrap_or_default(),
        Err(error) => {
            eprintln!("warning: core localization tables: {error}");
            Vec::new()
        }
    };
    let version = options
        .client_version
        .clone()
        .unwrap_or_else(ClientVersion::pinned);
    let client_settings = options.corescripts_source.as_ref().map(|_| {
        engine::load_client_flags(&engine::ClientFlagOptions {
            place: options.place.clone(),
            content_dir: options.content_dir.clone(),
            content_cache_dir: options.content_cache_dir.clone(),
            client_version: version.clone(),
            fetch: options.fetch_assets,
            command_line: options.flag_overrides.clone(),
        })
    });
    if options.verbose
        && let Some(settings) = client_settings.as_ref()
    {
        for note in settings.notes() {
            writeln!(stderr, "flags: {note}").map_err(CliError::Output)?;
        }
    }
    let bytecode_cache = options
        .corescripts_source
        .as_ref()
        .map(|_| engine::bytecode_cache_dir(&options.content_cache_dir, &version));
    let avatar_fetch = options.fetch_assets;
    let avatar_cache = options.asset_cache_dir.clone();
    let avatar_user = options.user_id;
    let mut session = Session::with_content_and_setups(
        loaded.dom,
        options.clients,
        options.dt,
        Some(content),
        |server| {
            server.install_services(services);
            server.set_locale(locale.clone());
            server.set_core_localizations(core_localizations.clone());
            server.context_mut().set_local_user_id(avatar_user);
            install_avatar_host(
                server,
                avatar_fetch,
                &avatar_cache,
                avatar_user,
                fetch_auth.clone(),
            );
        },
        |client| {
            if let Some(source) = corescripts_source.clone() {
                client.set_core_scripts_source(Some(source));
            } else {
                client.set_core_scripts_dir(corescripts_dir.clone());
            }
            client.set_core_scripts_origin(corescripts_origin);
            client.set_locale(locale.clone());
            client.set_core_localizations(core_localizations.clone());
            client.set_core_scripts_bytecode_cache(bytecode_cache.clone());
            if let Some(settings) = client_settings.as_ref() {
                client.context_mut().apply_client_settings(settings);
            }
            install_avatar_host(
                client,
                avatar_fetch,
                &avatar_cache,
                None,
                fetch_auth.clone(),
            );
        },
    )
    .map_err(EngineError::from)
    .map_err(CliError::Engine)?;
    for index in 0..session.client_count() {
        if let Some(client) = session.client(index) {
            emit_core_warnings(client, stderr)?;
        }
    }
    let mut uncaught = emit_session(&mut session, stdout, stderr)?;
    for _ in 0..options.frames {
        session.advance();
        uncaught += emit_session(&mut session, stdout, stderr)?;
    }
    let reason = close_reason(session.server(), options.services.exit_on_empty);
    session.server_mut().shutdown(reason);
    uncaught += emit_session(&mut session, stdout, stderr)?;

    if options.strict && uncaught > 0 {
        return Ok(ExitCode::from(3));
    }
    Ok(ExitCode::SUCCESS)
}

/// Writes the core UI loader warnings once, with the engine's other warnings.
fn emit_core_warnings(engine: &Engine, stderr: &mut impl Write) -> Result<(), CliError> {
    for warning in engine.core_gui_warnings() {
        writeln!(stderr, "warning: {warning}").map_err(CliError::Output)?;
    }
    if let Some(error) = engine.core_gui_error() {
        writeln!(stderr, "warning: core UI: {error}").map_err(CliError::Output)?;
    }
    Ok(())
}

/// Writes the session's fresh output, tagged with its context.
///
/// Returns the number of uncaught-error records written.
fn emit_session(
    session: &mut Session,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> Result<usize, CliError> {
    let output = session.take_outputs();
    let errors = session.take_errors();
    let network = session.take_network_errors();
    let uncaught = errors.len();
    for record in &output {
        match record.kind {
            OutputKind::Print => {
                writeln!(stdout, "[{}] {}", record.context, record.text)
                    .map_err(CliError::Output)?;
            }
            OutputKind::Warn => {
                writeln!(stderr, "warning: [{}] {}", record.context, record.text)
                    .map_err(CliError::Output)?;
            }
        }
    }
    for record in &errors {
        writeln!(
            stderr,
            "error: [{}] {}",
            record.context, record.record.message
        )
        .map_err(CliError::Output)?;
        let trace = record.record.trace.trim_end();
        if !trace.is_empty() {
            writeln!(stderr, "{trace}").map_err(CliError::Output)?;
        }
    }
    for (context, error) in &network {
        writeln!(stderr, "warning: [{context}] network: {error}").map_err(CliError::Output)?;
    }
    Ok(uncaught)
}

/// Opens a window over an in-process client session and runs until it closes.
fn execute_play(
    options: PlayOptions,
    services: ServiceOptions,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> Result<ExitCode, CliError> {
    let service_config = services.config();
    if services.data_reset {
        engine::reset_data_root(&service_config.data_dir)
            .map_err(EngineError::from)
            .map_err(CliError::Engine)?;
    }
    client::run_play_with_services(options, Some(service_config), stdout, stderr)
        .map_err(CliError::Play)?;
    Ok(ExitCode::SUCCESS)
}

/// Builds an in-process session and renders it offscreen without a window.
fn execute_play_headless(
    options: PlayOptions,
    services: ServiceOptions,
    headless: HeadlessOptions,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> Result<ExitCode, CliError> {
    let service_config = services.config();
    if services.data_reset {
        engine::reset_data_root(&service_config.data_dir)
            .map_err(EngineError::from)
            .map_err(CliError::Engine)?;
    }
    client::run_play_headless(options, Some(service_config), headless, stdout, stderr)
        .map_err(CliError::Play)?;
    Ok(ExitCode::SUCCESS)
}

/// Acquires a ticket, joins the live place and opens its client window.
fn execute_play_join(
    options: LivePlayOptions,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> Result<ExitCode, CliError> {
    let credential = auth::load_credential(options.ticket.credential_file.as_deref())
        .map_err(CliError::Credential)?;
    let mut provider =
        auth::LiveTicketProvider::new(auth::UreqTicketHttp::new(), auth::SystemTicketClock);
    let ticket = provider
        .place_ticket(&credential, &options.ticket.target())
        .map_err(CliError::Auth)?;
    let ticket = apply_join_ticket_key(ticket, options.ticket.join_ticket_key.as_deref(), stdout)?;
    let content = live_content_host(
        options.play.content_dir.clone(),
        options.play.fetch_assets,
        options.play.asset_cache_dir.clone(),
        ClientPackageConfig::new(
            options.play.content_packages,
            options.play.content_cache_dir.clone(),
            options
                .play
                .client_version
                .clone()
                .unwrap_or_else(ClientVersion::pinned),
        ),
    )
    .map_err(PlayError::from)
    .map_err(CliError::Play)?;
    let boot = engine::live::LiveBootConfig {
        scripted_player_module: true,
        ..engine::live::LiveBootConfig::default()
    };
    let client = engine::live::LiveClient::connect_with_content_and_boot_config_and_transport(
        &ticket,
        content,
        boot,
        options.ticket.transport,
    )
    .map_err(CliError::Live)?;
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
    .map_err(CliError::Output)?;
    client::run_play_live(client, options.play, stdout, stderr).map_err(CliError::Play)?;
    Ok(ExitCode::SUCCESS)
}

/// Builds the content host a live join uses.
///
/// A join by id has no place file, so the default local content directory is
/// `<asset-cache-dir>/content` and the cache directory is also the
/// `rbxlocal://` project root. An explicit `--content-dir` keeps the same
/// rules as [`ContentConfig::resolve`]: it is relative to the process working
/// directory and must exist. Fetching defaults on for both `play --join` and
/// the headless `join` command; `play --join` can turn it off.
fn live_content_host(
    content_dir: Option<PathBuf>,
    fetch_assets: bool,
    asset_cache_dir: PathBuf,
    packages: ClientPackageConfig,
) -> Result<Rc<RefCell<ContentHost>>, engine::ContentError> {
    let cache_place = asset_cache_dir.join("live-join.rbxlx");
    let config = ContentConfig::resolve(&cache_place, content_dir)?
        .with_remote(RemoteConfig::new(fetch_assets, asset_cache_dir))
        .with_client_packages(packages);
    Ok(Rc::new(RefCell::new(ContentHost::new(&config)?)))
}

/// The subcommand selected on the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Command {
    /// Headless single-context run.
    Run,
    /// Headless server and client session.
    Session,
    /// Windowed client over a session.
    Play,
    /// Acquire a place ticket and print its diagnostic report.
    AuthTicket,
    /// Acquire a place ticket and perform the live join handshake.
    Join,
}

impl Command {
    /// The command name used in diagnostics.
    fn name(self) -> &'static str {
        match self {
            Self::Run => "run",
            Self::Session => "session",
            Self::Play => "play",
            Self::AuthTicket => "auth-ticket",
            Self::Join => "join",
        }
    }
}

/// Parses a command and its options.
fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Invocation, String> {
    let mut args = args.into_iter();
    let Some(command) = args.next() else {
        return Err("missing command (try `player --help`)".to_owned());
    };
    let command = command
        .to_str()
        .ok_or_else(|| "the command must be valid UTF-8".to_owned())?;
    let command = match command {
        "-h" | "--help" | "help" => return Ok(Invocation::Help),
        "run" => Command::Run,
        "session" => Command::Session,
        "play" => Command::Play,
        "auth-ticket" => Command::AuthTicket,
        "join" => Command::Join,
        other => {
            return Err(format!(
                "unknown command `{other}`; expected `run`, `session`, `play`, `auth-ticket` or `join`"
            ));
        }
    };

    let mut args = args.peekable();
    let mut place = None;
    let mut frames: Option<u64> = None;
    let mut dt = DEFAULT_DT;
    let mut kind = ScriptContextKind::Server;
    let mut clients = 1usize;
    let mut strict = false;
    let mut verbose = false;
    let mut width = DEFAULT_WIDTH;
    let mut height = DEFAULT_HEIGHT;
    let mut width_set = false;
    let mut height_set = false;
    let mut fps_cap = DEFAULT_FPS_CAP;
    let mut session_clients = DEFAULT_SESSION_CLIENTS;
    let mut mute = false;
    let mut audio = player::client::AudioMode::default();
    let mut audio_capture: Option<PathBuf> = None;
    let mut headless = false;
    let mut touch = false;
    let mut size: Option<(u32, u32)> = None;
    let mut until_input_done = false;
    let mut dt_set = false;
    let mut input_script: Option<PathBuf> = None;
    let mut captures: Vec<HeadlessCapture> = Vec::new();
    let mut capture_every: Option<u64> = None;
    let mut capture_dir: Option<PathBuf> = None;
    let mut capture_on_input_mark = false;
    let mut profile_frames = std::env::var_os("RUSTBLOX_PROFILE_FRAMES").is_some_and(|value| {
        !matches!(
            value.to_string_lossy().to_ascii_lowercase().as_str(),
            "" | "0" | "false" | "off" | "no"
        )
    });
    let mut content_dir: Option<PathBuf> = None;
    let mut fetch_assets: Option<bool> = None;
    let mut asset_cache_dir: Option<PathBuf> = None;
    let mut user_id: Option<i64> = None;
    let mut content_packages: Option<bool> = None;
    let mut content_cache_dir: Option<PathBuf> = None;
    let mut client_version: Option<ClientVersion> = None;
    let mut corescripts_dir: Option<PathBuf> = None;
    let mut corescripts_mode: Option<String> = None;
    let mut corescripts_origin: Option<CoreScriptOrigin> = None;
    let mut playerscripts = player::engine::PlayerScriptsMode::default();
    let mut locale = "en-us".to_owned();
    let mut flag_overrides: Vec<(String, String)> = Vec::new();
    let mut services = ServiceOptions::default();
    let mut place_id = None;
    let mut credential_file = None;
    let mut join_ticket_key = None;
    let mut job_id = None;
    let mut teleport = false;
    let mut transport = None;
    let mut join_place = None;
    let mut positional_only = false;

    while let Some(argument) = args.next() {
        if !positional_only && let Some(text) = argument.to_str() {
            if text == "--" {
                positional_only = true;
                continue;
            }
            if text == "-h" || text == "--help" {
                return Ok(Invocation::Help);
            }
            if let Some(rest) = text.strip_prefix("--") {
                let (name, inline) = match rest.split_once('=') {
                    Some((name, value)) => (name, Some(value.to_owned())),
                    None => (rest, None),
                };
                if matches!(command, Command::AuthTicket | Command::Join) {
                    let allowed = if command == Command::AuthTicket {
                        matches!(name, "place" | "credential-file" | "job" | "teleport")
                    } else {
                        // `join` shares the headless-play options when
                        // `--headless` is present; a plain join rejects them
                        // after parsing.
                        matches!(
                            name,
                            "place"
                                | "credential-file"
                                | "join-ticket-key-file"
                                | "job"
                                | "teleport"
                                | "transport"
                                | "frames"
                                | "headless"
                                | "size"
                                | "width"
                                | "height"
                                | "input-script"
                                | "capture"
                                | "capture-every"
                                | "capture-dir"
                                | "capture-on-input-mark"
                                | "until-input-done"
                                | "dt"
                                | "mute"
                                | "audio"
                                | "audio-capture"
                                | "touch"
                                | "profile-frames"
                                | "corescripts"
                                | "corescripts-dir"
                                | "corescripts-source"
                                | "content-dir"
                                | "fetch-assets"
                                | "asset-cache-dir"
                                | "content-packages"
                                | "content-cache-dir"
                                | "client-version-upload"
                                | "locale"
                                | "fflag"
                        )
                    };
                    if !allowed {
                        return Err(format!("--{name} is not valid for `{}`", command.name()));
                    }
                }
                match name {
                    "place" => {
                        if !matches!(command, Command::AuthTicket | Command::Join) {
                            return Err(
                                "--place is only valid for `auth-ticket` and `join`".to_owned()
                            );
                        }
                        place_id = Some(place_id_option(&mut args, inline, "--place")?);
                    }
                    "credential-file" => {
                        credential_file =
                            Some(path_option(&mut args, inline, "--credential-file")?);
                    }
                    "join-ticket-key-file" => {
                        if !matches!(command, Command::Join | Command::Play) {
                            return Err("--join-ticket-key-file requires `join` or `play --join`"
                                .to_owned());
                        }
                        join_ticket_key =
                            Some(path_option(&mut args, inline, "--join-ticket-key-file")?);
                    }
                    "job" => {
                        let value = option_value(&mut args, inline, "--job")?;
                        job_id =
                            Some(JobId::new(value).map_err(|_| {
                                "--job expects a non-empty printable id".to_owned()
                            })?);
                    }
                    "teleport" => {
                        no_value(inline, "--teleport")?;
                        teleport = true;
                    }
                    "transport" => {
                        if !matches!(command, Command::Join | Command::Play) {
                            return Err(
                                "--transport is only valid for `join` and `play --join`".to_owned()
                            );
                        }
                        let value = option_value(&mut args, inline, "--transport")?;
                        transport = Some(TransportChoice::parse(&value).ok_or_else(|| {
                            format!("--transport expects auto, raknet or rtcio, got `{value}`")
                        })?);
                    }
                    "join" => {
                        if !matches!(command, Command::Run | Command::Session | Command::Play) {
                            return Err("--join is not valid for this command".to_owned());
                        }
                        join_place = Some(place_id_option(&mut args, inline, "--join")?);
                    }
                    "frames" => {
                        if command == Command::AuthTicket {
                            return Err("--frames is not valid for `auth-ticket`".to_owned());
                        }
                        let value = option_value(&mut args, inline, "--frames")?;
                        let parsed = value.parse::<u64>().map_err(|_| {
                            format!("--frames expects a non-negative integer, got `{value}`")
                        })?;
                        frames = Some(parsed);
                    }
                    "dt" => {
                        let value = option_value(&mut args, inline, "--dt")?;
                        dt = value.parse::<f64>().map_err(|_| {
                            format!("--dt expects a number of seconds, got `{value}`")
                        })?;
                        if !dt.is_finite() || dt < 0.0 {
                            return Err(format!(
                                "--dt expects a finite non-negative number, got `{value}`"
                            ));
                        }
                        dt_set = true;
                    }
                    "context" => {
                        if command != Command::Run {
                            return Err("--context is only valid for `run`".to_owned());
                        }
                        let value = option_value(&mut args, inline, "--context")?;
                        kind = match value.to_ascii_lowercase().as_str() {
                            "server" => ScriptContextKind::Server,
                            "client" => ScriptContextKind::Client,
                            other => {
                                return Err(format!(
                                    "--context expects `server` or `client`, got `{other}`"
                                ));
                            }
                        };
                    }
                    "clients" => {
                        if command != Command::Session {
                            return Err("--clients is only valid for `session`".to_owned());
                        }
                        let value = option_value(&mut args, inline, "--clients")?;
                        clients = value.parse::<usize>().map_err(|_| {
                            format!("--clients expects a non-negative integer, got `{value}`")
                        })?;
                    }
                    "width" => {
                        if !play_like(command) {
                            return Err(
                                "--width is only valid for `play` or `join --headless`".to_owned()
                            );
                        }
                        let value = option_value(&mut args, inline, "--width")?;
                        width = value.parse::<u32>().map_err(|_| {
                            format!("--width expects a positive integer, got `{value}`")
                        })?;
                        if width == 0 {
                            return Err("--width must be at least 1".to_owned());
                        }
                        width_set = true;
                    }
                    "height" => {
                        if !play_like(command) {
                            return Err(
                                "--height is only valid for `play` or `join --headless`".to_owned()
                            );
                        }
                        let value = option_value(&mut args, inline, "--height")?;
                        height = value.parse::<u32>().map_err(|_| {
                            format!("--height expects a positive integer, got `{value}`")
                        })?;
                        if height == 0 {
                            return Err("--height must be at least 1".to_owned());
                        }
                        height_set = true;
                    }
                    "fps-cap" => {
                        if command != Command::Play {
                            return Err("--fps-cap is only valid for `play`".to_owned());
                        }
                        let value = option_value(&mut args, inline, "--fps-cap")?;
                        fps_cap = value.parse::<u32>().map_err(|_| {
                            format!("--fps-cap expects a non-negative integer, got `{value}`")
                        })?;
                    }
                    "session-clients" => {
                        if command != Command::Play {
                            return Err("--session-clients is only valid for `play`".to_owned());
                        }
                        let value = option_value(&mut args, inline, "--session-clients")?;
                        session_clients = value.parse::<usize>().map_err(|_| {
                            format!("--session-clients expects a positive integer, got `{value}`")
                        })?;
                        if session_clients == 0 {
                            return Err("--session-clients must be at least 1".to_owned());
                        }
                    }
                    "mute" => {
                        if !play_like(command) {
                            return Err(
                                "--mute is only valid for `play` or `join --headless`".to_owned()
                            );
                        }
                        if inline.is_some() {
                            return Err("--mute does not take a value".to_owned());
                        }
                        mute = true;
                    }
                    "audio" => {
                        if !play_like(command) {
                            return Err("--audio is only valid for `play` or `join`".to_owned());
                        }
                        let value = option_value(&mut args, inline, "--audio")?;
                        audio = player::client::AudioMode::parse(&value).ok_or_else(|| {
                            format!("--audio expects auto or null, got `{value}`")
                        })?;
                    }
                    "audio-capture" => {
                        if !play_like(command) {
                            return Err(
                                "--audio-capture is only valid for `play` or `join`".to_owned()
                            );
                        }
                        let value = option_value(&mut args, inline, "--audio-capture")?;
                        if value.is_empty() {
                            return Err("--audio-capture needs a file path".to_owned());
                        }
                        audio_capture = Some(PathBuf::from(value));
                    }
                    "headless" => {
                        if !play_like(command) {
                            return Err("--headless is only valid for `play` or `join --headless`"
                                .to_owned());
                        }
                        no_value(inline, "--headless")?;
                        headless = true;
                    }
                    "touch" => {
                        if !play_like(command) {
                            return Err(
                                "--touch is only valid for `play` or `join --headless`".to_owned()
                            );
                        }
                        no_value(inline, "--touch")?;
                        touch = true;
                    }
                    "profile-frames" => {
                        if !play_like(command) {
                            return Err(
                                "--profile-frames is only valid for `play` or `join --headless`"
                                    .to_owned(),
                            );
                        }
                        no_value(inline, "--profile-frames")?;
                        profile_frames = true;
                    }
                    "size" => {
                        if !play_like(command) {
                            return Err(
                                "--size is only valid for `play` or `join --headless`".to_owned()
                            );
                        }
                        let value = option_value(&mut args, inline, "--size")?;
                        size = Some(parse_size(&value)?);
                    }
                    "until-input-done" => {
                        if !play_like(command) {
                            return Err(
                                "--until-input-done is only valid for `play` or `join --headless`"
                                    .to_owned(),
                            );
                        }
                        no_value(inline, "--until-input-done")?;
                        until_input_done = true;
                    }
                    "input-script" => {
                        if !play_like(command) {
                            return Err(
                                "--input-script is only valid for `play` or `join --headless`"
                                    .to_owned(),
                            );
                        }
                        input_script = Some(path_option(&mut args, inline, "--input-script")?);
                    }
                    "capture" => {
                        if !play_like(command) {
                            return Err("--capture is only valid for `play` or `join --headless`"
                                .to_owned());
                        }
                        let value = option_value(&mut args, inline, "--capture")?;
                        captures.push(parse_capture(&value)?);
                    }
                    "capture-every" => {
                        if !play_like(command) {
                            return Err(
                                "--capture-every is only valid for `play` or `join --headless`"
                                    .to_owned(),
                            );
                        }
                        let value = option_value(&mut args, inline, "--capture-every")?;
                        let interval = value.parse::<u64>().map_err(|_| {
                            format!("--capture-every expects a positive integer, got `{value}`")
                        })?;
                        if interval == 0 {
                            return Err("--capture-every must be at least 1".to_owned());
                        }
                        capture_every = Some(interval);
                    }
                    "capture-dir" => {
                        if !play_like(command) {
                            return Err(
                                "--capture-dir is only valid for `play` or `join --headless`"
                                    .to_owned(),
                            );
                        }
                        capture_dir = Some(path_option(&mut args, inline, "--capture-dir")?);
                    }
                    "capture-on-input-mark" => {
                        if !play_like(command) {
                            return Err("--capture-on-input-mark is only valid for `play` or `join --headless`".to_owned());
                        }
                        no_value(inline, "--capture-on-input-mark")?;
                        capture_on_input_mark = true;
                    }
                    "content-dir" => {
                        let value = match inline {
                            Some(value) if !value.is_empty() => value,
                            Some(_) => {
                                return Err("--content-dir expects a path".to_owned());
                            }
                            None => match args.next() {
                                Some(value) => value
                                    .into_string()
                                    .map_err(|_| "--content-dir expects a UTF-8 path".to_owned())?,
                                None => {
                                    return Err("--content-dir expects a path".to_owned());
                                }
                            },
                        };
                        content_dir = Some(PathBuf::from(value));
                    }
                    "corescripts-dir" => {
                        corescripts_dir =
                            Some(path_option(&mut args, inline, "--corescripts-dir")?);
                    }
                    "corescripts" => {
                        let value = path_option(&mut args, inline, "--corescripts")?
                            .to_string_lossy()
                            .into_owned();
                        if !matches!(value.as_str(), "roblox" | "rustblox" | "auto") {
                            return Err("--corescripts expects roblox, rustblox or auto".to_owned());
                        }
                        corescripts_mode = Some(value);
                    }
                    "corescripts-source" => {
                        let value = option_value(&mut args, inline, "--corescripts-source")?;
                        corescripts_origin = Some(match value.as_str() {
                            "studio" => CoreScriptOrigin::Studio,
                            "compiled" => CoreScriptOrigin::Compiled,
                            "auto" => CoreScriptOrigin::Auto,
                            other => {
                                return Err(format!(
                                    "--corescripts-source expects studio, compiled or auto, got `{other}`"
                                ));
                            }
                        });
                    }
                    "playerscripts" => {
                        let value = option_value(&mut args, inline, "--playerscripts")?;
                        playerscripts =
                            player::engine::PlayerScriptsMode::parse(&value).ok_or_else(|| {
                                format!(
                                    "--playerscripts expects roblox, rustblox or auto, got `{value}`"
                                )
                            })?;
                    }
                    "locale" => {
                        let value = option_value(&mut args, inline, "--locale")?;
                        let valid = !value.is_empty()
                            && value.chars().all(|character| {
                                character.is_ascii_alphanumeric()
                                    || character == '-'
                                    || character == '_'
                            });
                        if !valid {
                            return Err(format!(
                                "--locale expects an identifier such as en-us, got `{value}`"
                            ));
                        }
                        locale = value.to_ascii_lowercase().replace('_', "-");
                    }
                    "fetch-assets" => {
                        let value = option_value(&mut args, inline, "--fetch-assets")?;
                        fetch_assets = Some(match value.to_ascii_lowercase().as_str() {
                            "on" => true,
                            "off" => false,
                            other => {
                                return Err(format!(
                                    "--fetch-assets expects `on` or `off`, got `{other}`"
                                ));
                            }
                        });
                    }
                    "asset-cache-dir" => {
                        asset_cache_dir =
                            Some(path_option(&mut args, inline, "--asset-cache-dir")?);
                    }
                    "user-id" => {
                        let value = option_value(&mut args, inline, "--user-id")?;
                        let id = value
                            .parse::<i64>()
                            .map_err(|_| "--user-id expects a positive integer".to_owned())?;
                        if id <= 0 {
                            return Err("--user-id expects a positive integer".to_owned());
                        }
                        user_id = Some(id);
                    }
                    "content-packages" => {
                        let value = option_value(&mut args, inline, "--content-packages")?;
                        content_packages = Some(match value.to_ascii_lowercase().as_str() {
                            "on" => true,
                            "off" => false,
                            other => {
                                return Err(format!(
                                    "--content-packages expects `on` or `off`, got `{other}`"
                                ));
                            }
                        });
                    }
                    "content-cache-dir" => {
                        content_cache_dir =
                            Some(path_option(&mut args, inline, "--content-cache-dir")?);
                    }
                    "client-version-upload" => {
                        let value = option_value(&mut args, inline, "--client-version-upload")?;
                        client_version = Some(
                            ClientVersion::from_upload(&value)
                                .map_err(|error| error.to_string())?,
                        );
                    }
                    "fflag" => {
                        let value = option_value(&mut args, inline, "--fflag")?;
                        let (name, raw) = value
                            .split_once('=')
                            .ok_or_else(|| format!("--fflag expects Name=Value, got `{value}`"))?;
                        if name.is_empty() {
                            return Err("--fflag expects a non-empty flag name".to_owned());
                        }
                        flag_overrides.push((name.to_owned(), raw.to_owned()));
                    }
                    "data-dir" => {
                        services.data_dir = Some(path_option(&mut args, inline, "--data-dir")?);
                    }
                    "places-manifest" => {
                        services.places_manifest =
                            Some(path_option(&mut args, inline, "--places-manifest")?);
                    }
                    "marketplace-catalog" => {
                        services.marketplace_catalog =
                            Some(path_option(&mut args, inline, "--marketplace-catalog")?);
                    }
                    "data-reset" => {
                        no_value(inline, "--data-reset")?;
                        services.data_reset = true;
                    }
                    "test-mode" => {
                        no_value(inline, "--test-mode")?;
                        services.test_mode = true;
                    }
                    "http-allow" => {
                        no_value(inline, "--http-allow")?;
                        services.http_allow = true;
                    }
                    "http-enabled" => {
                        no_value(inline, "--http-enabled")?;
                        services.http_enabled = true;
                    }
                    "exit-on-empty" => {
                        no_value(inline, "--exit-on-empty")?;
                        services.exit_on_empty = true;
                    }
                    "seed" => {
                        let value = option_value(&mut args, inline, "--seed")?;
                        let parsed = match value
                            .strip_prefix("0x")
                            .or_else(|| value.strip_prefix("0X"))
                        {
                            Some(hex) => u64::from_str_radix(hex, 16),
                            None => value.parse::<u64>(),
                        };
                        services.seed = Some(parsed.map_err(|_| {
                            format!("--seed expects an unsigned 64-bit integer, got `{value}`")
                        })?);
                    }
                    "clock-epoch-ms" => {
                        let value = option_value(&mut args, inline, "--clock-epoch-ms")?;
                        let parsed = value.parse::<i64>().map_err(|_| {
                            format!("--clock-epoch-ms expects an integer, got `{value}`")
                        })?;
                        if parsed < 0 {
                            return Err(format!(
                                "--clock-epoch-ms expects a non-negative integer, got `{value}`"
                            ));
                        }
                        services.clock_epoch_ms = Some(parsed);
                    }
                    "budget-policy" => {
                        let value = option_value(&mut args, inline, "--budget-policy")?;
                        services.budget_policy = Some(match value.as_str() {
                            "enforce" => BudgetPolicy::Enforce,
                            "off" => BudgetPolicy::Off,
                            other => {
                                return Err(format!(
                                    "--budget-policy expects `enforce` or `off`, got `{other}`"
                                ));
                            }
                        });
                    }
                    "memorystore-quota" => {
                        let value = option_value(&mut args, inline, "--memorystore-quota")?;
                        services.memorystore_quota = match value.as_str() {
                            "enforce" => true,
                            "off" => false,
                            other => {
                                return Err(format!(
                                    "--memorystore-quota expects `enforce` or `off`, got `{other}`"
                                ));
                            }
                        };
                    }
                    "teleport-policy" => {
                        let value = option_value(&mut args, inline, "--teleport-policy")?;
                        services.teleport_policy = Some(match value.as_str() {
                            "deny" => TeleportPolicy::Deny,
                            "local" => TeleportPolicy::Local,
                            other => {
                                return Err(format!(
                                    "--teleport-policy expects `deny` or `local`, got `{other}`"
                                ));
                            }
                        });
                    }
                    "marketplace-policy" => {
                        let value = option_value(&mut args, inline, "--marketplace-policy")?;
                        services.marketplace_policy = Some(match value.as_str() {
                            "deny" => MarketplacePolicy::Deny,
                            "local" => MarketplacePolicy::Local,
                            other => {
                                return Err(format!(
                                    "--marketplace-policy expects `deny` or `local`, got `{other}`"
                                ));
                            }
                        });
                    }
                    "shutdown-timeout" => {
                        let value = option_value(&mut args, inline, "--shutdown-timeout")?;
                        let parsed = value.parse::<f64>().map_err(|_| {
                            format!("--shutdown-timeout expects a number of seconds, got `{value}`")
                        })?;
                        if !parsed.is_finite() || parsed < 0.0 {
                            return Err(format!(
                                "--shutdown-timeout expects a finite non-negative number, got `{value}`"
                            ));
                        }
                        services.shutdown_timeout = Some(parsed);
                    }
                    "strict" => {
                        if command == Command::Play {
                            return Err("--strict is not valid for `play`".to_owned());
                        }
                        if inline.is_some() {
                            return Err("--strict does not take a value".to_owned());
                        }
                        strict = true;
                    }
                    "verbose" => {
                        if command == Command::Play {
                            return Err("--verbose is not valid for `play`".to_owned());
                        }
                        if inline.is_some() {
                            return Err("--verbose does not take a value".to_owned());
                        }
                        verbose = true;
                    }
                    other => return Err(format!("unknown option `--{other}`")),
                }
                continue;
            }
        }
        if command == Command::Join
            && place_id.is_none()
            && let Some(text) = argument.to_str()
            && let Ok(id) = text.parse::<i64>()
            && id > 0
        {
            place_id = Some(id);
            continue;
        }
        if place.replace(PathBuf::from(argument)).is_some() {
            return Err("more than one place file was given".to_owned());
        }
    }

    if let Some(join_place) = join_place {
        if place.is_some() {
            return Err("a place file is not valid with --join".to_owned());
        }
        let ticket = TicketOptions {
            place_id: join_place,
            credential_file,
            join_ticket_key,
            job_id,
            teleport,
            frames: frames.unwrap_or(DEFAULT_FRAMES),
            transport: transport.unwrap_or_default(),
        };
        if command == Command::Play {
            if headless {
                return Err("--headless is not valid with --join".to_owned());
            }
            if size.is_some()
                || until_input_done
                || dt_set
                || input_script.is_some()
                || !captures.is_empty()
                || capture_every.is_some()
                || capture_dir.is_some()
                || capture_on_input_mark
            {
                return Err("--headless-only options are not valid with `play --join`".to_owned());
            }
            if session_clients != DEFAULT_SESSION_CLIENTS {
                return Err("--session-clients is not valid with --join".to_owned());
            }
            if corescripts_dir.is_some() {
                return Err("--corescripts-dir is not valid with --join".to_owned());
            }
            if corescripts_mode.is_some() {
                return Err("--corescripts is not valid with --join".to_owned());
            }
            if corescripts_origin.is_some() {
                return Err("--corescripts-source is not valid with --join".to_owned());
            }
            let play = PlayOptions {
                place: PathBuf::new(),
                width,
                height,
                fps_cap,
                session_clients,
                content_dir,
                fetch_assets: fetch_assets.unwrap_or(true),
                asset_cache_dir: asset_cache_dir
                    .unwrap_or_else(|| PathBuf::from("rbx-assets-cache")),
                user_id,
                credential_file: None,
                content_packages: content_packages.unwrap_or(command == Command::Play),
                content_cache_dir: content_cache_dir
                    .unwrap_or_else(|| PathBuf::from("rbx-corescripts-cache")),
                locale: locale.clone(),
                client_version: client_version.clone(),
                mute,
                audio,
                audio_capture,
                corescripts_dir: None,
                corescripts_source: None,
                corescripts_origin: CoreScriptOrigin::default(),
                playerscripts,
                flag_overrides: Vec::new(),
                touch: false,
                max_frames: frames,
            };
            return Ok(Invocation::PlayJoin(LivePlayOptions { ticket, play }));
        }
        return Ok(Invocation::Join(ticket));
    }
    if matches!(command, Command::AuthTicket | Command::Join) {
        if place.is_some() {
            return Err(format!("`{}` does not take a place file", command.name()));
        }
        let place_id =
            place_id.ok_or_else(|| format!("`{}` requires --place <ID>", command.name()))?;
        let options = TicketOptions {
            place_id,
            credential_file,
            join_ticket_key,
            job_id,
            teleport,
            frames: frames.unwrap_or(DEFAULT_FRAMES),
            transport: transport.unwrap_or_default(),
        };
        if command == Command::Join {
            let headless_only = size.is_some()
                || until_input_done
                || dt_set
                || input_script.is_some()
                || !captures.is_empty()
                || capture_every.is_some()
                || capture_dir.is_some()
                || capture_on_input_mark
                || profile_frames
                || mute
                || touch
                || width_set
                || height_set
                || corescripts_dir.is_some()
                || corescripts_mode.is_some()
                || corescripts_origin.is_some();
            if !headless {
                if headless_only {
                    return Err(
                        "--size, --width, --height, --input-script, --capture, --dt, \
                         --mute, --touch, --corescripts and --profile-frames require \
                         `join --headless`"
                            .to_owned(),
                    );
                }
                return Ok(Invocation::Join(options));
            }
            if until_input_done && frames.is_some() {
                return Err("--frames and --until-input-done cannot be combined".to_owned());
            }
            if size.is_some() && (width_set || height_set) {
                return Err("--size cannot be combined with --width or --height".to_owned());
            }
            if corescripts_dir.is_some() && corescripts_mode.as_deref() == Some("roblox") {
                return Err(
                    "--corescripts-dir cannot be combined with --corescripts roblox".to_owned(),
                );
            }
            let (frame_width, frame_height) = match size {
                Some((width, height)) => (width, height),
                None => (width, height),
            };
            if capture_on_input_mark && input_script.is_none() {
                return Err("--capture-on-input-mark requires --input-script".to_owned());
            }
            let limit = if until_input_done {
                HeadlessLimit::UntilInputDone
            } else {
                HeadlessLimit::Frames(frames.unwrap_or(DEFAULT_FRAMES))
            };
            let capture_dir = capture_dir
                .or_else(|| capture_on_input_mark.then(|| PathBuf::from("target/headless")));
            let headless_options = HeadlessOptions {
                size: (frame_width, frame_height),
                limit,
                dt,
                input_script,
                captures,
                capture_every,
                capture_dir,
                capture_on_input_mark,
                profile_frames,
                audio,
                audio_capture: audio_capture.clone(),
            };
            headless_options
                .validate()
                .map_err(|error| error.to_string())?;
            let headless_content_cache_dir = content_cache_dir
                .clone()
                .unwrap_or_else(|| PathBuf::from("rbx-corescripts-cache"));
            let corescripts_source = core_scripts_source(
                corescripts_mode.as_deref().unwrap_or("auto"),
                &headless_content_cache_dir,
            );
            let play = PlayOptions {
                place: PathBuf::new(),
                width: frame_width,
                height: frame_height,
                fps_cap,
                session_clients: DEFAULT_SESSION_CLIENTS,
                content_dir,
                fetch_assets: fetch_assets.unwrap_or(true),
                asset_cache_dir: asset_cache_dir
                    .unwrap_or_else(|| PathBuf::from("rbx-assets-cache")),
                user_id,
                credential_file: None,
                content_packages: content_packages.unwrap_or(true),
                content_cache_dir: headless_content_cache_dir,
                client_version,
                locale,
                playerscripts,
                mute,
                audio: player::client::AudioMode::default(),
                audio_capture: None,
                corescripts_dir,
                corescripts_source,
                corescripts_origin: corescripts_origin.unwrap_or_default(),
                flag_overrides,
                touch,
                max_frames: None,
            };
            return Ok(Invocation::JoinHeadless(LiveJoinOptions {
                ticket: options,
                play,
                headless: headless_options,
            }));
        }
        return Ok(Invocation::AuthTicket(options));
    }
    if transport.is_some() {
        return Err("--transport requires `join` or `play --join`".to_owned());
    }
    if place_id.is_some() {
        return Err("--place is only valid for `auth-ticket` and `join`".to_owned());
    }
    if credential_file.is_some()
        && !matches!(command, Command::Play | Command::Run | Command::Session)
    {
        return Err(
            "--credential-file requires `play`, `run`, `session`, `auth-ticket`, `join` or `--join`"
                .to_owned(),
        );
    }
    if job_id.is_some() || teleport {
        return Err("--job and --teleport require `auth-ticket`, `join` or `--join`".to_owned());
    }
    if join_ticket_key.is_some()
        && !matches!(command, Command::Join)
        && !(command == Command::Play && join_place.is_some())
    {
        return Err("--join-ticket-key-file requires `join` or `play --join`".to_owned());
    }
    let corescripts_origin = corescripts_origin.unwrap_or_default();
    if command == Command::Play && headless {
        if until_input_done && frames.is_some() {
            return Err("--frames and --until-input-done cannot be combined".to_owned());
        }
        if size.is_some() && (width_set || height_set) {
            return Err("--size cannot be combined with --width or --height".to_owned());
        }
        if let Some((size_width, size_height)) = size {
            width = size_width;
            height = size_height;
        }
        if capture_on_input_mark && input_script.is_none() {
            return Err("--capture-on-input-mark requires --input-script".to_owned());
        }
        let limit = if until_input_done {
            HeadlessLimit::UntilInputDone
        } else {
            HeadlessLimit::Frames(frames.unwrap_or(DEFAULT_FRAMES))
        };
        let capture_dir =
            capture_dir.or_else(|| capture_on_input_mark.then(|| PathBuf::from("target/headless")));
        let headless = HeadlessOptions {
            size: (width, height),
            limit,
            dt,
            input_script,
            captures,
            capture_every,
            capture_dir,
            capture_on_input_mark,
            profile_frames,
            audio,
            audio_capture: audio_capture.clone(),
        };
        headless.validate().map_err(|error| error.to_string())?;
        let place = place.ok_or_else(|| "missing place file".to_owned())?;
        let corescripts_source = core_scripts_source(
            corescripts_mode.as_deref().unwrap_or("auto"),
            &content_cache_dir
                .clone()
                .unwrap_or_else(|| PathBuf::from("rbx-corescripts-cache")),
        );
        let play = PlayOptions {
            place,
            width,
            height,
            fps_cap,
            session_clients,
            content_dir,
            fetch_assets: fetch_assets.unwrap_or(true),
            asset_cache_dir: asset_cache_dir.unwrap_or_else(|| PathBuf::from("rbx-assets-cache")),
            user_id,
            credential_file,
            content_packages: content_packages.unwrap_or(true),
            content_cache_dir: content_cache_dir
                .unwrap_or_else(|| PathBuf::from("rbx-corescripts-cache")),
            client_version,
            locale: locale.clone(),
            mute,
            audio: player::client::AudioMode::default(),
            audio_capture: None,
            corescripts_dir,
            corescripts_source,
            corescripts_origin,
            playerscripts,
            flag_overrides: flag_overrides.clone(),
            touch,
            max_frames: None,
        };
        return Ok(Invocation::PlayHeadless(play, services, headless));
    }
    if command == Command::Play
        && (size.is_some()
            || until_input_done
            || dt_set
            || input_script.is_some()
            || !captures.is_empty()
            || capture_every.is_some()
            || capture_dir.is_some()
            || capture_on_input_mark)
    {
        return Err(
            "--size, --until-input-done, --dt, --input-script, --capture and \
             --capture-on-input-mark require --headless"
                .to_owned(),
        );
    }
    if command == Command::Play && frames.is_some() {
        return Err("--frames is only valid for `play` with --join or --headless".to_owned());
    }
    let place = place.ok_or_else(|| "missing place file".to_owned())?;
    let frames = frames.unwrap_or(DEFAULT_FRAMES);
    let fetch_assets = fetch_assets.unwrap_or(command == Command::Play);
    let asset_cache_dir = asset_cache_dir.unwrap_or_else(|| PathBuf::from("rbx-assets-cache"));
    let content_packages = content_packages.unwrap_or(command == Command::Play);
    let content_cache_dir =
        content_cache_dir.unwrap_or_else(|| PathBuf::from("rbx-corescripts-cache"));
    if corescripts_dir.is_some() && corescripts_mode.as_deref() == Some("roblox") {
        return Err("--corescripts-dir cannot be combined with --corescripts roblox".to_owned());
    }
    let corescripts_source = core_scripts_source(
        corescripts_mode.as_deref().unwrap_or("auto"),
        &content_cache_dir,
    );
    Ok(match command {
        Command::Run => Invocation::Run(RunOptions {
            place,
            credential_file,
            frames,
            dt,
            kind,
            content_dir,
            fetch_assets,
            asset_cache_dir,
            user_id,
            content_packages,
            content_cache_dir: content_cache_dir.clone(),
            client_version: client_version.clone(),
            corescripts_dir,
            corescripts_source: corescripts_source.clone(),
            corescripts_origin,
            locale: locale.clone(),
            flag_overrides: flag_overrides.clone(),
            services,
            strict,
            verbose,
        }),
        Command::Session => Invocation::Session(SessionOptions {
            place,
            credential_file,
            clients,
            frames,
            dt,
            content_dir,
            fetch_assets,
            asset_cache_dir,
            user_id,
            content_packages,
            content_cache_dir: content_cache_dir.clone(),
            client_version: client_version.clone(),
            corescripts_dir,
            corescripts_source: corescripts_source.clone(),
            corescripts_origin,
            locale: locale.clone(),
            flag_overrides: flag_overrides.clone(),
            services,
            strict,
            verbose,
        }),
        Command::Play => Invocation::Play(
            PlayOptions {
                place,
                width,
                height,
                fps_cap,
                session_clients,
                content_dir,
                fetch_assets,
                asset_cache_dir,
                user_id,
                credential_file,
                content_packages,
                content_cache_dir,
                client_version,
                mute,
                audio,
                audio_capture,
                corescripts_dir,
                corescripts_source,
                corescripts_origin,
                playerscripts,
                locale: locale.clone(),
                flag_overrides: flag_overrides.clone(),
                touch,
                max_frames: None,
            },
            services,
        ),
        Command::AuthTicket | Command::Join => {
            return Err(format!("`{}` does not take a place file", command.name()));
        }
    })
}

/// Resolves `--corescripts` to a Studio source root.
///
/// The cache layout is `rbx-corescripts-cache/<version>/source`; `auto` uses
/// it when the `StarterScript` source is present and otherwise leaves the
/// fallback in place.
fn core_scripts_source(mode: &str, cache: &Path) -> Option<PathBuf> {
    let root = cache.join(rbx_assets::PINNED_CLIENT_VERSION).join("source");
    match mode {
        "roblox" => Some(root),
        "rustblox" => None,
        _ => {
            let starter_lua = root.join("CoreScripts").join("StarterScript.lua");
            let starter_luau = root.join("CoreScripts").join("StarterScript.luau");
            if starter_lua.is_file() || starter_luau.is_file() {
                Some(root)
            } else {
                None
            }
        }
    }
}

/// A positive place-id option value.
fn place_id_option(
    args: &mut impl Iterator<Item = OsString>,
    inline: Option<String>,
    option: &str,
) -> Result<i64, String> {
    let value = option_value(args, inline, option)?;
    let id = value
        .parse::<i64>()
        .map_err(|_| format!("{option} expects a positive integer, got `{value}`"))?;
    if id <= 0 {
        return Err(format!(
            "{option} expects a positive integer, got `{value}`"
        ));
    }
    Ok(id)
}

/// Parses a `<width>x<height>` value.
fn parse_size(value: &str) -> Result<(u32, u32), String> {
    let (width, height) = value
        .split_once(['x', 'X'])
        .ok_or_else(|| format!("--size expects <width>x<height>, got `{value}`"))?;
    let width = width
        .parse::<u32>()
        .map_err(|_| format!("--size width `{width}` is not a positive integer"))?;
    let height = height
        .parse::<u32>()
        .map_err(|_| format!("--size height `{height}` is not a positive integer"))?;
    if width == 0 || height == 0 {
        return Err("--size dimensions must be at least 1".to_owned());
    }
    Ok((width, height))
}

/// Parses a `<frame>:<path>` capture value.
fn parse_capture(value: &str) -> Result<HeadlessCapture, String> {
    let (frame, path) = value
        .split_once(':')
        .ok_or_else(|| format!("--capture expects <frame>:<path>, got `{value}`"))?;
    let frame = frame
        .parse::<u64>()
        .map_err(|_| format!("--capture frame `{frame}` is not a non-negative integer"))?;
    if path.is_empty() {
        return Err("--capture expects a destination path after the colon".to_owned());
    }
    Ok(HeadlessCapture {
        frame,
        path: PathBuf::from(path),
    })
}

/// A path option value.
fn path_option(
    args: &mut impl Iterator<Item = OsString>,
    inline: Option<String>,
    option: &str,
) -> Result<PathBuf, String> {
    let value = match inline {
        Some(value) if !value.is_empty() => value,
        Some(_) => return Err(format!("{option} expects a path")),
        None => match args.next() {
            Some(value) => value
                .into_string()
                .map_err(|_| format!("{option} expects a UTF-8 path"))?,
            None => return Err(format!("{option} expects a path")),
        },
    };
    Ok(PathBuf::from(value))
}

/// Rejects a value for a flag.
fn no_value(inline: Option<String>, option: &str) -> Result<(), String> {
    if inline.is_some() {
        return Err(format!("{option} does not take a value"));
    }
    Ok(())
}

/// The value of an option, from `--name=value` or the next argument.
fn option_value(
    args: &mut impl Iterator<Item = OsString>,
    inline: Option<String>,
    option: &str,
) -> Result<String, String> {
    if let Some(value) = inline {
        return Ok(value);
    }
    let value = args
        .next()
        .ok_or_else(|| format!("{option} requires a value"))?;
    value
        .into_string()
        .map_err(|_| format!("{option} expects a UTF-8 value"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_args(args: &[&str]) -> Result<Invocation, String> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn only_transport_failures_are_retried() {
        use player::engine::live::LiveError;
        assert!(join_failure_is_transient(&LiveError::Timeout));
        assert!(join_failure_is_transient(&LiveError::Disconnected(
            rbx_raknet::DisconnectReason::Remote { reason: None }
        )));
        // A server verdict and a caller error repeat identically.
        assert!(!join_failure_is_transient(&LiveError::NotJoined));
        assert!(!join_failure_is_transient(&LiveError::MissingJoinData));
        assert!(!join_failure_is_transient(&LiveError::Config(
            "bad config".to_owned()
        )));
    }

    #[test]
    fn fflag_overrides_are_recorded_in_order() {
        let Invocation::Run(options) = parse_args(&[
            "run",
            "--fflag",
            "EnableInGameMenuChrome=False",
            "--fflag=FIntChromeBetaFeatureRolloutPercent=5",
            "place.rbxlx",
        ])
        .expect("parse") else {
            panic!("expected a run");
        };
        assert_eq!(
            options.flag_overrides,
            vec![
                ("EnableInGameMenuChrome".to_owned(), "False".to_owned()),
                (
                    "FIntChromeBetaFeatureRolloutPercent".to_owned(),
                    "5".to_owned()
                ),
            ]
        );

        let error = parse_args(&["run", "--fflag", "NoEquals", "place.rbxlx"])
            .expect_err("a value is required");
        assert!(error.contains("Name=Value"), "{error}");
        let error =
            parse_args(&["run", "--fflag", "=5", "place.rbxlx"]).expect_err("a name is required");
        assert!(error.contains("non-empty"), "{error}");
    }

    #[test]
    fn corescripts_directory_option_is_recorded() {
        let Invocation::Run(options) =
            parse_args(&["run", "--corescripts-dir", "my-core", "place.rbxl"]).expect("parse")
        else {
            panic!("expected a run");
        };
        assert_eq!(options.corescripts_dir, Some(PathBuf::from("my-core")));

        let Invocation::Play(options, _) =
            parse_args(&["play", "--corescripts-dir=my-core", "place.rbxl"]).expect("parse")
        else {
            panic!("expected a play");
        };
        assert_eq!(options.corescripts_dir, Some(PathBuf::from("my-core")));

        let error = parse_args(&["play", "--join", "123", "--corescripts-dir", "my-core"])
            .expect_err("--join refuses a core script directory");
        assert!(error.contains("--corescripts-dir"), "{error}");
    }

    #[test]
    fn corescripts_source_option_selects_the_module_origin() {
        let Invocation::PlayHeadless(options, _, _) = parse_args(&[
            "play",
            "place.rbxl",
            "--headless",
            "--corescripts-source",
            "compiled",
        ])
        .expect("parse") else {
            panic!("expected a headless play");
        };
        assert_eq!(options.corescripts_origin, CoreScriptOrigin::Compiled);

        let Invocation::Run(options) =
            parse_args(&["run", "--corescripts-source=studio", "place.rbxl"]).expect("parse")
        else {
            panic!("expected a run");
        };
        assert_eq!(options.corescripts_origin, CoreScriptOrigin::Studio);

        let error = parse_args(&["run", "--corescripts-source", "shipped", "place.rbxl"])
            .expect_err("unknown origin");
        assert!(error.contains("--corescripts-source"), "{error}");

        let error = parse_args(&["play", "--join", "123", "--corescripts-source", "auto"])
            .expect_err("--join refuses an origin");
        assert!(error.contains("--corescripts-source"), "{error}");
    }

    #[test]
    fn playerscripts_option_selects_the_default_source() {
        let Invocation::Play(options, _) =
            parse_args(&["play", "place.rbxl", "--playerscripts", "roblox"]).expect("parse")
        else {
            panic!("expected a windowed play");
        };
        assert_eq!(
            options.playerscripts,
            player::engine::PlayerScriptsMode::Roblox
        );

        let Invocation::PlayHeadless(options, _, _) = parse_args(&[
            "play",
            "place.rbxl",
            "--headless",
            "--playerscripts=rustblox",
        ])
        .expect("parse") else {
            panic!("expected a headless play");
        };
        assert_eq!(
            options.playerscripts,
            player::engine::PlayerScriptsMode::Rustblox
        );

        let Invocation::PlayJoin(options) =
            parse_args(&["play", "--join", "123", "--playerscripts", "auto"]).expect("parse")
        else {
            panic!("expected a live play");
        };
        assert_eq!(
            options.play.playerscripts,
            player::engine::PlayerScriptsMode::Auto
        );

        let error = parse_args(&["play", "place.rbxl", "--playerscripts", "nope"])
            .expect_err("unknown mode");
        assert!(error.contains("--playerscripts"), "{error}");
    }

    #[test]
    fn defaults_apply_to_a_run() {
        let Invocation::Run(options) = parse_args(&["run", "place.rbxl"]).expect("parse") else {
            panic!("expected a run");
        };
        assert_eq!(options.place, PathBuf::from("place.rbxl"));
        assert_eq!(options.frames, DEFAULT_FRAMES);
        assert_eq!(options.dt, DEFAULT_DT);
        assert_eq!(options.kind, ScriptContextKind::Server);
        assert!(!options.strict);
        assert!(!options.verbose);
        assert!(options.content_dir.is_none());
        assert!(!options.fetch_assets);
        assert_eq!(options.asset_cache_dir, PathBuf::from("rbx-assets-cache"));
    }

    #[test]
    fn options_accept_both_forms() {
        let Invocation::Run(options) = parse_args(&[
            "run",
            "--frames=3",
            "--dt",
            "0.5",
            "--context",
            "client",
            "--strict",
            "--verbose",
            "place.rbxlx",
        ])
        .expect("parse") else {
            panic!("expected a run");
        };
        assert_eq!(options.place, PathBuf::from("place.rbxlx"));
        assert_eq!(options.frames, 3);
        assert_eq!(options.dt, 0.5);
        assert_eq!(options.kind, ScriptContextKind::Client);
        assert!(options.strict);
        assert!(options.verbose);
    }

    #[test]
    fn session_options_parse() {
        let Invocation::Session(options) =
            parse_args(&["session", "place.rbxl", "--clients", "2", "--frames=4"]).expect("parse")
        else {
            panic!("expected a session");
        };
        assert_eq!(options.place, PathBuf::from("place.rbxl"));
        assert_eq!(options.clients, 2);
        assert_eq!(options.frames, 4);
        assert_eq!(options.dt, DEFAULT_DT);
        assert!(!options.strict);
        assert!(!options.verbose);
    }

    #[test]
    fn session_defaults_and_rejections() {
        let Invocation::Session(options) = parse_args(&["session", "place.rbxl"]).expect("parse")
        else {
            panic!("expected a session");
        };
        assert_eq!(options.clients, 1);
        assert_eq!(options.frames, DEFAULT_FRAMES);
        assert!(parse_args(&["session", "a.rbxl", "--context", "server"]).is_err());
        assert!(parse_args(&["session", "a.rbxl", "--clients", "-1"]).is_err());
        assert!(parse_args(&["run", "a.rbxl", "--clients", "2"]).is_err());
    }

    #[test]
    fn play_options_parse() {
        let Invocation::Play(options, _) = parse_args(&[
            "play",
            "place.rbxl",
            "--width",
            "800",
            "--height=600",
            "--fps-cap",
            "0",
            "--session-clients",
            "2",
            "--mute",
        ])
        .expect("parse") else {
            panic!("expected a play");
        };
        assert_eq!(options.place, PathBuf::from("place.rbxl"));
        assert_eq!(options.width, 800);
        assert_eq!(options.height, 600);
        assert_eq!(options.fps_cap, 0);
        assert_eq!(options.session_clients, 2);
        assert!(options.mute);
        assert_eq!(options.audio, player::client::AudioMode::Auto);
        assert!(options.audio_capture.is_none());
    }

    #[test]
    fn audio_options_parse_and_reject_unknown_modes() {
        let Invocation::Play(options, _) = parse_args(&[
            "play",
            "place.rbxl",
            "--audio",
            "null",
            "--audio-capture",
            "target/mix.wav",
        ])
        .expect("parse") else {
            panic!("expected a play");
        };
        assert_eq!(options.audio, player::client::AudioMode::Null);
        assert_eq!(options.audio_capture, Some(PathBuf::from("target/mix.wav")));
        assert!(parse_args(&["play", "a.rbxl", "--audio", "speaker"]).is_err());
        assert!(parse_args(&["play", "a.rbxl", "--audio"]).is_err());
        assert!(parse_args(&["run", "a.rbxl", "--audio", "null"]).is_err());
        assert!(parse_args(&["play", "a.rbxl", "--audio-capture="]).is_err());

        let Invocation::PlayHeadless(play, _, headless) = parse_args(&[
            "play",
            "place.rbxl",
            "--headless",
            "--audio",
            "null",
            "--audio-capture",
            "target/headless/mix.wav",
        ])
        .expect("parse") else {
            panic!("expected a headless play");
        };
        assert_eq!(play.audio, player::client::AudioMode::Auto);
        assert!(play.audio_capture.is_none());
        assert_eq!(headless.audio, player::client::AudioMode::Null);
        assert_eq!(
            headless.audio_capture,
            Some(PathBuf::from("target/headless/mix.wav"))
        );
    }

    #[test]
    fn play_defaults_and_rejections() {
        let Invocation::Play(options, _) = parse_args(&["play", "place.rbxl"]).expect("parse")
        else {
            panic!("expected a play");
        };
        assert_eq!(options.width, DEFAULT_WIDTH);
        assert_eq!(options.height, DEFAULT_HEIGHT);
        assert_eq!(options.fps_cap, DEFAULT_FPS_CAP);
        assert_eq!(options.session_clients, DEFAULT_SESSION_CLIENTS);
        assert!(!options.mute);
        assert!(options.fetch_assets);
        assert_eq!(options.asset_cache_dir, PathBuf::from("rbx-assets-cache"));
        assert!(matches!(
            parse_args(&["play", "a.rbxl", "--help"]).expect("parse"),
            Invocation::Help
        ));
        assert!(parse_args(&["play", "a.rbxl", "--width", "0"]).is_err());
        assert!(parse_args(&["play", "a.rbxl", "--height", "0"]).is_err());
        assert!(parse_args(&["play", "a.rbxl", "--session-clients", "0"]).is_err());
        assert!(parse_args(&["play", "a.rbxl", "--fps-cap", "fast"]).is_err());
        assert!(parse_args(&["play", "a.rbxl", "--frames", "1"]).is_err());
        assert!(parse_args(&["play", "a.rbxl", "--strict"]).is_err());
        assert!(parse_args(&["play", "a.rbxl", "--mute=yes"]).is_err());
        assert!(parse_args(&["run", "a.rbxl", "--mute"]).is_err());
        assert!(parse_args(&["run", "a.rbxl", "--width", "2"]).is_err());
        assert!(options.max_frames.is_none());
        assert!(HELP.contains("--join <ID>"));
        assert!(HELP.contains("player play --join <ID>"));
        assert!(HELP.contains("--headless"));
    }

    #[test]
    fn headless_play_options_parse() {
        let Invocation::PlayHeadless(options, _, headless) = parse_args(&[
            "play",
            "place.rbxlx",
            "--headless",
            "--size",
            "800x600",
            "--frames",
            "12",
            "--dt",
            "0.05",
            "--input-script",
            "timeline.txt",
            "--capture",
            "3:first.png",
            "--capture",
            "5:target/headless/second.png",
            "--capture-every",
            "2",
            "--capture-dir",
            "target/headless",
            "--capture-on-input-mark",
        ])
        .expect("parse") else {
            panic!("expected a headless play");
        };
        assert_eq!(options.place, PathBuf::from("place.rbxlx"));
        assert_eq!(options.width, 800);
        assert_eq!(options.height, 600);
        assert_eq!(headless.size, (800, 600));
        assert_eq!(headless.limit, HeadlessLimit::Frames(12));
        assert_eq!(headless.dt, 0.05);
        assert_eq!(headless.input_script, Some(PathBuf::from("timeline.txt")));
        assert_eq!(headless.captures.len(), 2);
        assert_eq!(headless.captures[0].frame, 3);
        assert_eq!(headless.captures[0].path, PathBuf::from("first.png"));
        assert_eq!(headless.capture_every, Some(2));
        assert_eq!(headless.capture_dir, Some(PathBuf::from("target/headless")));
        assert!(headless.capture_on_input_mark);

        let Invocation::PlayHeadless(_, _, headless) = parse_args(&[
            "play",
            "place.rbxlx",
            "--headless",
            "--until-input-done",
            "--input-script",
            "timeline.txt",
            "--capture-on-input-mark",
        ])
        .expect("parse") else {
            panic!("expected a headless play");
        };
        assert_eq!(headless.limit, HeadlessLimit::UntilInputDone);
        assert_eq!(headless.capture_dir, Some(PathBuf::from("target/headless")));

        let Invocation::PlayHeadless(_, _, headless) =
            parse_args(&["play", "place.rbxlx", "--headless"]).expect("parse")
        else {
            panic!("expected a headless play");
        };
        assert_eq!(headless.size, (DEFAULT_WIDTH, DEFAULT_HEIGHT));
        assert_eq!(headless.limit, HeadlessLimit::Frames(DEFAULT_FRAMES));
    }

    #[test]
    fn headless_play_rejections() {
        assert!(parse_args(&["play", "a.rbxl", "--input-script", "t.txt"]).is_err());
        assert!(parse_args(&["play", "a.rbxl", "--capture", "1:x.png"]).is_err());
        assert!(parse_args(&["play", "a.rbxl", "--size", "10x10"]).is_err());
        assert!(parse_args(&["play", "a.rbxl", "--dt", "0.1"]).is_err());
        assert!(parse_args(&["play", "a.rbxl", "--until-input-done"]).is_err());
        assert!(parse_args(&["play", "a.rbxl", "--headless", "--until-input-done"]).is_err());
        assert!(
            parse_args(&[
                "play",
                "a.rbxl",
                "--headless",
                "--frames",
                "3",
                "--until-input-done",
                "--input-script",
                "t.txt"
            ])
            .is_err()
        );
        assert!(
            parse_args(&[
                "play",
                "a.rbxl",
                "--headless",
                "--size",
                "10x10",
                "--width",
                "10"
            ])
            .is_err()
        );
        assert!(parse_args(&["play", "a.rbxl", "--headless", "--size", "0x10"]).is_err());
        assert!(parse_args(&["play", "a.rbxl", "--headless", "--size", "ten"]).is_err());
        assert!(parse_args(&["play", "a.rbxl", "--headless", "--capture", "1"]).is_err());
        assert!(parse_args(&["play", "a.rbxl", "--headless", "--capture", "x:out.png"]).is_err());
        assert!(parse_args(&["play", "a.rbxl", "--headless", "--capture-every", "0"]).is_err());
        assert!(parse_args(&["play", "a.rbxl", "--headless", "--capture-on-input-mark"]).is_err());
        assert!(parse_args(&["play", "--join", "1", "--headless"]).is_err());
    }

    #[test]
    fn play_join_parses_the_live_window() {
        let Invocation::PlayJoin(options) =
            parse_args(&["play", "--join", "1234", "--width", "800", "--mute"]).expect("parse")
        else {
            panic!("expected a live play");
        };
        assert_eq!(options.ticket.place_id, 1234);
        assert_eq!(options.ticket.frames, DEFAULT_FRAMES);
        assert_eq!(options.play.width, 800);
        assert_eq!(options.play.height, DEFAULT_HEIGHT);
        assert!(options.play.mute);
        assert!(options.play.fetch_assets);
        assert!(options.play.max_frames.is_none());

        let Invocation::PlayJoin(options) =
            parse_args(&["play", "--join=1234", "--frames", "5"]).expect("parse")
        else {
            panic!("expected a live play");
        };
        assert_eq!(options.play.max_frames, Some(5));
        assert_eq!(options.ticket.frames, 5);

        let Invocation::PlayJoin(options) = parse_args(&[
            "play",
            "--join",
            "1234",
            "--content-dir",
            "store",
            "--fetch-assets",
            "off",
            "--asset-cache-dir",
            "cache",
        ])
        .expect("parse") else {
            panic!("expected a live play");
        };
        assert_eq!(options.play.content_dir, Some(PathBuf::from("store")));
        assert!(!options.play.fetch_assets);
        assert_eq!(options.play.asset_cache_dir, PathBuf::from("cache"));

        assert!(parse_args(&["play", "--join", "1234", "--session-clients", "2"]).is_err());
        assert!(parse_args(&["play", "--join", "1234", "place.rbxl"]).is_err());
    }

    #[test]
    fn content_dir_accepts_both_forms() {
        let Invocation::Run(options) =
            parse_args(&["run", "place.rbxlx", "--content-dir", "store"]).expect("parse")
        else {
            panic!("expected a run");
        };
        assert_eq!(options.content_dir, Some(PathBuf::from("store")));
        let Invocation::Session(options) =
            parse_args(&["session", "place.rbxlx", "--content-dir=store"]).expect("parse")
        else {
            panic!("expected a session");
        };
        assert_eq!(options.content_dir, Some(PathBuf::from("store")));
        let Invocation::Play(options, _) =
            parse_args(&["play", "place.rbxlx", "--content-dir", "store"]).expect("parse")
        else {
            panic!("expected a play");
        };
        assert_eq!(options.content_dir, Some(PathBuf::from("store")));
        assert!(parse_args(&["run", "place.rbxlx", "--content-dir"]).is_err());
        assert!(parse_args(&["run", "place.rbxlx", "--content-dir="]).is_err());
        assert!(HELP.contains("--content-dir <DIR>"));
    }

    #[test]
    fn fetch_assets_flags_parse_and_default_per_command() {
        let Invocation::Run(options) = parse_args(&[
            "run",
            "place.rbxlx",
            "--fetch-assets",
            "on",
            "--asset-cache-dir",
            "cache",
        ])
        .expect("parse") else {
            panic!("expected a run");
        };
        assert!(options.fetch_assets);
        assert_eq!(options.asset_cache_dir, PathBuf::from("cache"));

        let Invocation::Session(options) =
            parse_args(&["session", "place.rbxlx", "--fetch-assets=OFF"]).expect("parse")
        else {
            panic!("expected a session");
        };
        assert!(!options.fetch_assets);
        assert_eq!(options.asset_cache_dir, PathBuf::from("rbx-assets-cache"));

        let Invocation::Play(options, _) =
            parse_args(&["play", "place.rbxlx", "--asset-cache-dir=cache"]).expect("parse")
        else {
            panic!("expected a play");
        };
        assert!(options.fetch_assets);
        assert_eq!(options.asset_cache_dir, PathBuf::from("cache"));

        assert!(parse_args(&["run", "a.rbxl", "--fetch-assets", "maybe"]).is_err());
        assert!(parse_args(&["run", "a.rbxl", "--fetch-assets"]).is_err());
        assert!(parse_args(&["run", "a.rbxl", "--asset-cache-dir="]).is_err());
        assert!(parse_args(&["run", "a.rbxl", "--asset-cache-dir"]).is_err());
        assert!(HELP.contains("--fetch-assets <on|off>"));
        assert!(HELP.contains("--asset-cache-dir <DIR>"));
    }

    #[test]
    fn service_options_parse_for_run_and_session() {
        let Invocation::Run(options) = parse_args(&[
            "run",
            "place.rbxl",
            "--data-dir",
            "state",
            "--data-reset",
            "--test-mode",
            "--seed",
            "0x10",
            "--clock-epoch-ms",
            "1000",
            "--budget-policy",
            "off",
            "--memorystore-quota",
            "enforce",
            "--http-allow",
            "--http-enabled",
            "--teleport-policy",
            "local",
            "--marketplace-policy=local",
            "--places-manifest",
            "places.json",
            "--marketplace-catalog",
            "catalog.json",
            "--shutdown-timeout",
            "5",
            "--exit-on-empty",
        ])
        .expect("parse") else {
            panic!("expected a run");
        };
        assert_eq!(options.services.data_dir, Some(PathBuf::from("state")));
        assert!(options.services.data_reset);
        assert!(options.services.test_mode);
        assert_eq!(options.services.seed, Some(16));
        assert_eq!(options.services.clock_epoch_ms, Some(1000));
        assert_eq!(options.services.budget_policy, Some(BudgetPolicy::Off));
        assert!(options.services.memorystore_quota);
        assert!(options.services.http_allow);
        assert!(options.services.http_enabled);
        assert_eq!(
            options.services.teleport_policy,
            Some(TeleportPolicy::Local)
        );
        assert_eq!(
            options.services.marketplace_policy,
            Some(MarketplacePolicy::Local)
        );
        assert_eq!(
            options.services.places_manifest,
            Some(PathBuf::from("places.json"))
        );
        assert_eq!(
            options.services.marketplace_catalog,
            Some(PathBuf::from("catalog.json"))
        );
        assert_eq!(options.services.shutdown_timeout, Some(5.0));
        assert!(options.services.exit_on_empty);
        let config = options.services.config();
        assert_eq!(config.data_dir, PathBuf::from("state"));
        assert_eq!(config.budget_policy, BudgetPolicy::Off);
        assert_eq!(config.teleport_policy, TeleportPolicy::Local);
        assert_eq!(config.shutdown_timeout_secs, 5.0);

        let Invocation::Session(options) =
            parse_args(&["session", "place.rbxl", "--data-dir=state"]).expect("parse")
        else {
            panic!("expected a session");
        };
        assert_eq!(options.services.data_dir, Some(PathBuf::from("state")));

        let Invocation::Play(options, services) =
            parse_args(&["play", "place.rbxl", "--data-dir=state", "--http-allow"]).expect("parse")
        else {
            panic!("expected a play");
        };
        assert_eq!(options.place, PathBuf::from("place.rbxl"));
        assert_eq!(services.data_dir, Some(PathBuf::from("state")));
        assert!(services.http_allow);
    }

    #[test]
    fn join_headless_parses_the_offscreen_options() {
        let Invocation::JoinHeadless(options) = parse_args(&[
            "join",
            "456",
            "--headless",
            "--size",
            "640x480",
            "--frames",
            "2",
            "--capture",
            "1:/tmp/join.png",
            "--input-script",
            "timeline.txt",
            "--corescripts",
            "roblox",
        ])
        .expect("parse") else {
            panic!("expected a headless join invocation");
        };
        assert_eq!(options.ticket.place_id, 456);
        assert_eq!(options.headless.size, (640, 480));
        assert_eq!(options.headless.limit, HeadlessLimit::Frames(2));
        assert_eq!(options.headless.captures.len(), 1);
        assert_eq!(options.headless.captures[0].frame, 1);
        assert!(options.headless.input_script.is_some());
        assert_eq!(options.play.width, 640);
        assert_eq!(options.play.height, 480);
        assert!(options.play.corescripts_source.is_some());
        assert_eq!(options.play.corescripts_origin, CoreScriptOrigin::default());

        assert!(parse_args(&["join", "456", "--size", "640x480"]).is_err());
        assert!(
            parse_args(&[
                "join",
                "456",
                "--headless",
                "--input-script",
                "timeline.txt"
            ])
            .is_ok()
        );
        assert!(
            parse_args(&[
                "join",
                "456",
                "--headless",
                "--corescripts-dir",
                "x",
                "--corescripts",
                "roblox"
            ])
            .is_err()
        );
    }

    #[test]
    fn local_commands_accept_the_credential_file() {
        let Invocation::Play(options, _) =
            parse_args(&["play", "a.rbxlx", "--credential-file", "cookie.txt"]).expect("play")
        else {
            panic!("expected a play invocation");
        };
        assert_eq!(options.credential_file, Some(PathBuf::from("cookie.txt")));

        let Invocation::PlayHeadless(options, _, _) = parse_args(&[
            "play",
            "a.rbxlx",
            "--headless",
            "--credential-file",
            "cookie.txt",
        ])
        .expect("play --headless") else {
            panic!("expected a headless play invocation");
        };
        assert_eq!(options.credential_file, Some(PathBuf::from("cookie.txt")));

        let Invocation::Run(options) =
            parse_args(&["run", "a.rbxlx", "--credential-file", "cookie.txt"]).expect("run")
        else {
            panic!("expected a run invocation");
        };
        assert_eq!(options.credential_file, Some(PathBuf::from("cookie.txt")));

        let Invocation::Session(options) =
            parse_args(&["session", "a.rbxlx", "--credential-file", "cookie.txt"])
                .expect("session")
        else {
            panic!("expected a session invocation");
        };
        assert_eq!(options.credential_file, Some(PathBuf::from("cookie.txt")));

        assert!(parse_args(&["corescripts", "list", "--credential-file", "x"]).is_err());
    }

    #[test]
    fn service_options_reject_bad_values_and_play() {
        assert!(parse_args(&["run", "a.rbxl", "--seed", "nope"]).is_err());
        assert!(parse_args(&["run", "a.rbxl", "--clock-epoch-ms", "-1"]).is_err());
        assert!(parse_args(&["run", "a.rbxl", "--budget-policy", "maybe"]).is_err());
        assert!(parse_args(&["run", "a.rbxl", "--teleport-policy", "yes"]).is_err());
        assert!(parse_args(&["run", "a.rbxl", "--marketplace-policy", "yes"]).is_err());
        assert!(parse_args(&["run", "a.rbxl", "--shutdown-timeout", "-1"]).is_err());
        assert!(parse_args(&["run", "a.rbxl", "--data-reset=1"]).is_err());
        assert!(parse_args(&["run", "a.rbxl", "--data-dir"]).is_err());
        assert!(parse_args(&["play", "a.rbxl", "--seed", "nope"]).is_err());
        assert!(parse_args(&["play", "a.rbxl", "--data-dir", "state"]).is_ok());
        assert!(parse_args(&["play", "a.rbxl", "--http-allow"]).is_ok());
    }

    #[test]
    fn auth_ticket_and_join_options_parse() {
        let Invocation::AuthTicket(options) = parse_args(&[
            "auth-ticket",
            "--place=123",
            "--credential-file",
            "cookie.txt",
            "--job",
            "00000000-0000-0000-0000-000000000001",
            "--teleport",
        ])
        .expect("parse") else {
            panic!("expected an auth-ticket invocation");
        };
        assert_eq!(options.place_id, 123);
        assert_eq!(options.credential_file, Some(PathBuf::from("cookie.txt")));
        assert_eq!(
            options.job_id.as_ref().map(JobId::as_str),
            Some("00000000-0000-0000-0000-000000000001")
        );
        assert!(options.teleport);

        let Invocation::Join(options) = parse_args(&["join", "456"]).expect("parse") else {
            panic!("expected a join invocation");
        };
        assert_eq!(options.place_id, 456);
        assert!(options.job_id.is_none());
        assert!(!options.teleport);

        let Invocation::Join(options) = parse_args(&[
            "session",
            "--join",
            "789",
            "--credential-file",
            "cookie.txt",
        ])
        .expect("parse") else {
            panic!("expected --join to select the live handshake");
        };
        assert_eq!(options.place_id, 789);
        assert_eq!(options.credential_file, Some(PathBuf::from("cookie.txt")));

        let Invocation::PlayJoin(options) = parse_args(&["play", "--join=1"]).expect("parse")
        else {
            panic!("expected play --join to select the live window");
        };
        assert_eq!(options.ticket.place_id, 1);
        assert!(options.play.max_frames.is_none());
        let Invocation::Join(options) =
            parse_args(&["join", "--place", "1", "--frames", "7"]).expect("parse")
        else {
            panic!("expected a join invocation");
        };
        assert_eq!(options.frames, 7);
        assert!(parse_args(&["auth-ticket"]).is_err());
        assert!(parse_args(&["auth-ticket", "--place", "0"]).is_err());
        assert!(parse_args(&["auth-ticket", "--place", "1", "place.rbxl"]).is_err());
        assert!(parse_args(&["auth-ticket", "--place", "1", "--frames", "1"]).is_err());
        assert!(parse_args(&["run", "place.rbxl", "--join", "1"]).is_err());
        assert!(parse_args(&["run", "place.rbxl", "--credential-file", "c"]).is_ok());
    }

    #[test]
    fn transport_option_selects_the_live_transport() {
        let Invocation::Join(options) =
            parse_args(&["join", "123", "--transport", "rtcio"]).expect("parse")
        else {
            panic!("expected a join");
        };
        assert_eq!(options.transport, TransportChoice::Rtcio);
        let Invocation::JoinHeadless(options) =
            parse_args(&["join", "123", "--headless", "--transport=raknet"]).expect("parse")
        else {
            panic!("expected a headless join");
        };
        assert_eq!(options.ticket.transport, TransportChoice::RakNet);
        let Invocation::PlayJoin(options) =
            parse_args(&["play", "--join", "123", "--transport", "auto"]).expect("parse")
        else {
            panic!("expected play --join");
        };
        assert_eq!(options.ticket.transport, TransportChoice::Auto);
        let Invocation::Join(options) = parse_args(&["join", "123"]).expect("parse") else {
            panic!("expected a join");
        };
        assert_eq!(options.transport, TransportChoice::Auto);

        let error = parse_args(&["join", "123", "--transport", "quic"]).expect_err("bad value");
        assert!(error.contains("auto, raknet or rtcio"), "{error}");
        let error =
            parse_args(&["play", "place.rbxl", "--transport", "rtcio"]).expect_err("not a join");
        assert!(error.contains("requires"), "{error}");
        let error = parse_args(&["auth-ticket", "--place", "1", "--transport", "rtcio"])
            .expect_err("not a join command");
        assert!(error.contains("--transport"), "{error}");
    }

    #[test]
    fn invalid_arguments_are_usage_errors() {
        assert!(parse_args(&[]).is_err());
        assert!(parse_args(&["run"]).is_err());
        assert!(parse_args(&["run", "a.rbxl", "b.rbxl"]).is_err());
        assert!(parse_args(&["run", "a.rbxl", "--frames", "-1"]).is_err());
        assert!(parse_args(&["run", "a.rbxl", "--dt", "nan"]).is_err());
        assert!(parse_args(&["run", "a.rbxl", "--strict=x"]).is_err());
        assert!(parse_args(&["run", "a.rbxl", "--context", "plugin"]).is_err());
        assert!(parse_args(&["run", "a.rbxl", "--nope"]).is_err());
    }
}
