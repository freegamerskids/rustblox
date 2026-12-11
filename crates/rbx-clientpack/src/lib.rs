//! Runtime extraction of Roblox's client content packs.
//!
//! The official client does not keep CoreScripts, CorePackages or the Lua app
//! in its executable. It ships them as binary Roblox models under
//! `ExtraContent/models` (`UniversalApp/UniversalApp.rbxm` and
//! `InExperience/InExperience.rbxm` in 0.750), either next to an installed
//! client, in the `extracontent-models.zip` setup package, or inside the
//! Android `base.apk`. Every script in those models is a `ModuleScript` whose
//! `Source` property holds compiled Luau bytecode behind an eight-byte
//! signature.
//!
//! The compiled-pack side is pure parsing: the caller supplies the bytes of a
//! model, an archive or a client executable, and receives the module tree. The
//! source side resolves and verifies the same version's Studio source packages
//! through a caller-supplied transport and performs no filesystem I/O of its
//! own. See `docs/spec/corescripts-pack.md` for both layouts.
//!
//! # Layout in one paragraph
//!
//! The model root is a `Folder` named `PatchRoot`. Its `CoreScripts` child
//! holds the internal core-script registry (starters, server scripts and the
//! `CoreScripts` module library); its `DataModelInstances` child holds a
//! `CoreGui` tree and a `CorePackages` tree that the engine copies into the
//! DataModel. [`Pack::entries`] flattens the tree, strips the `PatchRoot` and
//! `DataModelInstances` containers, and records both the resulting destination
//! path and the original path inside the model.
//!
//! A script's `Source` is normally a binary string that starts with
//! [`COMPILED_SOURCE_MAGIC`], followed by a serialized Luau chunk (version 14
//! and type version 3 in 0.750) and 24 trailing bytes. [`Source::Bytecode`]
//! exposes the bytes after the signature unchanged.

mod archive;
mod compiled;
mod model;
mod source;
mod version;

use std::fmt;

pub use archive::{ZipArchive, ZipEntry, ZipError};
pub use compiled::{Bytecode, COMPILED_SOURCE_MAGIC};
pub use model::{Entry, InstanceClass, Pack, Source, Stats, pack_from_model};
pub use source::{
    FetchRequest, FetchResponse, LUA_PACKAGES_SOURCE_ROOT, PINNED_STUDIO_UPLOAD,
    PINNED_STUDIO_VERSION, PLAYER_SCRIPT_SOURCE_ROOT, PackageEntry, PackageManifest,
    SCRIPT_SOURCE_ROOT, SETUP_CDN_BASE, STUDIO_LUAPACKAGES_PACKAGE, STUDIO_SCRIPT_PACKAGE,
    STUDIO_VERSION_ENDPOINT, SourceError, SourceFile, SourceTransport, SourceTree, StudioVersion,
    download_package, fetch_manifest, unpack_luapackages, unpack_scripts, verify_package,
};
pub use version::detect_version;

/// A supported input container.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// A macOS Mach-O executable.
    MachO,
    /// A Windows PE executable or DLL.
    Pe,
    /// A Linux or Android ELF shared object or executable.
    Elf,
    /// A generic ZIP archive.
    Zip,
    /// A ZIP archive with Android application entries.
    Apk,
    /// A binary Roblox model (`<roblox!`).
    Model,
    /// The bytes did not match any supported container.
    Unknown,
}

impl Format {
    /// A short human-readable name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MachO => "Mach-O",
            Self::Pe => "PE",
            Self::Elf => "ELF",
            Self::Zip => "ZIP",
            Self::Apk => "APK",
            Self::Model => "RBXM",
            Self::Unknown => "unknown",
        }
    }
}

/// A supported input that has been inspected.
#[derive(Debug)]
pub struct Extraction {
    /// The detected outer container.
    pub format: Format,
    /// The client version string when one could be read from the bytes.
    pub version: Option<String>,
    /// Script packs embedded in the input, in file order.
    pub packs: Vec<Pack>,
    /// For a ZIP archive, the format of an embedded client executable.
    pub embedded_client: Option<Format>,
}

/// Sniffs the container format from the leading bytes.
///
/// ZIP signatures are checked first because an APK is also a ZIP. A ZIP is
/// reported as [`Format::Zip`]; [`extract`] upgrades it to [`Format::Apk`] when
/// Android entries are present.
pub fn sniff(bytes: &[u8]) -> Format {
    if bytes.starts_with(b"<roblox!") {
        Format::Model
    } else if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") {
        Format::Zip
    } else if bytes.starts_with(&[0xcf, 0xfa, 0xed, 0xfe])
        || bytes.starts_with(&[0xce, 0xfa, 0xed, 0xfe])
        || bytes.starts_with(&[0xfe, 0xed, 0xfa, 0xcf])
        || bytes.starts_with(&[0xfe, 0xed, 0xfa, 0xce])
    {
        Format::MachO
    } else if bytes.starts_with(b"MZ") {
        Format::Pe
    } else if bytes.starts_with(b"\x7fELF") {
        Format::Elf
    } else {
        Format::Unknown
    }
}

/// Extracts every script pack contained in `bytes`.
///
/// * A binary model is parsed directly.
/// * A ZIP or APK is scanned for `PatchRoot` models in any `*.rbxm` entry.
///   When no model is present, an embedded client executable is identified and
///   its version is reported.
/// * A Mach-O, PE or ELF executable is scanned for an embedded model or a
///   nested model archive. A client that keeps its content in `ExtraContent`
///   returns no packs; the caller resolves the content package itself.
pub fn extract(bytes: &[u8]) -> Result<Extraction, Error> {
    let format = sniff(bytes);
    match format {
        Format::Model => {
            let pack = model::pack_from_model(bytes, model_name("model"))?;
            Ok(Extraction {
                format,
                version: detect_version(bytes),
                packs: vec![pack],
                embedded_client: None,
            })
        }
        Format::Zip | Format::Apk => extract_zip(bytes),
        Format::MachO | Format::Pe | Format::Elf => {
            let packs = scan_embedded_packs(bytes);
            Ok(Extraction {
                format,
                version: detect_version(bytes),
                packs,
                embedded_client: None,
            })
        }
        Format::Unknown => Err(Error::UnsupportedFormat {
            magic: bytes.iter().take(8).copied().collect(),
        }),
    }
}

fn extract_zip(bytes: &[u8]) -> Result<Extraction, Error> {
    let archive = ZipArchive::parse(bytes).map_err(Error::Zip)?;
    let is_apk = archive.is_android_application();
    let mut packs = Vec::new();
    for entry in archive.entries() {
        if !entry.name().ends_with(".rbxm") {
            continue;
        }
        let data = archive.read(entry).map_err(Error::Zip)?;
        if sniff(&data) != Format::Model {
            continue;
        }
        let pack = model::pack_from_model(&data, model_name(entry.name()))?;
        if !pack.patch_root || !pack.entries.iter().any(|entry| entry.source.is_some()) {
            continue;
        }
        packs.push(pack);
    }

    let mut version = None;
    let mut embedded_client = None;
    if packs.is_empty() {
        for entry in archive.entries() {
            if !is_client_binary_name(entry.name()) {
                continue;
            }
            let data = archive.read(entry).map_err(Error::Zip)?;
            let format = sniff(&data);
            if matches!(format, Format::MachO | Format::Pe | Format::Elf) {
                embedded_client = Some(format);
                version = detect_version(&data);
                if version.is_some() {
                    break;
                }
            }
        }
        if version.is_none() {
            version = archive.client_version().map_err(Error::Zip)?;
        }
    } else if is_apk {
        version = archive.client_version().map_err(Error::Zip)?;
    }

    Ok(Extraction {
        format: if is_apk { Format::Apk } else { Format::Zip },
        version,
        packs,
        embedded_client,
    })
}

fn is_client_binary_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with("robloxplayerbeta.exe")
        || lower.ends_with("robloxplayerbeta.dll")
        || lower.ends_with("/robloxplayer")
        || lower == "robloxplayer"
        || lower.ends_with("/libroblox.so")
        || lower.ends_with(".exe")
}

fn model_name(path: &str) -> String {
    let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let stem = file.strip_suffix(".rbxm").unwrap_or(file);
    if stem.is_empty() {
        "model".to_owned()
    } else {
        stem.to_owned()
    }
}

/// Scans a client executable for a model or a ZIP archive embedded in its
/// bytes.
///
/// The 0.750 desktop clients embed neither, but the scan is cheap and makes
/// the parser work for a client that does carry its content inside the
/// executable.
fn scan_embedded_packs(bytes: &[u8]) -> Vec<Pack> {
    let mut packs = Vec::new();

    let mut offset = 0;
    while let Some(found) = find(&bytes[offset..], b"<roblox!") {
        let start = offset + found;
        if let Ok(pack) = model::pack_from_model(&bytes[start..], model_name("embedded"))
            && pack.patch_root
            && pack.entries.iter().any(|entry| entry.source.is_some())
        {
            packs.push(pack);
        }
        offset = start + 1;
    }

    offset = 0;
    while let Some(found) = find(&bytes[offset..], b"PK\x03\x04") {
        let start = offset + found;
        if let Ok(archive) = ZipArchive::parse(&bytes[start..]) {
            for entry in archive.entries() {
                if !entry.name().ends_with(".rbxm") {
                    continue;
                }
                let Ok(data) = archive.read(entry) else {
                    continue;
                };
                if sniff(&data) != Format::Model {
                    continue;
                }
                if let Ok(pack) = model::pack_from_model(&data, model_name(entry.name()))
                    && pack.patch_root
                    && pack.entries.iter().any(|entry| entry.source.is_some())
                {
                    packs.push(pack);
                }
            }
        }
        offset = start + 1;
    }

    packs
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// A typed failure while reading a client pack.
#[derive(Debug)]
pub enum Error {
    /// The leading bytes are not a supported container.
    UnsupportedFormat {
        /// The first bytes of the input, for the diagnostic message.
        magic: Vec<u8>,
    },
    /// A ZIP archive is malformed or uses an unsupported feature.
    Zip(ZipError),
    /// A binary model is malformed.
    Model(rbx_formats::binary::BinaryError),
    /// A script's `Source` is neither text nor the compiled-source format.
    UnsupportedSourceEncoding {
        /// Destination path of the script that carries the source.
        path: String,
    },
    /// The compiled-source signature is followed by a bytecode version this
    /// parser does not know how to delimit.
    UnsupportedBytecodeVersion {
        /// Destination path of the script that carries the source.
        path: String,
        /// Version byte observed at the start of the Luau container.
        version: u8,
    },
    /// The compiled-source signature is followed by a type-encoding version
    /// this parser does not understand.
    UnsupportedTypesVersion {
        /// Destination path of the script that carries the source.
        path: String,
        /// Type-encoding version observed in the Luau container.
        version: u8,
    },
    /// The compiled-source container does not parse.
    InvalidBytecode {
        /// Destination path of the script that carries the source.
        path: String,
        /// Why the container is rejected.
        reason: &'static str,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedFormat { magic } => write!(
                formatter,
                "unsupported client pack container (leading bytes {})",
                magic
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
            Self::Zip(error) => write!(formatter, "ZIP archive: {error}"),
            Self::Model(error) => write!(formatter, "binary model: {error}"),
            Self::UnsupportedSourceEncoding { path } => {
                write!(
                    formatter,
                    "script {path} has an unrecognized Source encoding"
                )
            }
            Self::UnsupportedBytecodeVersion { path, version } => write!(
                formatter,
                "script {path} uses unsupported bytecode version {version}"
            ),
            Self::UnsupportedTypesVersion { path, version } => write!(
                formatter,
                "script {path} uses unsupported type-encoding version {version}"
            ),
            Self::InvalidBytecode { path, reason } => {
                write!(
                    formatter,
                    "script {path} has invalid compiled source: {reason}"
                )
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Zip(error) => Some(error),
            Self::Model(error) => Some(error),
            _ => None,
        }
    }
}
