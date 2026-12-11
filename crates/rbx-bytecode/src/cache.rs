//! On-disk cache for translated compiled sources.
//!
//! Translation rewrites every instruction of every prototype and verifies the
//! result. The official client ships roughly forty thousand modules in its
//! `InExperience` patch, so a full translation costs seconds on every boot.
//! This cache stores the translated bytes once and serves them on later boots.
//!
//! # Key and invalidation
//!
//! An entry is keyed by the module path, a SHA-256 hash of the raw compiled
//! source and [`TRANSLATOR_VERSION`]. The pack header stores the translator
//! version and the Luau bytecode/type versions; a mismatch discards the whole
//! pack. A changed source hash misses only that module, and a changed path is
//! a different key. Failed translations are cached too, so a module that can
//! never be translated is not retried on every boot; the recorded message is
//! returned and reported exactly as on the cold path.
//!
//! The pack is rewritten atomically when a boot inserts or refreshes an
//! entry. A warm boot performs no writes.
//!
//! # Format
//!
//! ```text
//! magic "RBXTBC01"     8 bytes
//! format version       u32 little-endian
//! translator version   u32 little-endian
//! Luau version         u8
//! type-encoding version u8
//! entry count          u32 little-endian
//! per entry:
//!   path length        u16 little-endian
//!   path bytes         UTF-8
//!   source hash        32 bytes (SHA-256)
//!   status             u8 (0 = translated bytes, 1 = failure message)
//!   data length        u32 little-endian
//!   failure length     u32 little-endian
//!   data bytes, then failure bytes
//! ```

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File};
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// The pack's file name inside its cache directory.
pub const CACHE_FILE_NAME: &str = "translated.pack";

/// The cache format version.
const CACHE_FORMAT_VERSION: u32 = 1;

/// The translation algorithm's version.
///
/// Bump this whenever [`crate::v14::translate`] changes the output for any
/// input. Every existing pack then misses and is replaced on the next boot.
pub const TRANSLATOR_VERSION: u32 = 1;

/// The magic bytes at the start of a pack.
const CACHE_MAGIC: [u8; 8] = *b"RBXTBC01";

/// The Luau bytecode version this cache stores.
const LUAU_VERSION: u8 = crate::v14::VERSION;

/// The Luau type-encoding version this cache stores.
const LUAU_TYPE_VERSION: u8 = crate::v14::TYPE_VERSION;

/// One cached translation result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CachedTranslation {
    /// The translated stock-Luau chunk.
    Ready(Vec<u8>),
    /// Translation or verification failed with this message.
    Failed(String),
}

#[derive(Debug, Clone, Copy)]
struct EntryMeta {
    status: u8,
    data_offset: u64,
    data_len: u32,
    failure_offset: u64,
    failure_len: u32,
}

type Key = (String, [u8; 32]);

/// A translated-bytecode pack in one cache directory.
pub struct TranslationCache {
    directory: PathBuf,
    file: Option<File>,
    entries: BTreeMap<Key, EntryMeta>,
    pending: BTreeMap<Key, CachedTranslation>,
    dirty: bool,
}

impl fmt::Debug for TranslationCache {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TranslationCache")
            .field("directory", &self.directory)
            .field("entries", &self.entries.len())
            .field("pending", &self.pending.len())
            .field("dirty", &self.dirty)
            .finish()
    }
}

impl TranslationCache {
    /// Opens (or prepares) the pack in `directory`.
    ///
    /// A missing, corrupt or mismatched pack is treated as empty; it is
    /// replaced on the next [`Self::flush`]. Construction never fails.
    pub fn open(directory: impl Into<PathBuf>) -> Self {
        let directory = directory.into();
        let mut cache = Self {
            directory,
            file: None,
            entries: BTreeMap::new(),
            pending: BTreeMap::new(),
            dirty: false,
        };
        cache.read_index();
        cache
    }

    /// Looks up `source` at `path`.
    ///
    /// `None` means the entry is absent or a cached payload could not be read;
    /// the caller translates and inserts the result.
    pub fn get(&mut self, path: &str, source: &[u8]) -> Option<CachedTranslation> {
        if self.entries.is_empty() && self.pending.is_empty() {
            return None;
        }
        let key = (path.to_owned(), hash_source(source));
        if let Some(cached) = self.pending.get(&key) {
            return Some(cached.clone());
        }
        let meta = *self.entries.get(&key)?;
        let file = self.file.as_mut()?;
        match meta.status {
            0 => read_payload(file, meta.data_offset, meta.data_len).map(CachedTranslation::Ready),
            _ => read_payload(file, meta.failure_offset, meta.failure_len).map(|bytes| {
                CachedTranslation::Failed(String::from_utf8_lossy(&bytes).into_owned())
            }),
        }
    }

    /// Stores one successful translation.
    pub fn insert(&mut self, path: &str, source: &[u8], translated: Vec<u8>) {
        self.insert_result(path, source, CachedTranslation::Ready(translated));
    }

    /// Stores one failed translation.
    pub fn insert_failure(&mut self, path: &str, source: &[u8], message: impl Into<String>) {
        self.insert_result(path, source, CachedTranslation::Failed(message.into()));
    }

    fn insert_result(&mut self, path: &str, source: &[u8], result: CachedTranslation) {
        let hash = hash_source(source);
        // Keep one source version per module path: a refreshed source replaces
        // the old entry instead of growing the pack forever.
        self.entries
            .retain(|(old_path, old_hash), _| old_path != path || *old_hash == hash);
        self.pending
            .retain(|(old_path, old_hash), _| old_path != path || *old_hash == hash);
        let key = (path.to_owned(), hash);
        // The pending result replaces any cached bytes for the same key.
        self.entries.remove(&key);
        self.pending.insert(key, result);
        self.dirty = true;
    }

    /// Writes the pack if any entry changed.
    ///
    /// The write goes to a temporary file in the same directory and is
    /// renamed over the pack, so a crash leaves either the old pack or the new
    /// one. A flush with no changes does nothing.
    pub fn flush(&mut self) -> Result<(), CacheError> {
        if !self.dirty {
            return Ok(());
        }
        fs::create_dir_all(&self.directory).map_err(|error| CacheError::Io {
            path: self.directory.clone(),
            message: error.to_string(),
        })?;
        let target = cache_path(&self.directory);
        let temporary = target.with_extension(format!("pack.tmp-{}", std::process::id()));
        let result = self.write_pack(&temporary);
        if result.is_ok() {
            if let Err(first) = fs::rename(&temporary, &target) {
                let _ = fs::remove_file(&target);
                if let Err(second) = fs::rename(&temporary, &target) {
                    let _ = fs::remove_file(&temporary);
                    return Err(CacheError::Io {
                        path: target,
                        message: format!("{}; retry: {second}", first),
                    });
                }
            }
            self.pending.clear();
            self.dirty = false;
            self.file = None;
            self.entries.clear();
            self.read_index();
            return Ok(());
        }
        let _ = fs::remove_file(&temporary);
        result
    }

    fn write_pack(&mut self, path: &Path) -> Result<(), CacheError> {
        let old = self.file.take();
        let mut writer = File::create(path).map_err(|error| CacheError::Io {
            path: path.to_path_buf(),
            message: error.to_string(),
        })?;
        let total = self.entries.len() + self.pending.len();
        write_all(&mut writer, &CACHE_MAGIC, path)?;
        write_u32(&mut writer, CACHE_FORMAT_VERSION, path)?;
        write_u32(&mut writer, TRANSLATOR_VERSION, path)?;
        write_all(&mut writer, &[LUAU_VERSION, LUAU_TYPE_VERSION], path)?;
        write_u32(&mut writer, u32::try_from(total).unwrap_or(u32::MAX), path)?;

        // Old entries first, then new ones; both in key order for a stable
        // file, so an unchanged cache produces identical bytes.
        let mut keys: Vec<Key> = self.entries.keys().cloned().collect();
        for key in self.pending.keys() {
            if !self.entries.contains_key(key) {
                keys.push(key.clone());
            }
        }
        keys.sort();
        let mut old = old;
        for key in keys {
            let (module, hash) = &key;
            let path_bytes = module.as_bytes();
            let path_len = u16::try_from(path_bytes.len()).map_err(|_| CacheError::Format {
                message: format!("module path is too long for the pack: {module}"),
            })?;
            write_all(&mut writer, &path_len.to_le_bytes(), path)?;
            write_all(&mut writer, path_bytes, path)?;
            write_all(&mut writer, hash, path)?;
            if let Some(result) = self.pending.get(&key) {
                match result {
                    CachedTranslation::Ready(bytes) => {
                        write_all(&mut writer, &[0], path)?;
                        write_u32(
                            &mut writer,
                            u32::try_from(bytes.len()).unwrap_or(u32::MAX),
                            path,
                        )?;
                        write_u32(&mut writer, 0, path)?;
                        write_all(&mut writer, bytes, path)?;
                    }
                    CachedTranslation::Failed(message) => {
                        let bytes = message.as_bytes();
                        write_all(&mut writer, &[1], path)?;
                        write_u32(&mut writer, 0, path)?;
                        write_u32(
                            &mut writer,
                            u32::try_from(bytes.len()).unwrap_or(u32::MAX),
                            path,
                        )?;
                        write_all(&mut writer, bytes, path)?;
                    }
                }
                continue;
            }
            let meta = self.entries[&key];
            let data = read_payload_file(old.as_mut(), &meta, meta.status == 0)?;
            write_all(&mut writer, &[meta.status], path)?;
            write_u32(
                &mut writer,
                u32::try_from(data.len()).unwrap_or(u32::MAX),
                path,
            )?;
            write_u32(&mut writer, 0, path)?;
            write_all(&mut writer, &data, path)?;
        }
        writer.flush().map_err(|error| CacheError::Io {
            path: path.to_path_buf(),
            message: error.to_string(),
        })
    }

    fn read_index(&mut self) {
        let path = cache_path(&self.directory);
        let Ok(mut file) = File::open(&path) else {
            return;
        };
        let parsed = {
            let mut reader = BufReader::new(&mut file);
            read_index(&mut reader, &path)
        };
        match parsed {
            Some(entries) => {
                self.entries = entries;
                self.file = Some(file);
            }
            None => {
                // A corrupt or outdated pack is replaced when it is flushed.
                self.entries.clear();
            }
        }
    }
}

/// The pack path inside `directory`.
pub fn cache_path(directory: &Path) -> PathBuf {
    directory.join(CACHE_FILE_NAME)
}

fn hash_source(source: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(source);
    let mut hash = [0u8; 32];
    hash.copy_from_slice(&digest);
    hash
}

fn read_index(reader: &mut BufReader<&mut File>, path: &Path) -> Option<BTreeMap<Key, EntryMeta>> {
    let mut magic = [0u8; 8];
    reader.read_exact(&mut magic).ok()?;
    if magic != CACHE_MAGIC {
        return None;
    }
    let format = read_u32(reader)?;
    let translator = read_u32(reader)?;
    let mut versions = [0u8; 2];
    reader.read_exact(&mut versions).ok()?;
    if format != CACHE_FORMAT_VERSION
        || translator != TRANSLATOR_VERSION
        || versions != [LUAU_VERSION, LUAU_TYPE_VERSION]
    {
        return None;
    }
    let count = read_u32(reader)?;
    let mut entries = BTreeMap::new();
    for _ in 0..count {
        let path_len = u16::from_le_bytes(read_array::<2>(reader)?) as usize;
        if path_len == 0 || path_len > 4096 {
            return None;
        }
        let mut path_bytes = vec![0u8; path_len];
        reader.read_exact(&mut path_bytes).ok()?;
        let module = String::from_utf8(path_bytes).ok()?;
        let hash = read_array::<32>(reader)?;
        let status = read_array::<1>(reader)?[0];
        let data_len = read_u32(reader)?;
        let failure_len = read_u32(reader)?;
        let data_offset = reader.stream_position().ok()?;
        reader.seek(SeekFrom::Current(i64::from(data_len))).ok()?;
        let failure_offset = reader.stream_position().ok()?;
        reader
            .seek(SeekFrom::Current(i64::from(failure_len)))
            .ok()?;
        if status > 1 {
            return None;
        }
        entries.insert(
            (module, hash),
            EntryMeta {
                status,
                data_offset,
                data_len,
                failure_offset,
                failure_len,
            },
        );
    }
    let _ = path;
    Some(entries)
}

fn read_payload(file: &mut File, offset: u64, len: u32) -> Option<Vec<u8>> {
    let mut bytes = vec![0u8; usize::try_from(len).ok()?];
    file.seek(SeekFrom::Start(offset)).ok()?;
    file.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

fn read_payload_file(
    file: Option<&mut File>,
    meta: &EntryMeta,
    data: bool,
) -> Result<Vec<u8>, CacheError> {
    let Some(file) = file else {
        return Err(CacheError::Format {
            message: "cached entry lost its pack file".to_owned(),
        });
    };
    let (offset, len) = if data {
        (meta.data_offset, meta.data_len)
    } else {
        (meta.failure_offset, meta.failure_len)
    };
    read_payload(file, offset, len).ok_or_else(|| CacheError::Format {
        message: format!("cached entry at offset {offset} could not be read"),
    })
}

fn write_all(writer: &mut File, bytes: &[u8], path: &Path) -> Result<(), CacheError> {
    writer.write_all(bytes).map_err(|error| CacheError::Io {
        path: path.to_path_buf(),
        message: error.to_string(),
    })
}

fn write_u32(writer: &mut File, value: u32, path: &Path) -> Result<(), CacheError> {
    write_all(writer, &value.to_le_bytes(), path)
}

fn read_u32(reader: &mut BufReader<&mut File>) -> Option<u32> {
    Some(u32::from_le_bytes(read_array::<4>(reader)?))
}

fn read_array<const N: usize>(reader: &mut BufReader<&mut File>) -> Option<[u8; N]> {
    let mut bytes = [0u8; N];
    reader.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

/// A failure to write or read the translation pack.
#[derive(Debug)]
pub enum CacheError {
    /// A file operation failed.
    Io {
        /// The path involved.
        path: PathBuf,
        /// The operating-system reason.
        message: String,
    },
    /// The cache contents could not be represented.
    Format {
        /// The reason.
        message: String,
    },
}

impl fmt::Display for CacheError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, message } => {
                write!(formatter, "translation cache {}: {message}", path.display())
            }
            Self::Format { message } => write!(formatter, "translation cache: {message}"),
        }
    }
}

impl std::error::Error for CacheError {}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::{
        CACHE_FILE_NAME, CachedTranslation, TRANSLATOR_VERSION, TranslationCache, cache_path,
    };

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "rbx-bytecode-cache-{label}-{}-{sequence}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            self::fs::create_dir_all(&path).expect("temporary directory");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn source(seed: u8) -> Vec<u8> {
        (0..64).map(|index| index as u8 ^ seed).collect()
    }

    #[test]
    fn a_written_entry_is_served_after_reopen() {
        let directory = TempDir::new("round-trip");
        let translated = vec![1, 2, 3, 4, 5];
        {
            let mut cache = TranslationCache::open(directory.path());
            assert_eq!(cache.get("CorePackages/Module", &source(1)), None);
            cache.insert("CorePackages/Module", &source(1), translated.clone());
            cache.flush().expect("flush");
            assert!(cache_path(directory.path()).is_file());
        }
        let mut cache = TranslationCache::open(directory.path());
        assert_eq!(
            cache.get("CorePackages/Module", &source(1)),
            Some(CachedTranslation::Ready(translated))
        );
    }

    #[test]
    fn a_changed_source_hash_misses_and_replaces_the_entry() {
        let directory = TempDir::new("source-hash");
        {
            let mut cache = TranslationCache::open(directory.path());
            cache.insert("Module", &source(1), vec![1]);
            cache.flush().expect("flush");
        }
        let mut cache = TranslationCache::open(directory.path());
        assert_eq!(cache.get("Module", &source(2)), None);
        cache.insert("Module", &source(2), vec![2]);
        cache.flush().expect("flush");

        let mut cache = TranslationCache::open(directory.path());
        assert_eq!(
            cache.get("Module", &source(2)),
            Some(CachedTranslation::Ready(vec![2]))
        );
        assert_eq!(cache.get("Module", &source(1)), None);
        let bytes = fs::read(cache_path(directory.path())).expect("pack");
        // One entry, not two.
        let count = u32::from_le_bytes(bytes[18..22].try_into().expect("count"));
        assert_eq!(count, 1);
    }

    #[test]
    fn a_changed_path_is_a_different_key() {
        let directory = TempDir::new("path-key");
        let mut cache = TranslationCache::open(directory.path());
        cache.insert("A", &source(1), vec![1]);
        cache.insert("B", &source(1), vec![2]);
        cache.flush().expect("flush");
        let mut cache = TranslationCache::open(directory.path());
        assert_eq!(
            cache.get("A", &source(1)),
            Some(CachedTranslation::Ready(vec![1]))
        );
        assert_eq!(
            cache.get("B", &source(1)),
            Some(CachedTranslation::Ready(vec![2]))
        );
    }

    #[test]
    fn failures_are_cached_and_replayed() {
        let directory = TempDir::new("failure");
        {
            let mut cache = TranslationCache::open(directory.path());
            cache.insert_failure("Broken", &source(3), "bad opcode");
            cache.flush().expect("flush");
        }
        let mut cache = TranslationCache::open(directory.path());
        assert_eq!(
            cache.get("Broken", &source(3)),
            Some(CachedTranslation::Failed("bad opcode".to_owned()))
        );
    }

    #[test]
    fn a_different_translator_version_invalidates_the_pack() {
        let directory = TempDir::new("translator");
        {
            let mut cache = TranslationCache::open(directory.path());
            cache.insert("Module", &source(1), vec![7]);
            cache.flush().expect("flush");
        }
        let path = cache_path(directory.path());
        let mut bytes = fs::read(&path).expect("pack");
        let other = TRANSLATOR_VERSION + 1;
        bytes[12..16].copy_from_slice(&other.to_le_bytes());
        fs::write(&path, &bytes).expect("rewrite pack");

        let mut cache = TranslationCache::open(directory.path());
        assert_eq!(cache.get("Module", &source(1)), None);
        cache.insert("Module", &source(1), vec![8]);
        cache.flush().expect("flush");
        let mut cache = TranslationCache::open(directory.path());
        assert_eq!(
            cache.get("Module", &source(1)),
            Some(CachedTranslation::Ready(vec![8]))
        );
    }

    #[test]
    fn a_corrupt_pack_is_ignored_and_replaced() {
        let directory = TempDir::new("corrupt");
        fs::write(directory.path().join(CACHE_FILE_NAME), b"not a pack").expect("corrupt");
        let mut cache = TranslationCache::open(directory.path());
        assert_eq!(cache.get("Module", &source(1)), None);
        cache.insert("Module", &source(1), vec![9]);
        cache.flush().expect("flush");
        let mut cache = TranslationCache::open(directory.path());
        assert_eq!(
            cache.get("Module", &source(1)),
            Some(CachedTranslation::Ready(vec![9]))
        );
    }

    #[test]
    fn a_warm_boot_does_not_rewrite_the_pack() {
        let directory = TempDir::new("no-write");
        {
            let mut cache = TranslationCache::open(directory.path());
            cache.insert("Module", &source(1), vec![1]);
            cache.flush().expect("flush");
        }
        let path = cache_path(directory.path());
        let before = fs::metadata(&path)
            .expect("metadata")
            .modified()
            .expect("time");
        std::thread::sleep(std::time::Duration::from_millis(10));
        {
            let mut cache = TranslationCache::open(directory.path());
            assert!(cache.get("Module", &source(1)).is_some());
            cache.flush().expect("no-op flush");
        }
        let after = fs::metadata(&path)
            .expect("metadata")
            .modified()
            .expect("time");
        assert_eq!(before, after);
    }
}
