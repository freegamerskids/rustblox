//! `player corescripts`: inspect and extract a client's CoreScripts pack.
//!
//! The pack lives in the client's `ExtraContent/models` directory (or in
//! `extracontent-models.zip` / an Android APK), not in the executable. This
//! command accepts any of those inputs, resolves the companion content package
//! for a bare executable, and prints or writes the module tree.

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use rbx_clientpack::{Entry, Format, Pack, Source};

use crate::CliError;

const HELP: &str = "\
rustblox player corescripts: inspect a Roblox client's CoreScripts pack

Usage:
  player corescripts list --from <FILE|DIR> [--packages <FILE|DIR>] [--version <V>]
  player corescripts extract --from <FILE|DIR> [--out <DIR>]
                             [--packages <FILE|DIR>] [--version <V>]

The CoreScripts, CorePackages and Lua app are shipped as binary models in
ExtraContent/models (UniversalApp.rbxm, InExperience.rbxm). `--from` may be a
client executable, a model, extracontent-models.zip, an APK, RobloxApp.zip or
an install directory. A desktop executable does not embed the pack; the
companion package is looked for next to the binary and in
rbx-corescripts-cache/<version>/dl.

Options:
  --from <PATH>      Input to inspect (required)
  --packages <PATH>  ExtraContent directory or extracontent-models.zip
  --out <DIR>        Output tree (default rbx-corescripts-cache/<version>/tree)
  --version <V>      Version used for the default output path and cache lookup
  -h, --help         Print this help
";

/// Runs the subcommand.
pub fn run(args: &[OsString], stdout: &mut impl Write) -> Result<ExitCode, CliError> {
    let options = match parse(args)? {
        Parse::Help => {
            stdout
                .write_all(HELP.as_bytes())
                .map_err(CliError::Output)?;
            return Ok(ExitCode::SUCCESS);
        }
        Parse::Options(options) => options,
    };

    let report = resolve(&options)?;
    match options.command {
        Command::List => list(&report, stdout),
        Command::Extract => extract(&report, &options, stdout),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Command {
    List,
    Extract,
}

#[derive(Debug)]
struct Options {
    command: Command,
    from: PathBuf,
    packages: Option<PathBuf>,
    out: Option<PathBuf>,
    version: Option<String>,
}

#[derive(Debug)]
enum Parse {
    Help,
    Options(Options),
}

fn parse(args: &[OsString]) -> Result<Parse, CliError> {
    let mut args = args.iter();
    let Some(command) = args.next() else {
        return Err(CliError::Usage(
            "missing `corescripts` subcommand (expected `list` or `extract`)".to_owned(),
        ));
    };
    let command = match command.to_str() {
        Some("list") => Command::List,
        Some("extract") => Command::Extract,
        Some("-h" | "--help" | "help") => return Ok(Parse::Help),
        Some(other) => {
            return Err(CliError::Usage(format!(
                "unknown corescripts subcommand `{other}`; expected `list` or `extract`"
            )));
        }
        None => {
            return Err(CliError::Usage(
                "the corescripts subcommand must be valid UTF-8".to_owned(),
            ));
        }
    };

    let mut from = None;
    let mut packages = None;
    let mut out = None;
    let mut version = None;
    while let Some(argument) = args.next() {
        let Some(text) = argument.to_str() else {
            return Err(CliError::Usage(
                "corescripts options must be valid UTF-8".to_owned(),
            ));
        };
        if text == "-h" || text == "--help" {
            return Ok(Parse::Help);
        }
        let (name, inline) = match text.split_once('=') {
            Some((name, value)) => (name, Some(value.to_owned())),
            None => (text, None),
        };
        let mut value = || -> Result<String, CliError> {
            if let Some(value) = inline.clone() {
                return Ok(value);
            }
            let Some(next) = args.next() else {
                return Err(CliError::Usage(format!("--{name} needs a value")));
            };
            next.to_str()
                .map(str::to_owned)
                .ok_or_else(|| CliError::Usage(format!("--{name} must be valid UTF-8")))
        };
        match name {
            "--from" => from = Some(PathBuf::from(value()?)),
            "--packages" => packages = Some(PathBuf::from(value()?)),
            "--out" => out = Some(PathBuf::from(value()?)),
            "--version" => version = Some(value()?),
            other => {
                return Err(CliError::Usage(format!(
                    "unknown corescripts option `{other}`"
                )));
            }
        }
    }

    let Some(from) = from else {
        return Err(CliError::Usage(
            "corescripts needs --from <FILE|DIR>".to_owned(),
        ));
    };
    if command == Command::List && out.is_some() {
        return Err(CliError::Usage(
            "--out is only valid with `corescripts extract`".to_owned(),
        ));
    }
    Ok(Parse::Options(Options {
        command,
        from,
        packages,
        out,
        version,
    }))
}

#[derive(Debug)]
struct Report {
    format: Option<Format>,
    version: Option<String>,
    origin: String,
    packs: Vec<Pack>,
}

fn resolve(options: &Options) -> Result<Report, CliError> {
    let from = &options.from;
    let metadata = fs::metadata(from).map_err(|error| {
        CliError::Corescripts(format!("cannot read {}: {error}", from.display()))
    })?;
    if metadata.is_dir() {
        let (packs, version) = load_directory(from)?;
        if packs.is_empty() {
            return Err(CliError::Corescripts(format!(
                "no CoreScripts models found under {}",
                from.display()
            )));
        }
        return Ok(Report {
            format: None,
            version: options
                .version
                .clone()
                .or(version)
                .or_else(|| version_from_path(from)),
            origin: from.display().to_string(),
            packs,
        });
    }

    let bytes = fs::read(from).map_err(|error| {
        CliError::Corescripts(format!("cannot read {}: {error}", from.display()))
    })?;
    let extraction = rbx_clientpack::extract(&bytes)
        .map_err(|error| CliError::Corescripts(format!("{}: {error}", from.display())))?;
    let path_version = version_from_path(from);
    let mut report = Report {
        format: Some(extraction.format),
        version: options
            .version
            .clone()
            .or(extraction.version)
            .or(path_version),
        origin: from.display().to_string(),
        packs: extraction.packs,
    };
    if report.version.is_none() && extraction.format == Format::Apk {
        report.version = android_version_from_siblings(from);
    }
    if report.packs.is_empty() {
        let candidates =
            external_candidates(from, report.version.as_deref(), options.packages.as_deref());
        for candidate in candidates {
            let (packs, version) = load_path(&candidate)?;
            if !packs.is_empty() {
                report.packs = packs;
                if report.version.is_none() {
                    report.version = version;
                }
                report.origin = format!("{} ({})", from.display(), candidate.display());
                break;
            }
        }
    }
    if report.packs.is_empty() {
        return Err(CliError::Corescripts(format!(
            "{} contains no embedded CoreScripts pack and no ExtraContent package was found; \
             pass --packages <extracontent-models.zip|ExtraContent/models>",
            from.display()
        )));
    }
    Ok(report)
}

/// Reads the client version from a sibling split APK when the base APK only
/// carries the content models.
fn android_version_from_siblings(from: &Path) -> Option<String> {
    let parent = from.parent()?;
    let mut siblings: Vec<PathBuf> = fs::read_dir(parent)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "apk"))
        .collect();
    siblings.sort();
    for sibling in siblings {
        if sibling == from {
            continue;
        }
        let bytes = fs::read(&sibling).ok()?;
        let archive = rbx_clientpack::ZipArchive::parse(&bytes).ok()?;
        for entry in archive.entries() {
            if entry.name().starts_with("lib/") && entry.name().ends_with("libroblox.so") {
                let data = archive.read(entry).ok()?;
                if let Some(version) = rbx_clientpack::detect_version(&data) {
                    return Some(version);
                }
            }
        }
    }
    None
}

fn load_path(path: &Path) -> Result<(Vec<Pack>, Option<String>), CliError> {
    let metadata = fs::metadata(path).map_err(|error| {
        CliError::Corescripts(format!("cannot read {}: {error}", path.display()))
    })?;
    if metadata.is_dir() {
        return load_directory(path);
    }
    let bytes = fs::read(path).map_err(|error| {
        CliError::Corescripts(format!("cannot read {}: {error}", path.display()))
    })?;
    if rbx_clientpack::sniff(&bytes) == Format::Model {
        let name = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("model");
        let pack = rbx_clientpack::pack_from_model(&bytes, name)
            .map_err(|error| CliError::Corescripts(format!("{}: {error}", path.display())))?;
        return Ok((vec![pack], rbx_clientpack::detect_version(&bytes)));
    }
    let extraction = rbx_clientpack::extract(&bytes)
        .map_err(|error| CliError::Corescripts(format!("{}: {error}", path.display())))?;
    Ok((extraction.packs, extraction.version))
}

fn load_directory(directory: &Path) -> Result<(Vec<Pack>, Option<String>), CliError> {
    let extra_models = directory.join("ExtraContent").join("models");
    if extra_models.is_dir() {
        return load_models_directory(&extra_models);
    }
    let content_models = directory.join("content").join("models");
    if content_models.is_dir() {
        return load_models_directory(&content_models);
    }
    let zip = directory.join("extracontent-models.zip");
    if zip.is_file() {
        return load_path(&zip);
    }
    let models = directory.join("models");
    if models.is_dir() {
        return load_models_directory(&models);
    }
    let mut paths = Vec::new();
    collect_models(directory, &mut paths)?;
    if let Ok(entries) = fs::read_dir(directory) {
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if path
                .file_name()
                .is_some_and(|name| name == "extracontent-models.zip")
            {
                paths.push(path);
            }
        }
    }
    paths.sort();
    if !paths.is_empty() {
        let mut packs = Vec::new();
        let mut version = None;
        for path in paths {
            let (found, found_version) = load_path(&path)?;
            packs.extend(found.into_iter().filter(|pack| pack.patch_root));
            version = version.or(found_version);
        }
        return Ok((packs, version));
    }
    Err(CliError::Corescripts(format!(
        "{} has no ExtraContent/models, content/models, extracontent-models.zip or *.rbxm",
        directory.display()
    )))
}

fn load_models_directory(directory: &Path) -> Result<(Vec<Pack>, Option<String>), CliError> {
    let mut paths = Vec::new();
    collect_models(directory, &mut paths)?;
    paths.sort();
    let mut packs = Vec::new();
    let mut version = None;
    for path in paths {
        let (found, found_version) = load_path(&path)?;
        packs.extend(found.into_iter().filter(|pack| pack.patch_root));
        version = version.or(found_version);
    }
    Ok((packs, version))
}

fn collect_models(directory: &Path, out: &mut Vec<PathBuf>) -> Result<(), CliError> {
    for entry in fs::read_dir(directory).map_err(|error| {
        CliError::Corescripts(format!("cannot read {}: {error}", directory.display()))
    })? {
        let entry = entry.map_err(|error| {
            CliError::Corescripts(format!("cannot read {}: {error}", directory.display()))
        })?;
        let path = entry.path();
        if path.is_dir() {
            collect_models(&path, out)?;
        } else if path
            .extension()
            .is_some_and(|extension| extension == "rbxm")
        {
            out.push(path);
        }
    }
    Ok(())
}

fn version_from_path(path: &Path) -> Option<String> {
    path.components().find_map(|component| {
        let text = component.as_os_str().to_str()?;
        rbx_clientpack::detect_version(text.as_bytes())
    })
}

fn external_candidates(
    from: &Path,
    version: Option<&str>,
    packages: Option<&Path>,
) -> Vec<PathBuf> {
    if let Some(packages) = packages {
        return vec![packages.to_path_buf()];
    }
    let mut candidates = Vec::new();
    if let Some(parent) = from.parent() {
        candidates.push(parent.join("ExtraContent").join("models"));
        candidates.push(parent.join("extracontent-models.zip"));
        candidates.push(parent.join("content").join("models"));
        if let Some(grandparent) = parent.parent() {
            candidates.push(
                grandparent
                    .join("Resources")
                    .join("ExtraContent")
                    .join("models"),
            );
            candidates.push(grandparent.join("extracontent-models.zip"));
        }
    }
    if let Ok(current) = std::env::current_dir() {
        for ancestor in current.ancestors().take(6) {
            push_cache_candidates(&mut candidates, ancestor, version);
        }
    }
    push_cache_candidates(&mut candidates, Path::new("/"), version);

    let mut seen = HashSet::new();
    candidates
        .into_iter()
        .filter(|path| path.exists())
        .filter(|path| seen.insert(path.clone()))
        .collect()
}

fn push_cache_candidates(candidates: &mut Vec<PathBuf>, root: &Path, version: Option<&str>) {
    let cache = root.join("rbx-corescripts-cache");
    if !cache.is_dir() {
        return;
    }
    if let Some(version) = version {
        candidates.push(
            cache
                .join(version)
                .join("dl")
                .join("extracontent-models.zip"),
        );
        return;
    }
    if let Ok(entries) = fs::read_dir(&cache) {
        let mut paths: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path().join("dl").join("extracontent-models.zip"))
            .filter(|path| path.is_file())
            .collect();
        paths.sort();
        candidates.extend(paths);
    }
}

fn list(report: &Report, stdout: &mut impl Write) -> Result<ExitCode, CliError> {
    let format = report
        .format
        .map(|format| format.as_str())
        .unwrap_or("install");
    writeln!(
        stdout,
        "source: {format}, version {}, packs {}",
        report.version.as_deref().unwrap_or("unknown"),
        report.packs.len()
    )
    .map_err(CliError::Output)?;
    writeln!(stdout, "origin: {}", report.origin).map_err(CliError::Output)?;
    for pack in &report.packs {
        let stats = pack.stats();
        writeln!(
            stdout,
            "pack {}: {} instances, {} folders, {} scripts, {} text, {} bytecode ({}), {} bytes",
            pack.name,
            stats.instances,
            stats.folders,
            stats.scripts,
            stats.text_sources,
            stats.bytecode_sources,
            bytecode_versions(&stats.bytecode_versions),
            stats.source_bytes
        )
        .map_err(CliError::Output)?;
        let mut top: BTreeMap<&str, usize> = BTreeMap::new();
        for entry in &pack.entries {
            if let Some(first) = entry.path.split('/').next() {
                *top.entry(first).or_default() += 1;
            }
        }
        let mut top: Vec<(&str, usize)> = top.into_iter().collect();
        top.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        let rendered: Vec<String> = top
            .iter()
            .take(8)
            .map(|(name, count)| format!("{name} ({count})"))
            .collect();
        writeln!(stdout, "  top: {}", rendered.join(", ")).map_err(CliError::Output)?;
    }
    Ok(ExitCode::SUCCESS)
}

fn extract(
    report: &Report,
    options: &Options,
    stdout: &mut impl Write,
) -> Result<ExitCode, CliError> {
    let version = report.version.as_deref().unwrap_or("unknown");
    let out = options.out.clone().unwrap_or_else(|| {
        PathBuf::from("rbx-corescripts-cache")
            .join(version)
            .join("tree")
    });
    fs::create_dir_all(&out).map_err(|error| {
        CliError::Corescripts(format!("cannot create {}: {error}", out.display()))
    })?;

    let mut used_pack_names = HashSet::new();
    let mut manifest_packs = Vec::new();
    for pack in &report.packs {
        let pack_dir = unique_name(&sanitize(&pack.name), &mut used_pack_names);
        let pack_root = out.join(&pack_dir);
        fs::create_dir_all(&pack_root).map_err(CliError::Output)?;
        let mut used_files = HashSet::new();
        let mut manifest_entries = Vec::new();
        let mut written = 0usize;
        for entry in &pack.entries {
            let relative = sanitized_path(&entry.path);
            if entry.class == rbx_clientpack::InstanceClass::Folder {
                let directory = pack_root.join(&relative);
                fs::create_dir_all(&directory).map_err(CliError::Output)?;
            }
            let Some(source) = &entry.source else {
                continue;
            };
            let parent = relative.parent().unwrap_or(Path::new(""));
            let directory = pack_root.join(parent);
            fs::create_dir_all(&directory).map_err(CliError::Output)?;
            let file_name = unique_file_name(parent.join(script_file_name(entry)), &mut used_files);
            let file_path = directory.join(file_name.file_name().unwrap_or(file_name.as_os_str()));
            match source {
                Source::Text(text) => fs::write(&file_path, text).map_err(CliError::Output)?,
                Source::Bytecode(bytecode) => {
                    fs::write(&file_path, &bytecode.payload).map_err(CliError::Output)?
                }
            }
            written += 1;
            manifest_entries.push(serde_json::json!({
                "path": entry.path,
                "raw_path": entry.raw_path,
                "class": entry.class.as_str(),
                "kind": source.kind(),
                "bytecode_version": source.bytecode_version(),
                "bytes": source.len(),
                "file": format!("{pack_dir}/{}", file_name.display()),
                "attributes": entry.attributes.is_some(),
            }));
        }
        manifest_packs.push(serde_json::json!({
            "name": pack.name,
            "origin": pack.origin,
            "directory": pack_dir,
            "entries": pack.entries.len(),
            "written": written,
            "stats": {
                "instances": pack.stats().instances,
                "folders": pack.stats().folders,
                "scripts": pack.stats().scripts,
                "text_sources": pack.stats().text_sources,
                "bytecode_sources": pack.stats().bytecode_sources,
                "source_bytes": pack.stats().source_bytes,
                "bytecode_versions": pack.stats().bytecode_versions,
            },
            "modules": manifest_entries,
        }));
    }

    let manifest = serde_json::json!({
        "schema": 1,
        "version": report.version,
        "format": report.format.map(Format::as_str),
        "origin": report.origin,
        "packs": manifest_packs,
    });
    let manifest_path = out.join("manifest.json");
    let mut file = fs::File::create(&manifest_path).map_err(CliError::Output)?;
    serde_json::to_writer(&mut file, &manifest).map_err(|error| {
        CliError::Corescripts(format!("cannot write {}: {error}", manifest_path.display()))
    })?;
    writeln!(
        stdout,
        "wrote {} packs to {} (manifest {})",
        report.packs.len(),
        out.display(),
        manifest_path.display()
    )
    .map_err(CliError::Output)?;
    Ok(ExitCode::SUCCESS)
}

fn bytecode_versions(versions: &BTreeMap<u8, usize>) -> String {
    if versions.is_empty() {
        return "none".to_owned();
    }
    versions
        .iter()
        .map(|(version, count)| format!("v{version} x{count}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn sanitized_path(path: &str) -> PathBuf {
    let mut result = PathBuf::new();
    for component in path.split('/') {
        result.push(sanitize(component));
    }
    result
}

fn sanitize(component: &str) -> String {
    let mut output = String::with_capacity(component.len());
    for character in component.chars() {
        if character.is_control()
            || matches!(
                character,
                '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*'
            )
        {
            output.push('_');
        } else {
            output.push(character);
        }
    }
    if output.is_empty() || output == "." || output == ".." {
        output = "_".to_owned();
    }
    output
}

fn unique_name(name: &str, used: &mut HashSet<String>) -> String {
    if used.insert(name.to_owned()) {
        return name.to_owned();
    }
    for suffix in 2.. {
        let candidate = format!("{name}~{suffix}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
    }
    unreachable!("an unused pack name always exists")
}

fn unique_file_name(path: PathBuf, used: &mut HashSet<String>) -> PathBuf {
    let key = path.to_string_lossy().into_owned();
    if used.insert(key) {
        return path;
    }
    for suffix in 2.. {
        let candidate = PathBuf::from(format!("{}~{}", path.display(), suffix));
        if used.insert(candidate.to_string_lossy().into_owned()) {
            return candidate;
        }
    }
    unreachable!("an unused file name always exists")
}

fn script_file_name(entry: &Entry) -> String {
    let stem = sanitize(entry.path.rsplit('/').next().unwrap_or("script"));
    let class = match entry.class {
        rbx_clientpack::InstanceClass::ModuleScript => "module",
        rbx_clientpack::InstanceClass::LocalScript => "client",
        rbx_clientpack::InstanceClass::Script => "server",
        ref other => other.as_str(),
    };
    let extension = match &entry.source {
        Some(Source::Bytecode(_)) => "luau.bc",
        _ => "luau",
    };
    format!("{stem}.{class}.{extension}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn parses_a_list_invocation() {
        let parsed = parse(&args(&[
            "list",
            "--from",
            "client.exe",
            "--packages=content.zip",
        ]))
        .expect("parses");
        let Parse::Options(options) = parsed else {
            panic!("options");
        };
        assert_eq!(options.command, Command::List);
        assert_eq!(options.from, PathBuf::from("client.exe"));
        assert_eq!(options.packages, Some(PathBuf::from("content.zip")));
        assert_eq!(options.out, None);
    }

    #[test]
    fn rejects_out_for_list() {
        let error = parse(&args(&["list", "--from", "client", "--out", "tree"]))
            .expect_err("out is extract-only");
        assert!(matches!(error, CliError::Usage(_)));
    }

    #[test]
    fn requires_an_input() {
        let error = parse(&args(&["extract"])).expect_err("from is required");
        assert!(matches!(error, CliError::Usage(_)));
    }

    #[test]
    fn finds_a_version_in_the_cache_path() {
        assert_eq!(
            version_from_path(Path::new(
                "/tmp/rbx-corescripts-cache/0.750.0.7502041/dl/extracontent-models.zip"
            )),
            Some("0.750.0.7502041".to_owned())
        );
    }

    #[test]
    fn sanitizes_path_components() {
        assert_eq!(sanitize("Core/Gui: thing?"), "Core_Gui_ thing_");
        assert_eq!(sanitize(".."), "_");
        assert_eq!(sanitize(""), "_");
    }
}
