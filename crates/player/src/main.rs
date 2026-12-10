//! The `player` command line: a headless rustblox place runner.

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use player::engine::{self, Engine, EngineError};
use rbx_script::ScriptContextKind;

/// Frames advanced after boot when `--frames` is absent.
const DEFAULT_FRAMES: u64 = 60;
/// Simulated seconds per frame when `--dt` is absent.
const DEFAULT_DT: f64 = 1.0 / 60.0;

const HELP: &str = "\
rustblox player: headless place runner

Usage:
  player run <place.rbxl|place.rbxlx|model.rbxm|model.rbxmx> [options]

Options:
  --frames <N>       Frames to advance after boot (default 60)
  --dt <SECONDS>     Simulated seconds per frame (default 1/60)
  --context <KIND>   Script context: server or client (default server)
  --strict           Exit with status 3 when a script error was uncaught
  --verbose          Report import skips and notes on stderr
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
        Err(CliError::Output(error)) => {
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
    /// Writing host output failed.
    Output(io::Error),
}

/// A parsed invocation.
#[derive(Debug)]
enum Invocation {
    /// Print the help text and exit successfully.
    Help,
    /// Run a place with these options.
    Run(RunOptions),
}

/// Options for one headless run.
#[derive(Debug)]
struct RunOptions {
    place: PathBuf,
    frames: u64,
    dt: f64,
    kind: ScriptContextKind,
    strict: bool,
    verbose: bool,
}

fn dispatch(
    args: impl IntoIterator<Item = OsString>,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> Result<ExitCode, CliError> {
    match parse(args).map_err(CliError::Usage)? {
        Invocation::Help => {
            stdout
                .write_all(HELP.as_bytes())
                .map_err(CliError::Output)?;
            Ok(ExitCode::SUCCESS)
        }
        Invocation::Run(options) => execute(options, stdout, stderr),
    }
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

    let mut engine = Engine::new(loaded.dom, options.kind).map_err(CliError::Engine)?;
    engine.boot();
    let mut uncaught = emit(&mut engine, stdout, stderr)?;
    for _ in 0..options.frames {
        engine.advance(options.dt);
        uncaught += emit(&mut engine, stdout, stderr)?;
    }

    if options.strict && uncaught > 0 {
        return Ok(ExitCode::from(3));
    }
    Ok(ExitCode::SUCCESS)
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

/// Parses `run <place> [options]`.
fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Invocation, String> {
    let mut args = args.into_iter();
    let Some(command) = args.next() else {
        return Err("missing command (try `player --help`)".to_owned());
    };
    let command = command
        .to_str()
        .ok_or_else(|| "the command must be valid UTF-8".to_owned())?;
    match command {
        "-h" | "--help" | "help" => return Ok(Invocation::Help),
        "run" => {}
        other => return Err(format!("unknown command `{other}`; expected `run`")),
    }

    let mut args = args.peekable();
    let mut place = None;
    let mut frames = DEFAULT_FRAMES;
    let mut dt = DEFAULT_DT;
    let mut kind = ScriptContextKind::Server;
    let mut strict = false;
    let mut verbose = false;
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
                match name {
                    "frames" => {
                        let value = option_value(&mut args, inline, "--frames")?;
                        frames = value.parse::<u64>().map_err(|_| {
                            format!("--frames expects a non-negative integer, got `{value}`")
                        })?;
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
                    }
                    "context" => {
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
                    "strict" => {
                        if inline.is_some() {
                            return Err("--strict does not take a value".to_owned());
                        }
                        strict = true;
                    }
                    "verbose" => {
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
        if place.replace(PathBuf::from(argument)).is_some() {
            return Err("more than one place file was given".to_owned());
        }
    }

    let place = place.ok_or_else(|| "missing place file".to_owned())?;
    Ok(Invocation::Run(RunOptions {
        place,
        frames,
        dt,
        kind,
        strict,
        verbose,
    }))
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
