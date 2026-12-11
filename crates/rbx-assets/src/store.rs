//! The read-only local content directory and offline resolution.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::client_packages::ClientPackages;
use crate::error::{
    LoadError, LoadErrorKind, ManifestError, ManifestWarning, invalid_reference, missing, too_large,
};
use crate::hash::{MAX_ASSET_BYTES, sha256};
use crate::{AssetKind, ContentRef, ContentSource, Manifest, ManifestEntry, ThumbnailRef};

/// Where a resolved reference reads its bytes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedLocation {
    /// A manifest entry, verified against its size and digest.
    Manifest(ManifestEntry),
    /// A direct file reached through `rbxasset`, `rbxlocal`, `file` or the
    /// thumbnail fallback tree.
    File(PathBuf),
}

/// A reference resolved to a location for one expected kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedAsset {
    /// The expected decoded kind.
    pub kind: AssetKind,
    /// Where the bytes come from.
    pub location: ResolvedLocation,
    /// For thumbnails, the exact `(width, height)` the image must have.
    pub thumbnail_dimensions: Option<(u32, u32)>,
}

impl ResolvedAsset {
    /// The concrete file path used for extension hints.
    pub fn path(&self) -> Option<&Path> {
        match &self.location {
            ResolvedLocation::Manifest(_) => None,
            ResolvedLocation::File(path) => Some(path),
        }
    }
}

/// File bytes with their digest and the hint needed to decode them.
#[derive(Debug, Clone)]
pub struct AssetBytes {
    /// The exact file bytes.
    pub bytes: Vec<u8>,
    /// SHA-256 of `bytes`.
    pub digest: [u8; 32],
    /// The expected decoded kind.
    pub kind: AssetKind,
    /// The concrete file path, used for extension hints.
    pub path_hint: Option<PathBuf>,
}

/// A read-only content directory plus the project root used by `rbxlocal`.
#[derive(Debug, Clone)]
pub struct ContentStore {
    content_dir: Option<PathBuf>,
    project_root: PathBuf,
    manifest: Manifest,
    client_packages: Option<Arc<ClientPackages>>,
}

impl ContentStore {
    /// Opens a store with an explicit content directory and project root.
    pub fn new(
        content_dir: impl Into<PathBuf>,
        project_root: impl Into<PathBuf>,
    ) -> Result<Self, ManifestError> {
        Self::open(Some(content_dir.into()), project_root.into())
    }

    /// Opens a store with an optional content directory.
    ///
    /// A missing `manifest.json` is not an error. A malformed manifest is.
    pub fn open(
        content_dir: Option<PathBuf>,
        project_root: PathBuf,
    ) -> Result<Self, ManifestError> {
        let manifest = match &content_dir {
            Some(dir) => Manifest::load(&dir.join("manifest.json"))?,
            None => Manifest::empty(),
        };
        let store = Self {
            content_dir,
            project_root,
            manifest,
            client_packages: None,
        };
        store.validate_manifest_paths()?;
        Ok(store)
    }

    /// Opens a store with no content directory at all.
    pub fn without_content(project_root: impl Into<PathBuf>) -> Self {
        Self {
            content_dir: None,
            project_root: project_root.into(),
            manifest: Manifest::empty(),
            client_packages: None,
        }
    }

    /// Installs the official client package source used for `rbxasset://`
    /// cache misses.
    pub fn with_client_packages(mut self, packages: Arc<ClientPackages>) -> Self {
        self.client_packages = Some(packages);
        self
    }

    /// The installed official client package source, when any.
    pub fn client_packages(&self) -> Option<&Arc<ClientPackages>> {
        self.client_packages.as_ref()
    }

    /// The content directory, when one was supplied.
    pub fn content_dir(&self) -> Option<&Path> {
        self.content_dir.as_deref()
    }

    /// The project root used by `rbxlocal://` references.
    pub fn project_root(&self) -> &Path {
        &self.project_root
    }

    /// The loaded manifest.
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// Non-fatal manifest warnings.
    pub fn warnings(&self) -> &[ManifestWarning] {
        self.manifest.warnings()
    }

    fn validate_manifest_paths(&self) -> Result<(), ManifestError> {
        let Some(dir) = &self.content_dir else {
            return Ok(());
        };
        let Ok(base) = dir.canonicalize() else {
            return Ok(());
        };
        for entry in self.manifest.entries() {
            let target = dir.join(&entry.path);
            if let Ok(canonical) = target.canonicalize()
                && !canonical.starts_with(&base)
            {
                return Err(ManifestError::new(format!(
                    "entry {}: path escapes the content directory",
                    entry.canonical_key
                )));
            }
        }
        Ok(())
    }

    /// Resolves a canonical reference to a file or manifest entry.
    pub fn resolve(
        &self,
        reference: &ContentRef,
        kind: AssetKind,
    ) -> Result<ResolvedAsset, LoadError> {
        match reference.source() {
            ContentSource::Empty => Err(missing("empty content reference")),
            ContentSource::Invalid(reason) => Err(invalid_reference(format!(
                "invalid content reference ({})",
                reason.as_str()
            ))),
            ContentSource::UnsupportedScheme => Err(LoadError::new(
                LoadErrorKind::UnsupportedScheme,
                format!(
                    "unsupported scheme in {}",
                    reference.key().unwrap_or_default()
                ),
            )),
            ContentSource::AssetId(_) | ContentSource::RemoteUrl(_) => {
                self.resolve_manifest(reference.key().unwrap_or_default(), kind, None)
            }
            ContentSource::Thumbnail(thumbnail) => self.resolve_thumbnail(thumbnail, kind),
            ContentSource::AssetPath(path) => self.resolve_rbxasset(path, kind),
            ContentSource::LocalPath(path) => self.resolve_direct(&self.project_root, path, kind),
            ContentSource::FilePath(path) => {
                if path.as_os_str().is_empty() {
                    return Err(missing("empty file path"));
                }
                Ok(ResolvedAsset {
                    kind,
                    location: ResolvedLocation::File(path.clone()),
                    thumbnail_dimensions: None,
                })
            }
        }
    }

    /// Resolves `rbxasset://<path>` through the documented precedence:
    /// the user's `rbxasset/` overlay, the content directory itself, then the
    /// unpacked official client packages (which may fetch on demand).
    pub fn resolve_rbxasset(
        &self,
        path: &str,
        kind: AssetKind,
    ) -> Result<ResolvedAsset, LoadError> {
        if let Some(content_dir) = &self.content_dir {
            match self.resolve_direct(&content_dir.join("rbxasset"), path, kind) {
                Ok(resolved) => return Ok(resolved),
                Err(error) if error.kind() == LoadErrorKind::Missing => {}
                Err(error) => return Err(error),
            }
            match self.resolve_direct(content_dir, path, kind) {
                Ok(resolved) => return Ok(resolved),
                Err(error) if error.kind() == LoadErrorKind::Missing => {}
                Err(error) => return Err(error),
            }
        }
        if let Some(packages) = &self.client_packages {
            let candidate = packages
                .resolve(path)
                .map_err(|error| LoadError::new(error.load_kind(), error.to_string()))?;
            if let Some(candidate) = candidate {
                return Ok(ResolvedAsset {
                    kind,
                    location: ResolvedLocation::File(candidate),
                    thumbnail_dimensions: None,
                });
            }
        }
        Err(missing(format!("rbxasset://{path} was not found")))
    }

    fn resolve_manifest(
        &self,
        key: &str,
        kind: AssetKind,
        thumbnail_dimensions: Option<(u32, u32)>,
    ) -> Result<ResolvedAsset, LoadError> {
        let entry = self
            .manifest
            .get(key)
            .ok_or_else(|| missing(format!("no manifest entry for {key}")))?;
        if entry.kind != kind {
            return Err(LoadError::new(
                LoadErrorKind::KindMismatch,
                format!(
                    "manifest entry {key} is {}, not {}",
                    entry.kind.as_str(),
                    kind.as_str()
                ),
            ));
        }
        Ok(ResolvedAsset {
            kind,
            location: ResolvedLocation::Manifest(entry.clone()),
            thumbnail_dimensions,
        })
    }

    fn resolve_thumbnail(
        &self,
        thumbnail: &ThumbnailRef,
        kind: AssetKind,
    ) -> Result<ResolvedAsset, LoadError> {
        if kind != AssetKind::Image {
            return Err(LoadError::new(
                LoadErrorKind::KindMismatch,
                "thumbnails are always images",
            ));
        }
        let dimensions = Some((thumbnail.width, thumbnail.height));
        let key = thumbnail.canonical_key();
        if self.manifest.get(&key).is_some() {
            return self.resolve_manifest(&key, AssetKind::Image, dimensions);
        }
        let Some(content_dir) = &self.content_dir else {
            return Err(missing(format!("no content directory for {key}")));
        };
        let directory = content_dir
            .join("thumbnails")
            .join(thumbnail.thumbnail_type.as_str());
        let stem = thumbnail.file_stem();
        for extension in ["png", "jpg", "jpeg", "tga"] {
            let candidate = directory.join(format!("{stem}.{extension}"));
            if candidate.is_file() {
                return Ok(ResolvedAsset {
                    kind: AssetKind::Image,
                    location: ResolvedLocation::File(candidate),
                    thumbnail_dimensions: dimensions,
                });
            }
        }
        Err(missing(format!("no thumbnail file for {key}")))
    }

    fn resolve_direct(
        &self,
        root: &Path,
        relative: &str,
        kind: AssetKind,
    ) -> Result<ResolvedAsset, LoadError> {
        let candidate = root.join(relative);
        let metadata = match fs::metadata(&candidate) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(missing(format!("{} does not exist", candidate.display())));
            }
            Err(error) => {
                return Err(LoadError::new(
                    LoadErrorKind::Io,
                    format!("{}: {error}", candidate.display()),
                ));
            }
        };
        if !metadata.is_file() {
            return Err(missing(format!(
                "{} is not a regular file",
                candidate.display()
            )));
        }
        let (Ok(root_canonical), Ok(target_canonical)) =
            (root.canonicalize(), candidate.canonicalize())
        else {
            return Err(missing(format!(
                "{} cannot be resolved",
                candidate.display()
            )));
        };
        if !target_canonical.starts_with(&root_canonical) {
            return Err(invalid_reference(format!(
                "{} escapes {} after resolving symlinks",
                candidate.display(),
                root.display()
            )));
        }
        Ok(ResolvedAsset {
            kind,
            location: ResolvedLocation::File(target_canonical),
            thumbnail_dimensions: None,
        })
    }

    /// Reads the raw bytes of a normalized `rbxasset://` path.
    ///
    /// The path follows the same precedence as reference resolution: the
    /// user's overlay, the content directory itself, then the official client
    /// packages. No decoded kind is assumed, which is what font files need.
    pub fn read_asset_path(&self, path: &str) -> Result<AssetBytes, LoadError> {
        let resolved = self.resolve_rbxasset(path, AssetKind::Image)?;
        self.read(&resolved)
    }

    /// Reads and verifies the bytes for a resolved asset.
    pub fn read(&self, resolved: &ResolvedAsset) -> Result<AssetBytes, LoadError> {
        match &resolved.location {
            ResolvedLocation::Manifest(entry) => self.read_manifest(entry, resolved.kind),
            ResolvedLocation::File(path) => {
                let (bytes, digest) = read_verified(path, None)?;
                Ok(AssetBytes {
                    bytes,
                    digest,
                    kind: resolved.kind,
                    path_hint: Some(path.clone()),
                })
            }
        }
    }

    fn read_manifest(
        &self,
        entry: &ManifestEntry,
        kind: AssetKind,
    ) -> Result<AssetBytes, LoadError> {
        let Some(content_dir) = &self.content_dir else {
            return Err(missing("no content directory"));
        };
        let path = content_dir.join(&entry.path);
        if let (Ok(base), Ok(target)) = (content_dir.canonicalize(), path.canonicalize())
            && !target.starts_with(&base)
        {
            return Err(invalid_reference(format!(
                "manifest path {} escapes the content directory",
                entry.path
            )));
        }
        let (bytes, digest) = read_verified(&path, entry.size)?;
        if digest != entry.sha256 {
            return Err(LoadError::new(
                LoadErrorKind::HashMismatch,
                format!("digest mismatch for {}", entry.path),
            ));
        }
        Ok(AssetBytes {
            bytes,
            digest,
            kind,
            path_hint: Some(path),
        })
    }
}

fn read_verified(
    path: &Path,
    expected_size: Option<u64>,
) -> Result<(Vec<u8>, [u8; 32]), LoadError> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(missing(format!("{} does not exist", path.display())));
        }
        Err(error) => {
            return Err(LoadError::new(
                LoadErrorKind::Io,
                format!("{}: {error}", path.display()),
            ));
        }
    };
    if !metadata.is_file() {
        return Err(missing(format!("{} is not a regular file", path.display())));
    }
    if let Some(expected) = expected_size
        && metadata.len() != expected
    {
        return Err(LoadError::new(
            LoadErrorKind::SizeMismatch,
            format!(
                "{} is {} bytes, expected {expected}",
                path.display(),
                metadata.len()
            ),
        ));
    }
    if metadata.len() > MAX_ASSET_BYTES {
        return Err(too_large(format!(
            "{} is larger than 512 MiB",
            path.display()
        )));
    }
    let bytes = fs::read(path).map_err(|error| {
        LoadError::new(
            LoadErrorKind::Io,
            format!("could not read {}: {error}", path.display()),
        )
    })?;
    if let Some(expected) = expected_size
        && bytes.len() as u64 != expected
    {
        return Err(LoadError::new(
            LoadErrorKind::SizeMismatch,
            format!(
                "{} is {} bytes, expected {expected}",
                path.display(),
                bytes.len()
            ),
        ));
    }
    if bytes.len() as u64 > MAX_ASSET_BYTES {
        return Err(too_large(format!(
            "{} is larger than 512 MiB",
            path.display()
        )));
    }
    let digest = sha256(&bytes);
    Ok((bytes, digest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::sha256;
    use crate::test_support::TempDir;

    fn store_for(directory: &TempDir) -> ContentStore {
        ContentStore::new(
            directory.path().join("content"),
            directory.path().join("project"),
        )
        .unwrap()
    }

    #[test]
    fn missing_manifest_is_empty_and_direct_schemes_work() {
        let directory = TempDir::new("store-direct");
        directory.write("content/rbxasset/a.png", b"png");
        directory.write("project/models/crate.glb", b"glb");
        let store = store_for(&directory);
        assert!(store.manifest().is_empty());
        assert!(store.warnings().is_empty());

        let asset = ContentRef::parse("rbxasset://a.png");
        let resolved = store.resolve(&asset, AssetKind::Image).unwrap();
        let bytes = store.read(&resolved).unwrap();
        assert_eq!(bytes.bytes, b"png");
        assert_eq!(bytes.digest, sha256(b"png"));

        let local = ContentRef::parse("rbxlocal://models/crate.glb");
        let resolved = store.resolve(&local, AssetKind::Mesh).unwrap();
        assert_eq!(store.read(&resolved).unwrap().bytes, b"glb");
    }

    #[test]
    fn direct_paths_cannot_escape_or_use_symlinks() {
        let directory = TempDir::new("store-escape");
        directory.write("content/secret.txt", b"secret");
        let store = store_for(&directory);
        let escape = ContentRef::parse("rbxlocal://../../etc/passwd");
        assert_eq!(
            store.resolve(&escape, AssetKind::Image).unwrap_err().kind(),
            LoadErrorKind::InvalidReference
        );
        let missing = ContentRef::parse("rbxasset://nope.png");
        assert_eq!(
            store
                .resolve(&missing, AssetKind::Image)
                .unwrap_err()
                .kind(),
            LoadErrorKind::Missing
        );
    }

    #[test]
    fn manifest_paths_are_resolved_and_hashed() {
        let directory = TempDir::new("store-manifest");
        let payload = b"hello";
        directory.write("content/files/a.bin", payload);
        let digest = sha256(payload);
        let digest_hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        let manifest = format!(
            "{{\"version\":1,\"entries\":[{{\"id\":\"rbxassetid://100\",\"kind\":\"image\",\"path\":\"files/a.bin\",\"sha256\":\"{digest_hex}\",\"size\":5}}]}}"
        );
        directory.write_str("content/manifest.json", &manifest);
        let store = store_for(&directory);
        assert_eq!(store.manifest().len(), 1);
        let reference = ContentRef::parse("rbxassetid://100");
        let resolved = store.resolve(&reference, AssetKind::Image).unwrap();
        let bytes = store.read(&resolved).unwrap();
        assert_eq!(bytes.bytes, payload);

        let wrong_kind = store.resolve(&reference, AssetKind::Mesh).unwrap_err();
        assert_eq!(wrong_kind.kind(), LoadErrorKind::KindMismatch);
    }

    #[test]
    fn manifest_size_and_digest_failures_are_distinct() {
        let directory = TempDir::new("store-hash");
        directory.write("content/files/a.bin", b"hello");
        let digest = sha256(b"hello");
        let digest_hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        let manifest = format!(
            "{{\"version\":1,\"entries\":[{{\"id\":\"rbxassetid://100\",\"kind\":\"image\",\"path\":\"files/a.bin\",\"sha256\":\"{digest_hex}\",\"size\":6}}]}}"
        );
        directory.write_str("content/manifest.json", &manifest);
        let store = store_for(&directory);
        let reference = ContentRef::parse("rbxassetid://100");
        let resolved = store.resolve(&reference, AssetKind::Image).unwrap();
        assert_eq!(
            store.read(&resolved).unwrap_err().kind(),
            LoadErrorKind::SizeMismatch
        );

        let manifest = manifest.replace("\"size\":6", "\"size\":5");
        directory.write_str("content/manifest.json", &manifest);
        directory.write("content/files/a.bin", b"hellp");
        let store = store_for(&directory);
        let resolved = store.resolve(&reference, AssetKind::Image).unwrap();
        assert_eq!(
            store.read(&resolved).unwrap_err().kind(),
            LoadErrorKind::HashMismatch
        );
    }

    #[test]
    fn manifest_path_escape_is_fatal() {
        let directory = TempDir::new("store-fatal");
        let manifest = "{\"version\":1,\"entries\":[{\"id\":\"rbxassetid://1\",\"kind\":\"image\",\"path\":\"../outside.png\",\"sha256\":\"6b86b273ff34fce19d6b804eff5a3f5747ada4eaa22f1d49c01e52ddb7875b4b\"}]}";
        directory.write_str("content/manifest.json", manifest);
        assert!(
            ContentStore::new(
                directory.path().join("content"),
                directory.path().join("project")
            )
            .is_err()
        );
    }

    #[test]
    fn thumbnail_fallback_tries_extensions_in_order() {
        let directory = TempDir::new("store-thumb");
        directory.write("content/thumbnails/Asset/7_150x150.png", b"png");
        directory.write("content/thumbnails/Asset/7_150x150.jpg", b"jpg");
        let store = store_for(&directory);
        let reference = ContentRef::parse("rbxthumb://type=Asset&id=7&w=150&h=150");
        let resolved = store.resolve(&reference, AssetKind::Image).unwrap();
        assert_eq!(resolved.thumbnail_dimensions, Some((150, 150)));
        assert_eq!(store.read(&resolved).unwrap().bytes, b"png");
        let mesh = store.resolve(&reference, AssetKind::Mesh).unwrap_err();
        assert_eq!(mesh.kind(), LoadErrorKind::KindMismatch);
    }

    #[test]
    fn file_scheme_reads_any_absolute_file() {
        let directory = TempDir::new("store-file");
        let path = directory.write("outside/a.tga", b"tga");
        let store = store_for(&directory);
        let reference = ContentRef::parse(&format!("file://{}", path.display()));
        let resolved = store.resolve(&reference, AssetKind::Image).unwrap();
        assert_eq!(store.read(&resolved).unwrap().bytes, b"tga");
    }

    #[cfg(unix)]
    #[test]
    fn direct_symlink_escape_is_rejected() {
        let directory = TempDir::new("store-symlink");
        directory.write("outside/secret.png", b"secret");
        std::fs::create_dir_all(directory.path().join("content/rbxasset")).unwrap();
        std::os::unix::fs::symlink(
            directory.path().join("outside/secret.png"),
            directory.path().join("content/rbxasset/link.png"),
        )
        .unwrap();
        let store = store_for(&directory);
        let reference = ContentRef::parse("rbxasset://link.png");
        let error = store.resolve(&reference, AssetKind::Image).unwrap_err();
        assert_eq!(error.kind(), LoadErrorKind::InvalidReference);
    }

    #[cfg(unix)]
    #[test]
    fn manifest_symlink_escape_is_fatal() {
        let directory = TempDir::new("store-manifest-symlink");
        let outside = directory.write("outside/secret.png", b"secret");
        std::fs::create_dir_all(directory.path().join("content")).unwrap();
        std::os::unix::fs::symlink(&outside, directory.path().join("content/link.png")).unwrap();
        let digest = sha256(b"secret");
        let digest_hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        let manifest = format!(
            "{{\"version\":1,\"entries\":[{{\"id\":\"rbxassetid://1\",\"kind\":\"image\",\"path\":\"link.png\",\"sha256\":\"{digest_hex}\"}}]}}"
        );
        directory.write_str("content/manifest.json", &manifest);
        assert!(
            ContentStore::new(
                directory.path().join("content"),
                directory.path().join("project")
            )
            .is_err()
        );
    }

    #[test]
    fn remote_urls_never_fetch() {
        let directory = TempDir::new("store-remote");
        let store = store_for(&directory);
        let remote = ContentRef::parse("https://example.invalid/a.png");
        let error = store.resolve(&remote, AssetKind::Image).unwrap_err();
        assert_eq!(error.kind(), LoadErrorKind::Missing);
    }
}
