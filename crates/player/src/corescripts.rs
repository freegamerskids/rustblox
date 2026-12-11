//! `player corescripts`: inspect a client's CoreScripts pack and fetch the
//! same version's Studio source packages.
//!
//! The compiled pack lives in the client's `ExtraContent/models` directory (or
//! in `extracontent-models.zip` / an Android APK), not in the executable.
//! `list` and `extract` accept any of those inputs, resolve the companion
//! content package for a bare executable, and print or write the module tree.
//! `fetch-source` resolves the same version's `WindowsStudio64` build, verifies
//! the deploy packages against the setup manifest, and unpacks the source into
//! the cache contract `source/{CoreScripts,LuaPackages,PlayerScripts}`.

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use rbx_clientpack::{
    Entry, FetchRequest, FetchResponse, Format, Pack, PackageManifest, STUDIO_LUAPACKAGES_PACKAGE,
    STUDIO_SCRIPT_PACKAGE, Source, SourceError, SourceTransport, StudioVersion, download_package,
    fetch_manifest, unpack_luapackages, unpack_scripts, verify_package,
};

use crate::CliError;

const HELP: &str = "\
rustblox player corescripts: inspect a Roblox client's CoreScripts pack

Usage:
  player corescripts list --from <FILE|DIR> [--packages <FILE|DIR>] [--version <V>]
  player corescripts extract --from <FILE|DIR> [--out <DIR>]
                             [--packages <FILE|DIR>] [--version <V>]
  player corescripts fetch-source [--version <V>] [--cache-dir <DIR>]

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

fetch-source options:
  --version <V>      Studio deploy hash (`version-…`) or dotted version
  --cache-dir <DIR>  Cache root (default rbx-corescripts-cache)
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

    match options.command {
        Command::FetchSource => fetch_source(&options, stdout),
        Command::List | Command::Extract => {
            let report = resolve(&options)?;
            match options.command {
                Command::List => list(&report, stdout),
                Command::Extract => extract(&report, &options, stdout),
                Command::FetchSource => unreachable!("handled above"),
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Command {
    List,
    Extract,
    FetchSource,
}

#[derive(Debug)]
struct Options {
    command: Command,
    from: Option<PathBuf>,
    packages: Option<PathBuf>,
    out: Option<PathBuf>,
    cache_dir: Option<PathBuf>,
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
            "missing corescripts subcommand (expected `list`, `extract` or `fetch-source`)"
                .to_owned(),
        ));
    };
    let command = match command.to_str() {
        Some("list") => Command::List,
        Some("extract") => Command::Extract,
        Some("fetch-source") => Command::FetchSource,
        Some("-h" | "--help" | "help") => return Ok(Parse::Help),
        Some(other) => {
            return Err(CliError::Usage(format!(
                "unknown corescripts subcommand `{other}`; expected `list`, `extract` or `fetch-source`"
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
    let mut cache_dir = None;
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
            "--cache-dir" => cache_dir = Some(PathBuf::from(value()?)),
            "--version" => version = Some(value()?),
            other => {
                return Err(CliError::Usage(format!(
                    "unknown corescripts option `{other}`"
                )));
            }
        }
    }

    match command {
        Command::List | Command::Extract => {
            if from.is_none() {
                return Err(CliError::Usage(
                    "corescripts needs --from <FILE|DIR>".to_owned(),
                ));
            }
            if command == Command::List && out.is_some() {
                return Err(CliError::Usage(
                    "--out is only valid with `corescripts extract`".to_owned(),
                ));
            }
        }
        Command::FetchSource => {
            if from.is_some() {
                return Err(CliError::Usage(
                    "--from is not valid with `corescripts fetch-source`".to_owned(),
                ));
            }
            if packages.is_some() || out.is_some() {
                return Err(CliError::Usage(
                    "--packages and --out are not valid with `corescripts fetch-source`".to_owned(),
                ));
            }
        }
    }
    Ok(Parse::Options(Options {
        command,
        from,
        packages,
        out,
        cache_dir,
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
    let Some(from) = options.from.as_deref() else {
        return Err(CliError::Usage(
            "corescripts needs --from <FILE|DIR>".to_owned(),
        ));
    };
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

struct UreqSourceTransport {
    agent: ureq::Agent,
}

impl std::fmt::Debug for UreqSourceTransport {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("UreqSourceTransport")
            .field("endpoint", &rbx_clientpack::STUDIO_VERSION_ENDPOINT)
            .finish_non_exhaustive()
    }
}

impl UreqSourceTransport {
    fn new() -> Self {
        Self {
            agent: ureq::AgentBuilder::new()
                .timeout(std::time::Duration::from_secs(60))
                .build(),
        }
    }
}

impl SourceTransport for UreqSourceTransport {
    fn fetch(&self, request: FetchRequest<'_>) -> Result<FetchResponse, SourceError> {
        let response = match self
            .agent
            .get(request.url)
            .set("User-Agent", rbx_assets::CLIENT_PACKAGE_USER_AGENT)
            .set("Accept", "*/*")
            .call()
        {
            Ok(response) => response,
            Err(ureq::Error::Status(status, _)) => {
                return Ok(FetchResponse {
                    status,
                    bytes: Vec::new(),
                });
            }
            Err(ureq::Error::Transport(error)) => {
                return Err(SourceError::Transport(error.to_string()));
            }
        };
        let status = response.status();
        if status != 200 {
            return Ok(FetchResponse {
                status,
                bytes: Vec::new(),
            });
        }
        let mut bytes = Vec::new();
        response
            .into_reader()
            .take(request.max_bytes.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|error| SourceError::Transport(error.to_string()))?;
        if bytes.len() as u64 > request.max_bytes {
            return Err(SourceError::Transport(format!(
                "{} exceeded {} bytes",
                request.url, request.max_bytes
            )));
        }
        Ok(FetchResponse { status, bytes })
    }
}

fn fetch_source(options: &Options, stdout: &mut impl Write) -> Result<ExitCode, CliError> {
    let transport = UreqSourceTransport::new();
    let version = match options.version.as_deref() {
        Some(value) => StudioVersion::resolve_override(&transport, value),
        None => StudioVersion::resolve(&transport),
    }
    .map_err(|error| CliError::Corescripts(format!("Studio version: {error}")))?;
    let manifest = fetch_manifest(&transport, &version)
        .map_err(|error| CliError::Corescripts(error.to_string()))?;
    let scripts_entry = required_package(&manifest, STUDIO_SCRIPT_PACKAGE)?;
    let luapackages_entry = required_package(&manifest, STUDIO_LUAPACKAGES_PACKAGE)?;

    let cache_root = options
        .cache_dir
        .clone()
        .unwrap_or_else(|| PathBuf::from("rbx-corescripts-cache"));
    let version_dir = cache_root.join(version.cache_key());
    let studio_dir = version_dir.join("studio");
    fs::create_dir_all(&studio_dir).map_err(CliError::Output)?;

    let (scripts, scripts_state) = load_or_fetch(&transport, &version, scripts_entry, &studio_dir)?;
    let (luapackages, luapackages_state) =
        load_or_fetch(&transport, &version, luapackages_entry, &studio_dir)?;

    let mut tree = unpack_scripts(&scripts)
        .map_err(|error| CliError::Corescripts(format!("{STUDIO_SCRIPT_PACKAGE}: {error}")))?;
    check_unpacked(scripts_entry, tree.total_bytes())?;
    let lua_tree = unpack_luapackages(&luapackages)
        .map_err(|error| CliError::Corescripts(format!("{STUDIO_LUAPACKAGES_PACKAGE}: {error}")))?;
    check_unpacked(luapackages_entry, lua_tree.total_bytes())?;
    tree.extend(lua_tree)
        .map_err(|error| CliError::Corescripts(error.to_string()))?;

    let source_dir = version_dir.join("source");
    if source_dir.is_dir() {
        fs::remove_dir_all(&source_dir).map_err(CliError::Output)?;
    } else if source_dir.exists() {
        fs::remove_file(&source_dir).map_err(CliError::Output)?;
    }
    let mut written = 0usize;
    for file in tree.files() {
        let path = source_dir.join(&file.path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(CliError::Output)?;
        }
        fs::write(&path, &file.bytes).map_err(CliError::Output)?;
        written += 1;
    }

    writeln!(
        stdout,
        "Studio source {} ({})",
        version.version(),
        version.upload()
    )
    .map_err(CliError::Output)?;
    writeln!(
        stdout,
        "  {STUDIO_SCRIPT_PACKAGE}: {scripts_state}, md5 {}",
        scripts_entry.md5_hex()
    )
    .map_err(CliError::Output)?;
    writeln!(
        stdout,
        "  {STUDIO_LUAPACKAGES_PACKAGE}: {luapackages_state}, md5 {}",
        luapackages_entry.md5_hex()
    )
    .map_err(CliError::Output)?;
    writeln!(
        stdout,
        "wrote {written} files to {} ({} CoreScripts, {} LuaPackages, {} PlayerScripts)",
        source_dir.display(),
        count_root(&tree, "CoreScripts"),
        count_root(&tree, "LuaPackages"),
        count_root(&tree, "PlayerScripts")
    )
    .map_err(CliError::Output)?;
    Ok(ExitCode::SUCCESS)
}

fn required_package<'a>(
    manifest: &'a PackageManifest,
    name: &str,
) -> Result<&'a rbx_clientpack::PackageEntry, CliError> {
    manifest
        .get(name)
        .ok_or_else(|| CliError::Corescripts(format!("deploy manifest has no {name}")))
}

fn load_or_fetch(
    transport: &dyn SourceTransport,
    version: &StudioVersion,
    entry: &rbx_clientpack::PackageEntry,
    studio_dir: &Path,
) -> Result<(Vec<u8>, &'static str), CliError> {
    let path = studio_dir.join(&entry.name);
    if let Ok(bytes) = fs::read(&path)
        && verify_package(&bytes, entry).is_ok()
    {
        return Ok((bytes, "cached"));
    }
    let bytes = download_package(transport, version, entry)
        .map_err(|error| CliError::Corescripts(error.to_string()))?;
    fs::write(&path, &bytes).map_err(CliError::Output)?;
    Ok((bytes, "downloaded"))
}

fn check_unpacked(entry: &rbx_clientpack::PackageEntry, actual: u64) -> Result<(), CliError> {
    if actual == entry.unpacked_size {
        Ok(())
    } else {
        Err(CliError::Corescripts(format!(
            "{} unpacked size mismatch: manifest {}, archive {actual}",
            entry.name, entry.unpacked_size
        )))
    }
}

fn count_root(tree: &rbx_clientpack::SourceTree, root: &str) -> usize {
    tree.files()
        .iter()
        .filter(|file| file.path.split('/').next() == Some(root))
        .count()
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
        assert_eq!(options.from, Some(PathBuf::from("client.exe")));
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
    fn parses_fetch_source() {
        let parsed = parse(&args(&[
            "fetch-source",
            "--version",
            "version-1c723b482cbb4ba4",
            "--cache-dir",
            "cache",
        ]))
        .expect("parses");
        let Parse::Options(options) = parsed else {
            panic!("options");
        };
        assert_eq!(options.command, Command::FetchSource);
        assert_eq!(options.from, None);
        assert_eq!(options.version.as_deref(), Some("version-1c723b482cbb4ba4"));
        assert_eq!(options.cache_dir, Some(PathBuf::from("cache")));
    }

    #[test]
    fn rejects_from_for_fetch_source() {
        let error =
            parse(&args(&["fetch-source", "--from", "client"])).expect_err("from is not valid");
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
