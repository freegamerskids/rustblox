//! Generates the committed `rbx-reflection` database from a pinned API dump.
//!
//! The raw dump is downloaded by hand into `target/reflection-dump/` (ignored
//! by Git) and is never committed. This tool verifies the dump's SHA-256,
//! converts the functional facts into the project's own schema, and writes the
//! compact Postcard database used by `rbx-reflection`.

mod build;
mod dump;

use std::fmt;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// Tracker commit the database is pinned to.
pub const PINNED_COMMIT: &str = "4b5c98b994505976bace94f57b458306d223e7f2";
/// Client version that commit corresponds to.
pub const PINNED_VERSION: &str = "0.750.0.7502041";
/// SHA-256 of the `Full-API-Dump.json` at that commit.
pub const PINNED_SHA256: &str = "4ba1d54b7202feecee68ccdaefea31ee2bb3bc7a24b02f94b7e6e6b937a6f2d1";

/// A generation failure.
#[derive(Debug)]
pub enum GenError {
    /// A file could not be read or written.
    Io {
        /// Path that failed.
        path: PathBuf,
        /// Underlying error.
        source: std::io::Error,
    },
    /// The dump is not valid JSON or does not match the expected schema.
    Json(serde_json::Error),
    /// The curated defaults file is not valid JSON or does not match its schema.
    CuratedJson(serde_json::Error),
    /// The converted database failed validation.
    Database(rbx_reflection::DatabaseError),
    /// The dump is structurally inconsistent for this generator.
    Invalid(String),
    /// The input file does not match the pinned dump.
    ChecksumMismatch {
        /// Pinned digest.
        expected: &'static str,
        /// Digest of the supplied file.
        actual: String,
    },
}

impl fmt::Display for GenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
            Self::Json(error) => write!(f, "could not parse API dump: {error}"),
            Self::CuratedJson(error) => write!(f, "could not parse curated defaults: {error}"),
            Self::Database(error) => write!(f, "invalid database: {error}"),
            Self::Invalid(message) => f.write_str(message),
            Self::ChecksumMismatch { expected, actual } => write!(
                f,
                "input dump has SHA-256 {actual}, expected the pinned {expected}; download the pinned revision instead"
            ),
        }
    }
}

impl std::error::Error for GenError {}

impl From<serde_json::Error> for GenError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

impl From<rbx_reflection::DatabaseError> for GenError {
    fn from(error: rbx_reflection::DatabaseError) -> Self {
        Self::Database(error)
    }
}

fn main() {
    if let Err(error) = run() {
        eprintln!("rbx-reflection-gen: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), GenError> {
    let Some(args) = parse_args()? else {
        return Ok(());
    };
    let bytes = read_file(&args.input)?;
    let digest = sha256_hex(&bytes);
    if digest != PINNED_SHA256 {
        return Err(GenError::ChecksumMismatch {
            expected: PINNED_SHA256,
            actual: digest,
        });
    }
    let dump: dump::Dump = serde_json::from_slice(&bytes)?;
    let curated_bytes = read_file(&args.defaults)?;
    let curated: build::CuratedDefaults =
        serde_json::from_slice(&curated_bytes).map_err(GenError::CuratedJson)?;
    let built = build::build(
        &dump,
        &curated,
        rbx_reflection::Provenance::new(PINNED_COMMIT, PINNED_VERSION),
    )?;
    let encoded = built.database.encode()?;
    write_file(&args.output, &encoded)?;

    let stats = &built.stats;
    eprintln!(
        "wrote {} ({} bytes): {} classes, {} enums, {} properties, {} functions, {} events, {} callbacks, {} serialized forms, {} defaults ({} curated, {} skipped), {} unpaired aliases",
        args.output.display(),
        encoded.len(),
        stats.classes,
        stats.enums,
        stats.properties,
        stats.functions,
        stats.events,
        stats.callbacks,
        stats.serialized_forms,
        stats.defaults,
        stats.curated_defaults,
        stats.skipped_defaults,
        stats.unpaired_aliases,
    );
    Ok(())
}

struct Args {
    input: PathBuf,
    output: PathBuf,
    defaults: PathBuf,
}

fn parse_args() -> Result<Option<Args>, GenError> {
    let mut input = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("target/reflection-dump/Full-API-Dump.json");
    let mut output =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../rbx-reflection/data/reflection.bin");
    let mut defaults =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../rbx-reflection/data/default_overrides.json");
    let mut arguments = std::env::args_os().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.to_str() {
            Some("--input") => {
                let Some(value) = arguments.next() else {
                    return Err(GenError::Invalid(
                        "--input needs a path argument".to_owned(),
                    ));
                };
                input = PathBuf::from(value);
            }
            Some("--output") => {
                let Some(value) = arguments.next() else {
                    return Err(GenError::Invalid(
                        "--output needs a path argument".to_owned(),
                    ));
                };
                output = PathBuf::from(value);
            }
            Some("--defaults") => {
                let Some(value) = arguments.next() else {
                    return Err(GenError::Invalid(
                        "--defaults needs a path argument".to_owned(),
                    ));
                };
                defaults = PathBuf::from(value);
            }
            Some("--help" | "-h") => {
                println!(
                    "usage: rbx-reflection-gen [--input PATH] [--output PATH] [--defaults PATH]\n\
                     \n\
                     Reads the pinned Full-API-Dump.json (SHA-256 {PINNED_SHA256}) and the\n\
                     committed curated defaults, then writes the committed reflection\n\
                     database. The raw dump is never committed."
                );
                return Ok(None);
            }
            Some(other) => {
                return Err(GenError::Invalid(format!(
                    "unknown argument {other:?}; try --help"
                )));
            }
            None => {
                return Err(GenError::Invalid(
                    "arguments must be valid UTF-8".to_owned(),
                ));
            }
        }
    }
    Ok(Some(Args {
        input,
        output,
        defaults,
    }))
}

fn read_file(path: &Path) -> Result<Vec<u8>, GenError> {
    std::fs::read(path).map_err(|source| GenError::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<(), GenError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|source| GenError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    std::fs::write(path, bytes).map_err(|source| GenError::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut output = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        let _ = write!(output, "{byte:02x}");
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
    {
      "Version": 1,
      "Classes": [
        {
          "Name": "Object",
          "Superclass": "<<<ROOT>>>",
          "Members": [
            {
              "MemberType": "Property",
              "Name": "Name",
              "Category": "Data",
              "Default": "",
              "Security": {"Read": "None", "Write": "None"},
              "Serialization": {"CanLoad": true, "CanSave": true},
              "ValueType": {"Category": "Primitive", "Name": "string"}
            }
          ]
        },
        {
          "Name": "Instance",
          "Superclass": "Object",
          "Tags": ["NotCreatable"],
          "Members": []
        },
        {
          "Name": "BasePart",
          "Superclass": "Instance",
          "Tags": ["NotCreatable", "NotBrowsable"],
          "Members": [
            {
              "MemberType": "Property",
              "Name": "Anchored",
              "Category": "Part",
              "Security": {"Read": "None", "Write": "None"},
              "Serialization": {"CanLoad": true, "CanSave": true},
              "ValueType": {"Category": "Primitive", "Name": "bool"}
            },
            {
              "MemberType": "Property",
              "Name": "Size",
              "Category": "Transform",
              "Security": {"Read": "None", "Write": "None"},
              "Serialization": {"CanLoad": true, "CanSave": false},
              "Tags": ["NotReplicated"],
              "ValueType": {"Category": "DataType", "Name": "Vector3"}
            },
            {
              "MemberType": "Property",
              "Name": "size",
              "Category": "Transform",
              "Security": {"Read": "None", "Write": "None"},
              "Serialization": {"CanLoad": true, "CanSave": true},
              "Tags": ["Hidden", "NotScriptable"],
              "ValueType": {"Category": "DataType", "Name": "Vector3"}
            }
          ]
        },
        {
          "Name": "Part",
          "Superclass": "BasePart",
          "Members": [
            {
              "MemberType": "Property",
              "Name": "Shape",
              "Category": "Part",
              "Default": "Block",
              "Security": {"Read": "None", "Write": "None"},
              "Serialization": {"CanLoad": true, "CanSave": false},
              "Tags": ["NotReplicated"],
              "ValueType": {"Category": "Enum", "Name": "PartType"}
            },
            {
              "MemberType": "Function",
              "Name": "FindFirstChild",
              "Parameters": [
                {
                  "Name": "name",
                  "Type": {"Category": "Primitive", "Name": "string"}
                },
                {
                  "Name": "recursive",
                  "Default": "false",
                  "Type": {"Category": "Primitive", "Name": "bool"}
                }
              ],
              "ReturnType": {"Category": "Class", "Name": "Instance"},
              "Security": "None"
            }
          ]
        }
      ],
      "Enums": [
        {
          "Name": "PartType",
          "Items": [
            {"Name": "Ball", "Value": 0},
            {"Name": "Block", "Value": 1}
          ]
        }
      ]
    }
    "#;

    fn sample_dump() -> dump::Dump {
        serde_json::from_str(SAMPLE).expect("sample dump must parse")
    }

    fn empty_curated() -> build::CuratedDefaults {
        build::CuratedDefaults {
            version: 1,
            entries: Vec::new(),
        }
    }

    fn curated_sample() -> build::CuratedDefaults {
        build::CuratedDefaults {
            version: 1,
            entries: vec![
                build::CuratedEntry {
                    class: "Part".to_owned(),
                    property: "Shape".to_owned(),
                    value: rbx_reflection::DefaultValue::Enum {
                        enumeration: "PartType".to_owned(),
                        item: "Ball".to_owned(),
                        value: 0,
                    },
                    source: rbx_reflection::DefaultSource::Fixture {
                        path: "models/default-inserted-part/xml.rbxmx".to_owned(),
                        revision: "91182f4016e67a8d162fc41176a9ae3275463fd1".to_owned(),
                    },
                },
                build::CuratedEntry {
                    class: "Part".to_owned(),
                    property: "Anchored".to_owned(),
                    value: rbx_reflection::DefaultValue::Bool(true),
                    source: rbx_reflection::DefaultSource::CreatorDocs {
                        page: "BasePart#Anchored".to_owned(),
                        revision: "8e4567e7c7d1905eb160a7b44ccfbe2fc87526fa".to_owned(),
                    },
                },
            ],
        }
    }

    fn build_sample() -> build::Built {
        build::build(
            &sample_dump(),
            &empty_curated(),
            rbx_reflection::Provenance::new(PINNED_COMMIT, PINNED_VERSION),
        )
        .expect("sample database must build")
    }

    #[test]
    fn builds_and_encodes_a_database() {
        let built = build_sample();
        let database = &built.database;
        assert!(database.is_a("Part", "BasePart"));
        assert_eq!(
            database
                .property("Part", "Anchored")
                .and_then(|property| match &property.value_type {
                    rbx_reflection::PropertyValueType::Variant(ty) => Some(*ty),
                    rbx_reflection::PropertyValueType::Unsupported(_) => None,
                }),
            Some(rbx_variant::VariantType::Bool)
        );
        assert_eq!(
            database
                .enum_item("PartType", "Block")
                .map(|item| item.value),
            Some(1)
        );
        let form = database
            .serialized_form("BasePart", "size")
            .expect("size pair must be generated");
        assert_eq!(form.target, "Size");
        assert_eq!(
            database.default_value("Part", "Shape"),
            Some(rbx_variant::Variant::Enum(rbx_variant::EnumValue(1)))
        );
        let encoded = database.encode().expect("database must encode");
        let decoded =
            rbx_reflection::ReflectionDatabase::decode(&encoded).expect("database must decode");
        assert_eq!(decoded.classes().len(), 4);
    }

    #[test]
    fn output_is_independent_of_input_order() {
        let first = build_sample()
            .database
            .encode()
            .expect("database must encode");
        let mut dump = sample_dump();
        dump.classes.reverse();
        dump.enums.reverse();
        for class in &mut dump.classes {
            class.members.reverse();
        }
        for enumeration in &mut dump.enums {
            enumeration.items.reverse();
        }
        let second = build::build(
            &dump,
            &empty_curated(),
            rbx_reflection::Provenance::new(PINNED_COMMIT, PINNED_VERSION),
        )
        .expect("sample database must build")
        .database
        .encode()
        .expect("database must encode");
        assert_eq!(first, second);
    }

    #[test]
    fn curated_defaults_override_and_cite_sources() {
        let built = build::build(
            &sample_dump(),
            &curated_sample(),
            rbx_reflection::Provenance::new(PINNED_COMMIT, PINNED_VERSION),
        )
        .expect("sample database with curated defaults must build");
        let database = &built.database;
        assert_eq!(
            database.default_value("Part", "Shape"),
            Some(rbx_variant::Variant::Enum(rbx_variant::EnumValue(0)))
        );
        assert_eq!(
            database.default_source("Part", "Shape"),
            Some(&rbx_reflection::DefaultSource::Fixture {
                path: "models/default-inserted-part/xml.rbxmx".to_owned(),
                revision: "91182f4016e67a8d162fc41176a9ae3275463fd1".to_owned(),
            })
        );
        assert_eq!(
            database.default_value("Part", "Anchored"),
            Some(rbx_variant::Variant::Bool(true))
        );
        assert!(matches!(
            database.default_source("Part", "Anchored"),
            Some(rbx_reflection::DefaultSource::CreatorDocs { page, .. })
                if page == "BasePart#Anchored"
        ));
        assert_eq!(built.stats.curated_defaults, 2);
    }

    #[test]
    fn curated_defaults_must_resolve_and_be_unique() {
        let mut duplicate = curated_sample();
        duplicate.entries.push(build::CuratedEntry {
            class: "Part".to_owned(),
            property: "Shape".to_owned(),
            value: rbx_reflection::DefaultValue::Bool(false),
            source: rbx_reflection::DefaultSource::Fixture {
                path: "models/x".to_owned(),
                revision: "abc".to_owned(),
            },
        });
        assert!(
            build::build(
                &sample_dump(),
                &duplicate,
                rbx_reflection::Provenance::new(PINNED_COMMIT, PINNED_VERSION),
            )
            .is_err()
        );

        let missing = build::CuratedDefaults {
            version: 1,
            entries: vec![build::CuratedEntry {
                class: "NoSuchClass".to_owned(),
                property: "X".to_owned(),
                value: rbx_reflection::DefaultValue::Bool(true),
                source: rbx_reflection::DefaultSource::Fixture {
                    path: "models/x".to_owned(),
                    revision: "abc".to_owned(),
                },
            }],
        };
        assert!(
            build::build(
                &sample_dump(),
                &missing,
                rbx_reflection::Provenance::new(PINNED_COMMIT, PINNED_VERSION),
            )
            .is_err()
        );
    }

    #[test]
    fn curated_output_is_independent_of_entry_order() {
        let first = build::build(
            &sample_dump(),
            &curated_sample(),
            rbx_reflection::Provenance::new(PINNED_COMMIT, PINNED_VERSION),
        )
        .expect("sample database must build")
        .database
        .encode()
        .expect("database must encode");
        let mut curated = curated_sample();
        curated.entries.reverse();
        let second = build::build(
            &sample_dump(),
            &curated,
            rbx_reflection::Provenance::new(PINNED_COMMIT, PINNED_VERSION),
        )
        .expect("sample database must build")
        .database
        .encode()
        .expect("database must encode");
        assert_eq!(first, second);
    }
}
