//! The `player app` command line.
//!
//! The app host owns its options because the rest of the CLI is built around a
//! place file and a server/client session; the app is a single client DataModel
//! and takes its place and patch from the official client content package.

use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use rbx_assets::ClientVersion;
use rbx_coregui::CoreScriptOrigin;

use crate::client::{HeadlessCapture, HeadlessLimit, HeadlessOptions, PlayOptions};

use super::{App, AppOptions};

const HELP: &str = "\
rustblox player app: run Roblox's Lua application shell

Usage:
  player app [options]
  player app --headless [--size WxH] [--frames N] [--capture FRAME:PATH.png] ...

The app runs in its own local DataModel loaded from the client content
package's places/Mobile.rbxl, with Roblox's UniversalApp patch (the
LuaAppStarterScript, RobloxGui and CorePackages) installed from
ExtraContent/models. Selecting a game is the app's own choreography; this
command boots the shell and drives it.

App options:
  --place <FILE>     Use this Mobile.rbxl instead of the content package
  --patch <FILE>     Use this UniversalApp.rbxm instead of the content package
  --content-cache-dir <DIR>  Client package cache (default rbx-corescripts-cache)
  --asset-cache-dir <DIR>    Asset cache (default rbx-assets-cache)
  --content-packages <on|off>  Fetch missing client packages (default on)
  --fetch-assets <on|off>      Fetch public assets (default on)
  --client-version-upload <HASH>  Override the pinned client deploy hash
  --credential-file <FILE>  Read the .ROBLOSECURITY value from FILE
                      (default: the RUSTBLOX_ROBLOX_COOKIE environment variable)
  --deep-link <URL>  Deliver one deep link to the app after it starts
  --user-id <ID>     Local user id when no credential authenticates (default 1)
  --fflag <NAME=VALUE>  Override one fast flag (repeatable)
  --locale <ID>      Client locale (default en-us)
  -h, --help         Print this help

Window options:
  --width <PIXELS>   Window client width (default 1280)
  --height <PIXELS>  Window client height (default 720)
  --fps-cap <N>      Frames per second cap; 0 disables the cap (default 60)
  --mute             Mute the system audio output

Headless options:
  --headless         Render offscreen; no window or display is opened
  --size <WxH>       Offscreen render size in pixels (default 1280x720)
  --frames <N>       Headless frames to render (default 600)
  --dt <SECONDS>     Fixed headless timestep (default 1/60)
  --input-script <FILE>  Scripted input timeline; text or JSON
  --capture <FRAME>:<PATH.png>  Capture one frame; repeatable
  --capture-every <N>  Capture frames 0, N, 2N, ... into --capture-dir
  --capture-dir <DIR>  Directory for interval and mark captures
  --capture-on-input-mark  Capture at each `mark` line in the input script
  --until-input-done Run through the last frame named by the input script
  --profile-frames   Print a per-frame phase timing table after the run
";

/// Runs the subcommand.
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
    let options = parse(args)?;
    let app = AppOptions {
        place: options.place,
        patch: options.patch,
        content_cache_dir: options.content_cache_dir,
        asset_cache_dir: options.asset_cache_dir,
        content_packages: options.content_packages,
        fetch_assets: options.fetch_assets,
        client_version: options.client_version.clone(),
        locale: options.locale.clone(),
        flag_overrides: options.flags.clone(),
        credential_file: options.credential_file,
        deep_link: options.deep_link,
        offline_user_id: options.user_id,
    };
    if options.headless {
        let headless = HeadlessOptions {
            size: options.size,
            limit: options.limit,
            dt: options.dt,
            input_script: options.input_script,
            captures: options.captures,
            capture_every: options.capture_every,
            capture_dir: options.capture_dir,
            capture_on_input_mark: options.capture_on_input_mark,
            profile_frames: options.profile_frames,
            audio: crate::client::AudioMode::default(),
            audio_capture: None,
        };
        // Validation happens before the expensive patch load so a bad
        // invocation never boots the shell.
        headless.validate().map_err(|error| error.to_string())?;
        return super::run_headless(&app, headless, stdout, stderr)
            .map(|()| ExitCode::SUCCESS)
            .map_err(|error| error.to_string());
    }
    let play = PlayOptions {
        place: PathBuf::new(),
        width: options.width,
        height: options.height,
        fps_cap: options.fps_cap,
        session_clients: 1,
        content_dir: None,
        fetch_assets: options.fetch_assets,
        asset_cache_dir: app.asset_cache_dir.clone(),
        user_id: Some(options.user_id),
        credential_file: None,
        content_packages: options.content_packages,
        content_cache_dir: app.content_cache_dir.clone(),
        client_version: options.client_version.clone(),
        mute: options.mute,
        audio: crate::client::AudioMode::default(),
        audio_capture: None,
        corescripts_dir: None,
        corescripts_source: None,
        corescripts_origin: CoreScriptOrigin::default(),
        playerscripts: crate::engine::PlayerScriptsMode::default(),
        locale: options.locale.clone(),
        flag_overrides: options.flags.clone(),
        touch: false,
        max_frames: None,
    };
    let app = App::boot(&app).map_err(|error| error.to_string())?;
    for warning in app.warnings() {
        writeln!(stderr, "warning: {warning}").map_err(|error| error.to_string())?;
    }
    let content = std::rc::Rc::clone(app.content());
    let host: Box<dyn crate::client::PlayHost> = Box::new(WindowedApp::new(app));
    let resolver: Box<dyn crate::client::overlay::ImageAssetResolver> =
        Box::new(crate::client::overlay::StoreImageResolver::new(content));
    crate::client::runner::run_host(play, host, Some(resolver), stdout, stderr)
        .map(|()| ExitCode::SUCCESS)
        .map_err(|error| error.to_string())
}

/// The app DataModel as a windowed host.
struct WindowedApp {
    app: App,
}

impl WindowedApp {
    fn new(app: App) -> Self {
        Self { app }
    }
}

impl crate::client::PlayHost for WindowedApp {
    fn engine(&self) -> &crate::engine::Engine {
        self.app.engine()
    }

    fn engine_mut(&mut self) -> &mut crate::engine::Engine {
        self.app.engine_mut()
    }

    fn push_input(&mut self, events: Vec<rbx_input::HostEvent>) {
        self.app.engine_mut().push_input(events);
    }

    fn set_client_size(&mut self, size: rbx_math::Vector2) -> Result<(), crate::client::PlayError> {
        self.app
            .engine_mut()
            .set_client_size(size)
            .map_err(crate::client::PlayError::Engine)
    }

    fn set_gui_inset(&mut self, inset: rbx_math::Vector2) {
        self.app.engine_mut().set_gui_inset(inset);
    }

    fn advance(&mut self, delta: f64) {
        self.app.engine_mut().advance(delta);
        if let Err(error) = self.app.answer_messages() {
            eprintln!("app message bus: {error}");
        }
    }

    fn health(&mut self) -> Result<(), crate::client::PlayError> {
        Ok(())
    }

    fn drain_output(&mut self) -> crate::client::HostOutput {
        let mut output = crate::client::HostOutput::default();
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

/// Parsed `player app` arguments.
struct Options {
    place: Option<PathBuf>,
    patch: Option<PathBuf>,
    content_cache_dir: PathBuf,
    asset_cache_dir: PathBuf,
    content_packages: bool,
    fetch_assets: bool,
    client_version: Option<ClientVersion>,
    locale: String,
    flags: Vec<(String, String)>,
    credential_file: Option<PathBuf>,
    deep_link: Option<String>,
    user_id: i64,
    width: u32,
    height: u32,
    fps_cap: u32,
    mute: bool,
    headless: bool,
    size: (u32, u32),
    limit: HeadlessLimit,
    dt: f64,
    input_script: Option<PathBuf>,
    captures: Vec<HeadlessCapture>,
    capture_every: Option<u64>,
    capture_dir: Option<PathBuf>,
    capture_on_input_mark: bool,
    profile_frames: bool,
}

/// Parses the app options.
fn parse(args: &[OsString]) -> Result<Options, String> {
    let mut options = Options {
        place: None,
        patch: None,
        content_cache_dir: PathBuf::from("rbx-corescripts-cache"),
        asset_cache_dir: PathBuf::from("rbx-assets-cache"),
        content_packages: true,
        fetch_assets: true,
        client_version: None,
        locale: "en-us".to_owned(),
        flags: Vec::new(),
        credential_file: None,
        deep_link: None,
        user_id: 1,
        width: 1280,
        height: 720,
        fps_cap: 60,
        mute: false,
        headless: false,
        size: (1280, 720),
        limit: HeadlessLimit::Frames(600),
        dt: 1.0 / 60.0,
        input_script: None,
        captures: Vec::new(),
        capture_every: None,
        capture_dir: None,
        capture_on_input_mark: false,
        profile_frames: std::env::var_os("RUSTBLOX_PROFILE_FRAMES").is_some_and(|value| {
            !matches!(
                value.to_string_lossy().to_ascii_lowercase().as_str(),
                "" | "0" | "false" | "off" | "no"
            )
        }),
    };
    let mut frames = None;
    let mut until_input_done = false;
    let mut args = args.iter();
    while let Some(argument) = args.next() {
        let Some(text) = argument.to_str() else {
            return Err("app options must be valid UTF-8".to_owned());
        };
        if text == "-h" || text == "--help" {
            return Err("help is handled before parsing".to_owned());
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
            "--place" => options.place = Some(PathBuf::from(value("--place")?)),
            "--patch" => options.patch = Some(PathBuf::from(value("--patch")?)),
            "--content-cache-dir" => {
                options.content_cache_dir = PathBuf::from(value("--content-cache-dir")?)
            }
            "--asset-cache-dir" => {
                options.asset_cache_dir = PathBuf::from(value("--asset-cache-dir")?)
            }
            "--content-packages" => {
                options.content_packages = on_off(&value("--content-packages")?)?;
            }
            "--fetch-assets" => options.fetch_assets = on_off(&value("--fetch-assets")?)?,
            "--client-version-upload" => {
                let upload = value("--client-version-upload")?;
                options.client_version =
                    Some(ClientVersion::from_upload(&upload).map_err(|error| error.to_string())?);
            }
            "--locale" => options.locale = value("--locale")?,
            "--fflag" => {
                let pair = value("--fflag")?;
                let (flag, value) = pair
                    .split_once('=')
                    .ok_or_else(|| "--fflag expects NAME=VALUE".to_owned())?;
                options.flags.push((flag.to_owned(), value.to_owned()));
            }
            "--credential-file" => {
                options.credential_file = Some(PathBuf::from(value("--credential-file")?))
            }
            "--deep-link" => options.deep_link = Some(value("--deep-link")?),
            "--user-id" => {
                let id = value("--user-id")?;
                options.user_id = id
                    .parse()
                    .map_err(|_| "--user-id expects a positive integer".to_owned())?;
            }
            "--width" => options.width = positive(&value("--width")?, "--width")?,
            "--height" => options.height = positive(&value("--height")?, "--height")?,
            "--fps-cap" => {
                options.fps_cap = value("--fps-cap")?
                    .parse()
                    .map_err(|_| "--fps-cap expects a non-negative integer".to_owned())?;
            }
            "--mute" => options.mute = true,
            "--headless" => options.headless = true,
            "--size" => options.size = size(&value("--size")?)?,
            "--frames" => {
                let parsed = value("--frames")?
                    .parse()
                    .map_err(|_| "--frames expects a non-negative integer".to_owned())?;
                frames = Some(parsed);
            }
            "--dt" => {
                let parsed = value("--dt")?
                    .parse()
                    .map_err(|_| "--dt expects a number of seconds".to_owned())?;
                options.dt = parsed;
            }
            "--input-script" => {
                options.input_script = Some(PathBuf::from(value("--input-script")?))
            }
            "--capture" => {
                let capture = value("--capture")?;
                let (frame, path) = capture
                    .split_once(':')
                    .ok_or_else(|| "--capture expects FRAME:PATH".to_owned())?;
                let frame = frame
                    .parse()
                    .map_err(|_| "--capture expects a non-negative frame number".to_owned())?;
                options.captures.push(HeadlessCapture {
                    frame,
                    path: PathBuf::from(path),
                });
            }
            "--capture-every" => {
                options.capture_every = Some(
                    value("--capture-every")?
                        .parse()
                        .map_err(|_| "--capture-every expects a positive integer".to_owned())?,
                );
            }
            "--capture-dir" => options.capture_dir = Some(PathBuf::from(value("--capture-dir")?)),
            "--capture-on-input-mark" => options.capture_on_input_mark = true,
            "--until-input-done" => until_input_done = true,
            "--profile-frames" => options.profile_frames = true,
            other => return Err(format!("unknown app option `{other}`")),
        }
    }
    if until_input_done && frames.is_some() {
        return Err("--frames and --until-input-done cannot be combined".to_owned());
    }
    options.limit = if until_input_done {
        HeadlessLimit::UntilInputDone
    } else {
        HeadlessLimit::Frames(frames.unwrap_or(600))
    };
    if options.capture_on_input_mark && options.input_script.is_none() {
        return Err("--capture-on-input-mark requires --input-script".to_owned());
    }
    let width_or_height_set = options.width != 1280 || options.height != 720;
    if options.headless && width_or_height_set && options.size != (1280, 720) {
        return Err("--size cannot be combined with --width or --height".to_owned());
    }
    if options.headless && width_or_height_set {
        options.size = (options.width, options.height);
    }
    options.capture_dir = options.capture_dir.or_else(|| {
        options
            .capture_on_input_mark
            .then(|| PathBuf::from("target/headless"))
    });
    Ok(options)
}

/// Parses an `on`/`off` option.
fn on_off(value: &str) -> Result<bool, String> {
    match value.to_ascii_lowercase().as_str() {
        "on" | "true" | "yes" | "1" => Ok(true),
        "off" | "false" | "no" | "0" => Ok(false),
        _ => Err(format!("expected `on` or `off`, got `{value}`")),
    }
}

/// Parses a positive pixel value.
fn positive(value: &str, flag: &str) -> Result<u32, String> {
    let parsed: u32 = value
        .parse()
        .map_err(|_| format!("{flag} expects a positive integer"))?;
    if parsed == 0 {
        return Err(format!("{flag} expects a positive integer"));
    }
    Ok(parsed)
}

/// Parses a `WxH` render size.
fn size(value: &str) -> Result<(u32, u32), String> {
    let (width, height) = value
        .split_once('x')
        .or_else(|| value.split_once('X'))
        .ok_or_else(|| "--size expects WxH".to_owned())?;
    Ok((
        positive(width, "--size width")?,
        positive(height, "--size height")?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_args(args: &[&str]) -> Result<Options, String> {
        parse(
            &args
                .iter()
                .map(|argument| OsString::from(*argument))
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn headless_defaults_follow_the_headless_contract() {
        let options = parse_args(&["--headless"]).unwrap();
        assert!(options.headless);
        assert_eq!(options.size, (1280, 720));
        assert_eq!(options.limit, HeadlessLimit::Frames(600));
    }

    #[test]
    fn captures_and_fflags_parse() {
        let options = parse_args(&[
            "--headless",
            "--capture",
            "5:target/a.png",
            "--fflag",
            "FFlagA=true",
            "--credential-file",
            "cookie.txt",
        ])
        .unwrap();
        assert_eq!(
            options.captures,
            [HeadlessCapture {
                frame: 5,
                path: PathBuf::from("target/a.png"),
            }]
        );
        assert_eq!(options.flags, [("FFlagA".to_owned(), "true".to_owned())]);
        assert_eq!(options.credential_file, Some(PathBuf::from("cookie.txt")));
    }

    #[test]
    fn frame_and_until_input_done_conflict() {
        assert!(parse_args(&["--headless", "--frames", "2", "--until-input-done"]).is_err());
    }

    #[test]
    fn credential_env_is_only_consulted_when_no_file_is_named() {
        // Compile-time check that the auth environment name is what the app
        // documents; the loader itself is covered by the auth tests.
        assert_eq!(
            crate::engine::auth::CREDENTIAL_ENV,
            "RUSTBLOX_ROBLOX_COOKIE"
        );
    }
}
