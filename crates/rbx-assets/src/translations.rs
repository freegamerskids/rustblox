//! The core localization CSVs from `extracontent-translations.zip`.
//!
//! The package unpacks into `ExtraContent/translations` and carries
//! `CoreScriptLocalization.csv` and `CoreScriptLocalizationTrimmed.csv`.
//! Resolution goes through [`ClientPackages`], so a local content directory,
//! an unpacked cache, a cached archive (including the Studio package cache)
//! and an on-demand verified fetch all work without a second path.
//!
//! The CSV parsing itself lives in `rbx-services::localization`; this module
//! owns the package bytes.

use std::fs;
use std::path::PathBuf;

use crate::client_packages::{ClientPackageError, ClientPackages};

/// Directory, below the `ExtraContent` root, that holds the CSVs.
pub const CORE_TRANSLATION_DIRECTORY: &str = "translations";

/// The full core localization table.
pub const CORE_TRANSLATION_CSV: &str = "translations/CoreScriptLocalization.csv";

/// The trimmed core localization table.
pub const CORE_TRANSLATION_TRIMMED_CSV: &str = "translations/CoreScriptLocalizationTrimmed.csv";

/// The two CSV files of the translations package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreTranslationCsvs {
    /// `CoreScriptLocalization.csv` text, UTF-8 with its byte-order mark.
    pub full: String,
    /// `CoreScriptLocalizationTrimmed.csv` text, or empty when absent.
    pub trimmed: String,
    /// The resolved file paths, for diagnostics.
    pub full_path: PathBuf,
}

/// Reads the core translation CSVs through the client package source.
///
/// `Ok(None)` means the package is not available (no cache and fetching off);
/// a broken CSV read is an error.
pub fn load_core_translation_csvs(
    packages: &ClientPackages,
) -> Result<Option<CoreTranslationCsvs>, ClientPackageError> {
    let Some(full_path) = packages.resolve(CORE_TRANSLATION_CSV)? else {
        return Ok(None);
    };
    let full = fs::read_to_string(&full_path).map_err(|error| ClientPackageError::Io {
        path: full_path.clone(),
        reason: error.to_string(),
    })?;
    let trimmed = match packages.resolve(CORE_TRANSLATION_TRIMMED_CSV)? {
        Some(path) => fs::read_to_string(&path).map_err(|error| ClientPackageError::Io {
            path,
            reason: error.to_string(),
        })?,
        None => String::new(),
    };
    Ok(Some(CoreTranslationCsvs {
        full,
        trimmed,
        full_path,
    }))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::io::{Cursor, Write};
    use std::sync::Mutex;

    use super::*;
    use crate::client_packages::{
        ClientVersion, PackageRequest, PackageResponse, PackageTransport, candidate_packages,
        client_package,
    };
    use crate::test_support::TempDir;

    fn zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            for (name, bytes) in entries {
                writer
                    .start_file(
                        *name,
                        zip::write::SimpleFileOptions::default()
                            .compression_method(zip::CompressionMethod::Stored),
                    )
                    .expect("zip entry");
                writer.write_all(bytes).expect("zip write");
            }
            writer.finish().expect("zip finish");
        }
        cursor.into_inner()
    }

    fn manifest_for(name: &str, bytes: &[u8], unpacked: u64) -> String {
        format!(
            "v0\r\n{name}\r\n{}\r\n{}\r\n{}\r\n",
            md5_hex(bytes),
            bytes.len(),
            unpacked
        )
    }

    fn md5_hex(bytes: &[u8]) -> String {
        let digest = md5::compute(bytes).0;
        let mut text = String::new();
        for byte in digest {
            text.push_str(&format!("{byte:02x}"));
        }
        text
    }

    #[derive(Default)]
    struct FakeTransport {
        responses: Mutex<HashMap<String, PackageResponse>>,
    }

    impl PackageTransport for FakeTransport {
        fn fetch(
            &self,
            request: PackageRequest<'_>,
        ) -> Result<PackageResponse, ClientPackageError> {
            self.responses
                .lock()
                .expect("responses")
                .get(request.url)
                .cloned()
                .ok_or_else(|| ClientPackageError::Transport("no fake response".to_owned()))
        }
    }

    #[test]
    fn translations_select_the_translations_package() {
        let candidates = candidate_packages(CORE_TRANSLATION_CSV);
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].name, "extracontent-translations.zip");
        assert_eq!(
            client_package("extracontent-translations.zip")
                .expect("known package")
                .directory,
            "ExtraContent/translations"
        );
    }

    #[test]
    #[ignore = "needs Roblox CoreScripts in rbx-corescripts-cache"]
    fn reads_the_pinned_translations_package_from_the_cache() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../rbx-corescripts-cache")
            .join(crate::PINNED_CLIENT_VERSION);
        if !root.is_dir() {
            return;
        }
        let packages = ClientPackages::offline_at(root, ClientVersion::pinned());
        let loaded = load_core_translation_csvs(&packages)
            .expect("load")
            .expect("translations package in the cache");
        assert!(
            loaded.full.len() > 100_000,
            "the full CSV should have the core table, got {} bytes",
            loaded.full.len()
        );
        assert!(loaded.full.contains("CoreScripts.Ads.Label.Teleporting"));
        assert!(loaded.trimmed.contains("Key,"));
    }

    #[test]
    fn fetches_and_reads_both_csvs() {
        let full = b"Key,Source,en-us\nCoreScripts.A,A,A\n";
        let trimmed = b"Key,Source,en-us\nCoreScripts.B,B,B\n";
        let package = zip_bytes(&[
            ("\\", b""),
            ("CoreScriptLocalization.csv", full),
            ("CoreScriptLocalizationTrimmed.csv", trimmed),
        ]);
        let unpacked = (full.len() + trimmed.len()) as u64;
        let version = ClientVersion::pinned();
        let transport = FakeTransport::default();
        transport.responses.lock().expect("responses").extend([
            (
                version.manifest_url(),
                PackageResponse {
                    status: 200,
                    bytes: manifest_for("extracontent-translations.zip", &package, unpacked)
                        .into_bytes(),
                },
            ),
            (
                version.package_url("extracontent-translations.zip"),
                PackageResponse {
                    status: 200,
                    bytes: package,
                },
            ),
        ]);
        let directory = TempDir::new("translations-load");
        let packages = ClientPackages::online(directory.path(), version, Box::new(transport));
        let loaded = load_core_translation_csvs(&packages)
            .expect("load")
            .expect("package available");
        assert_eq!(loaded.full, String::from_utf8_lossy(full));
        assert_eq!(loaded.trimmed, String::from_utf8_lossy(trimmed));
        assert!(
            loaded
                .full_path
                .ends_with("ExtraContent/translations/CoreScriptLocalization.csv")
        );
    }
}
