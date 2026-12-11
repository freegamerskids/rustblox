//! The on-disk cache for fetched remote bytes.
//!
//! The layout is `<root>/v1/<decimal asset id>/body.bin` plus `meta.json`.
//! Body and metadata are written through a temporary file in the same
//! directory, synchronised and renamed. A read verifies the recorded size and
//! SHA-256; any error is treated as a cache miss so a damaged cache never
//! fails a load by itself.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::hash::{MAX_ASSET_BYTES, parse_digest, sha256};

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// A cache directory that could not be opened or written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheError {
    path: PathBuf,
    message: String,
}

impl CacheError {
    /// Builds a cache error for `path`.
    pub fn new(path: impl Into<PathBuf>, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            message: message.into(),
        }
    }

    /// The path involved.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The human-readable reason.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl std::fmt::Display for CacheError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.path.display(), self.message)
    }
}

impl std::error::Error for CacheError {}

/// A verified cache entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedAsset {
    /// The decompressed payload bytes.
    pub bytes: Vec<u8>,
    /// SHA-256 of `bytes`.
    pub digest: [u8; 32],
    /// The response content type recorded at fetch time.
    pub content_type: Option<String>,
    /// The wire content encoding recorded at fetch time.
    ///
    /// The body itself is always stored decompressed; this records how the
    /// server sent it.
    pub content_encoding: Option<String>,
    /// The response ETag recorded at fetch time.
    pub etag: Option<String>,
    /// Unix seconds of the last successful fetch or revalidation.
    pub fetched_at: u64,
}

/// The values written for one cache entry.
#[derive(Debug, Clone, Copy)]
pub struct CacheWrite<'a> {
    /// The decompressed payload bytes.
    pub bytes: &'a [u8],
    /// The response content type.
    pub content_type: Option<&'a str>,
    /// The wire content encoding.
    pub content_encoding: Option<&'a str>,
    /// The response ETag.
    pub etag: Option<&'a str>,
    /// Unix seconds of the fetch or revalidation.
    pub fetched_at: u64,
}

impl CachedAsset {
    /// The body length.
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Whether the body is empty.
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// Whether the entry is fresh at `now` for `ttl`.
    pub fn is_fresh(&self, now: u64, ttl: Duration) -> bool {
        let ttl = ttl.as_secs();
        ttl > 0 && now < self.fetched_at.saturating_add(ttl)
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Metadata {
    version: u32,
    sha256: String,
    size: u64,
    #[serde(default)]
    content_type: Option<String>,
    #[serde(default)]
    content_encoding: Option<String>,
    #[serde(default)]
    etag: Option<String>,
    fetched_at: u64,
}

/// A directory of fetched asset bodies and their metadata.
#[derive(Debug, Clone)]
pub struct DiskCache {
    root: PathBuf,
}

impl DiskCache {
    /// Opens a cache rooted at `root`.
    ///
    /// With `create`, the directory is created when absent and an unusable
    /// path is an error. Without `create`, an absent directory is an empty
    /// cache; an existing non-directory is still an error.
    pub fn open(root: impl Into<PathBuf>, create: bool) -> Result<Self, CacheError> {
        let root = root.into();
        if root.exists() {
            if !root.is_dir() {
                return Err(CacheError::new(
                    root,
                    "the asset cache path is not a directory",
                ));
            }
        } else if create {
            fs::create_dir_all(&root).map_err(|error| {
                CacheError::new(&root, format!("could not create the cache: {error}"))
            })?;
        }
        Ok(Self { root })
    }

    /// The cache root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The body path for `asset_id`.
    pub fn body_path(&self, asset_id: u64) -> PathBuf {
        self.entry_dir(asset_id).join("body.bin")
    }

    /// The metadata path for `asset_id`.
    pub fn metadata_path(&self, asset_id: u64) -> PathBuf {
        self.entry_dir(asset_id).join("meta.json")
    }

    fn entry_dir(&self, asset_id: u64) -> PathBuf {
        self.root.join("v1").join(asset_id.to_string())
    }

    /// Reads a fresh entry at `now`, returns `None` when absent, stale or
    /// invalid.
    pub fn lookup_fresh(&self, asset_id: u64, now: u64, ttl: Duration) -> Option<CachedAsset> {
        let entry = self.read(asset_id)?;
        entry.is_fresh(now, ttl).then_some(entry)
    }

    /// Reads any valid entry regardless of age.
    pub fn lookup_any(&self, asset_id: u64) -> Option<CachedAsset> {
        self.read(asset_id)
    }

    fn read(&self, asset_id: u64) -> Option<CachedAsset> {
        let metadata_bytes = fs::read(self.metadata_path(asset_id)).ok()?;
        let metadata: Metadata = serde_json::from_slice(&metadata_bytes).ok()?;
        if metadata.version != 1 {
            return None;
        }
        let digest = parse_digest(&metadata.sha256)?;
        let bytes = fs::read(self.body_path(asset_id)).ok()?;
        if bytes.len() as u64 != metadata.size {
            return None;
        }
        if sha256(&bytes) != digest {
            return None;
        }
        Some(CachedAsset {
            bytes,
            digest,
            content_type: metadata.content_type,
            content_encoding: metadata.content_encoding,
            etag: metadata.etag,
            fetched_at: metadata.fetched_at,
        })
    }

    /// Stores a body and its metadata, then enforces `max_total_bytes`.
    ///
    /// `max_total_bytes` of zero means no total cap. Cache write errors are
    /// the caller's to ignore; they never invalidate the fetched bytes.
    pub fn store(
        &self,
        asset_id: u64,
        entry: CacheWrite<'_>,
        max_total_bytes: u64,
    ) -> Result<(), CacheError> {
        let bytes = entry.bytes;
        if bytes.len() as u64 > MAX_ASSET_BYTES {
            return Err(CacheError::new(
                self.entry_dir(asset_id),
                "body is larger than 512 MiB",
            ));
        }
        let directory = self.entry_dir(asset_id);
        fs::create_dir_all(&directory)
            .map_err(|error| CacheError::new(&directory, format!("mkdir: {error}")))?;
        let metadata = Metadata {
            version: 1,
            sha256: hex(&sha256(bytes)),
            size: bytes.len() as u64,
            content_type: entry.content_type.map(str::to_owned),
            content_encoding: entry.content_encoding.map(str::to_owned),
            etag: entry.etag.map(str::to_owned),
            fetched_at: entry.fetched_at,
        };
        let metadata_bytes = serde_json::to_vec(&metadata)
            .map_err(|error| CacheError::new(&directory, format!("metadata: {error}")))?;
        write_atomic(&self.body_path(asset_id), bytes)
            .map_err(|error| CacheError::new(&directory, format!("body: {error}")))?;
        write_atomic(&self.metadata_path(asset_id), &metadata_bytes)
            .map_err(|error| CacheError::new(&directory, format!("metadata: {error}")))?;
        self.enforce_capacity(max_total_bytes)
    }

    /// Refreshes the fetch time of an existing entry.
    pub fn touch(&self, asset_id: u64, fetched_at: u64) -> Result<(), CacheError> {
        let path = self.metadata_path(asset_id);
        let metadata_bytes = fs::read(&path)
            .map_err(|error| CacheError::new(&path, format!("metadata: {error}")))?;
        let mut metadata: Metadata = serde_json::from_slice(&metadata_bytes)
            .map_err(|error| CacheError::new(&path, format!("metadata: {error}")))?;
        metadata.fetched_at = fetched_at;
        let bytes = serde_json::to_vec(&metadata)
            .map_err(|error| CacheError::new(&path, format!("metadata: {error}")))?;
        write_atomic(&path, &bytes)
            .map_err(|error| CacheError::new(&path, format!("metadata: {error}")))
    }

    /// Removes one entry, ignoring an absent directory.
    pub fn remove(&self, asset_id: u64) {
        let _ = fs::remove_dir_all(self.entry_dir(asset_id));
    }

    /// The sum of every valid metadata `size`.
    pub fn total_bytes(&self) -> u64 {
        self.entries().into_iter().map(|(_, _, size)| size).sum()
    }

    /// The number of entries with readable metadata.
    pub fn len(&self) -> usize {
        self.entries().len()
    }

    /// Whether every entry is absent or unreadable.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn entries(&self) -> Vec<(u64, u64, u64)> {
        let directory = self.root.join("v1");
        let Ok(read_dir) = fs::read_dir(directory) else {
            return Vec::new();
        };
        let mut entries = Vec::new();
        for entry in read_dir.flatten() {
            let Ok(asset_id) = entry.file_name().to_string_lossy().parse::<u64>() else {
                continue;
            };
            let path = entry.path().join("meta.json");
            let Ok(bytes) = fs::read(&path) else {
                continue;
            };
            let Ok(metadata) = serde_json::from_slice::<Metadata>(&bytes) else {
                continue;
            };
            entries.push((asset_id, metadata.fetched_at, metadata.size));
        }
        entries
    }

    fn enforce_capacity(&self, max_total_bytes: u64) -> Result<(), CacheError> {
        if max_total_bytes == 0 {
            return Ok(());
        }
        let mut entries = self.entries();
        let mut total: u64 = entries.iter().map(|(_, _, size)| *size).sum();
        if total <= max_total_bytes {
            return Ok(());
        }
        entries.sort_by_key(|(asset_id, fetched_at, _)| (*fetched_at, *asset_id));
        for (asset_id, _, size) in entries {
            if total <= max_total_bytes {
                break;
            }
            self.remove(asset_id);
            total = total.saturating_sub(size);
        }
        Ok(())
    }
}

fn hex(bytes: &[u8; 32]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    fs::create_dir_all(parent)?;
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temp = parent.join(format!(
        ".{}.tmp-{}-{sequence}",
        path.file_name()
            .map(|name| name.to_string_lossy())
            .unwrap_or_default(),
        std::process::id()
    ));
    let result = (|| {
        let mut file = File::create(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    #[test]
    fn body_and_metadata_round_trip() {
        let directory = TempDir::new("disk-cache-roundtrip");
        let cache = DiskCache::open(directory.path().join("cache"), true).unwrap();
        cache
            .store(
                100,
                CacheWrite {
                    bytes: b"hello",
                    content_type: Some("image/png"),
                    content_encoding: Some("gzip"),
                    etag: Some("\"abc\""),
                    fetched_at: 1_000,
                },
                0,
            )
            .unwrap();
        let entry = cache.lookup_any(100).expect("entry");
        assert_eq!(entry.bytes, b"hello");
        assert_eq!(entry.digest, sha256(b"hello"));
        assert_eq!(entry.content_type.as_deref(), Some("image/png"));
        assert_eq!(entry.content_encoding.as_deref(), Some("gzip"));
        assert_eq!(entry.etag.as_deref(), Some("\"abc\""));
        assert_eq!(entry.fetched_at, 1_000);
        assert_eq!(cache.total_bytes(), 5);
        assert_eq!(cache.len(), 1);

        cache.touch(100, 2_000).unwrap();
        assert_eq!(cache.lookup_any(100).unwrap().fetched_at, 2_000);
        cache.remove(100);
        assert!(cache.lookup_any(100).is_none());
        assert!(cache.is_empty());
    }

    #[test]
    fn damaged_entries_are_misses() {
        let directory = TempDir::new("disk-cache-damaged");
        let root = directory.path().join("cache");
        let cache = DiskCache::open(&root, true).unwrap();
        cache
            .store(
                7,
                CacheWrite {
                    bytes: b"payload",
                    content_type: Some("image/png"),
                    content_encoding: None,
                    etag: None,
                    fetched_at: 5,
                },
                0,
            )
            .unwrap();

        fs::write(cache.body_path(7), b"payloaX").unwrap();
        assert!(cache.lookup_any(7).is_none());

        cache
            .store(
                7,
                CacheWrite {
                    bytes: b"payload",
                    content_type: Some("image/png"),
                    content_encoding: None,
                    etag: None,
                    fetched_at: 5,
                },
                0,
            )
            .unwrap();
        fs::write(cache.metadata_path(7), b"{not json").unwrap();
        assert!(cache.lookup_any(7).is_none());
    }

    #[test]
    fn freshness_honours_ttl() {
        let directory = TempDir::new("disk-cache-ttl");
        let cache = DiskCache::open(directory.path().join("cache"), true).unwrap();
        cache
            .store(
                1,
                CacheWrite {
                    bytes: b"x",
                    content_type: None,
                    content_encoding: None,
                    etag: None,
                    fetched_at: 100,
                },
                0,
            )
            .unwrap();
        assert!(
            cache
                .lookup_fresh(1, 100, Duration::from_secs(10))
                .is_some()
        );
        assert!(
            cache
                .lookup_fresh(1, 109, Duration::from_secs(10))
                .is_some()
        );
        assert!(
            cache
                .lookup_fresh(1, 110, Duration::from_secs(10))
                .is_none()
        );
        assert!(cache.lookup_fresh(1, 50, Duration::from_secs(0)).is_none());
    }

    #[test]
    fn capacity_evicts_oldest_first() {
        let directory = TempDir::new("disk-cache-capacity");
        let cache = DiskCache::open(directory.path().join("cache"), true).unwrap();
        for (asset_id, bytes, fetched_at) in
            [(1, b"aaaa", 100), (2, b"bbbb", 200), (3, b"cccc", 300)]
        {
            cache
                .store(
                    asset_id,
                    CacheWrite {
                        bytes,
                        content_type: None,
                        content_encoding: None,
                        etag: None,
                        fetched_at,
                    },
                    8,
                )
                .unwrap();
        }
        assert!(cache.lookup_any(1).is_none());
        assert!(cache.lookup_any(2).is_some());
        assert!(cache.lookup_any(3).is_some());
        assert_eq!(cache.total_bytes(), 8);
    }

    #[test]
    fn absent_directory_without_create_is_empty() {
        let directory = TempDir::new("disk-cache-absent");
        let cache = DiskCache::open(directory.path().join("nope"), false).unwrap();
        assert!(cache.lookup_any(1).is_none());
        assert!(!directory.path().join("nope").exists());
    }
}
