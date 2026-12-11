//! The data root and the local backend's atomic JSON file protocol.
//!
//! Every state file is UTF-8 JSON with a top-level `format` integer. A writer
//! takes an exclusive advisory lock on `<file>.lock`, re-reads the current
//! document, writes `<file>.tmp`, flushes it, renames it over the file and
//! flushes the parent directory. Readers rely on the atomic rename and do not
//! take the lock.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use fs2::FileExt;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::error::ServiceError;

/// The root directory of all persistent service state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataRoot {
    path: PathBuf,
}

impl DataRoot {
    /// Creates a view over a data root. The directory is created lazily.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// The root path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Joins a relative path under the root.
    pub fn join(&self, relative: impl AsRef<Path>) -> PathBuf {
        self.path.join(relative)
    }

    /// The `datastores` directory.
    pub fn datastores_dir(&self) -> PathBuf {
        self.join("datastores")
    }

    /// The `memorystore` directory.
    pub fn memorystore_dir(&self) -> PathBuf {
        self.join("memorystore")
    }

    /// The `messaging` directory.
    pub fn messaging_dir(&self) -> PathBuf {
        self.join("messaging")
    }

    /// The `teleport` directory.
    pub fn teleport_dir(&self) -> PathBuf {
        self.join("teleport")
    }

    /// The `marketplace` directory.
    pub fn marketplace_dir(&self) -> PathBuf {
        self.join("marketplace")
    }

    /// Reads a file. An absent file is `Ok(None)`.
    pub fn read_bytes(&self, relative: impl AsRef<Path>) -> io::Result<Option<Vec<u8>>> {
        match fs::read(self.join(relative)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Reads and parses a JSON file. Malformed content is the backend
    /// corruption error.
    pub fn read_json<T: DeserializeOwned>(
        &self,
        relative: impl AsRef<Path>,
    ) -> Result<Option<T>, ServiceError> {
        let Some(bytes) = self.read_bytes(relative).map_err(io_error)? else {
            return Ok(None);
        };
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| ServiceError::corrupt_backend())
    }

    /// Atomically writes one JSON document.
    pub fn write_json<T: Serialize>(
        &self,
        relative: impl AsRef<Path>,
        value: &T,
    ) -> Result<(), ServiceError> {
        let bytes = serde_json::to_vec(value).map_err(|_| ServiceError::internal())?;
        write_atomic(&self.join(relative), &bytes).map_err(io_error)
    }

    /// Runs a read-modify-write under the file's exclusive advisory lock.
    ///
    /// `update` receives the current document (`None` when the file is absent)
    /// and returns the new document plus a result. If it returns an error, or
    /// the current file is malformed, nothing is written.
    pub fn update_json<T, R>(
        &self,
        relative: impl AsRef<Path>,
        update: impl FnOnce(Option<T>) -> Result<(T, R), ServiceError>,
    ) -> Result<R, ServiceError>
    where
        T: Serialize + DeserializeOwned,
    {
        let path = self.join(relative);
        let _lock = FileLock::acquire(&path).map_err(io_error)?;
        let current = match fs::read(&path) {
            Ok(bytes) => {
                Some(serde_json::from_slice(&bytes).map_err(|_| ServiceError::corrupt_backend())?)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(io_error(error)),
        };
        let (next, result) = update(current)?;
        let bytes = serde_json::to_vec(&next).map_err(|_| ServiceError::internal())?;
        write_atomic(&path, &bytes).map_err(io_error)?;
        Ok(result)
    }

    /// Runs `operation` while holding an exclusive advisory lock on `path`.
    pub fn with_lock<R>(
        &self,
        path: impl AsRef<Path>,
        operation: impl FnOnce() -> Result<R, ServiceError>,
    ) -> Result<R, ServiceError> {
        let _lock = FileLock::acquire(&self.join(path)).map_err(io_error)?;
        operation()
    }

    /// Lists a directory's entry names in byte order. An absent directory is
    /// an empty list.
    pub fn list_names(&self, relative: impl AsRef<Path>) -> io::Result<Vec<String>> {
        let path = self.join(relative);
        match fs::read_dir(&path) {
            Ok(entries) => {
                let mut names = Vec::new();
                for entry in entries {
                    let entry = entry?;
                    if let Some(name) = entry.file_name().to_str() {
                        names.push(name.to_owned());
                    }
                }
                names.sort();
                Ok(names)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    /// Reports whether a relative path exists.
    pub fn exists(&self, relative: impl AsRef<Path>) -> bool {
        self.join(relative).exists()
    }

    /// Deletes rustblox-owned state, leaving user-supplied catalogues,
    /// manifests and secrets untouched.
    pub fn reset(&self) -> io::Result<()> {
        for directory in ["datastores", "memorystore", "messaging", "teleport"] {
            remove_dir_if_exists(&self.join(directory))?;
        }
        let receipts = self.join("marketplace/receipts.json");
        match fs::remove_file(&receipts) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        Ok(())
    }
}

fn remove_dir_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// An exclusive advisory lock, released on drop.
struct FileLock {
    file: File,
}

impl FileLock {
    fn acquire(path: &Path) -> io::Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let lock_path = append_suffix(path, ".lock");
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;
        file.lock_exclusive()?;
        Ok(Self { file })
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.file);
    }
}

/// Writes bytes to `path` through a temporary file and an atomic rename.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = append_suffix(path, ".tmp");
    {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    fs::rename(&temporary, path)?;
    if let Some(parent) = path.parent()
        && let Ok(directory) = File::open(parent)
    {
        let _ = directory.sync_all();
    }
    Ok(())
}

fn append_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

fn io_error(error: io::Error) -> ServiceError {
    ServiceError::symbolic("InternalServerError", error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, Serialize, Deserialize, PartialEq)]
    struct Document {
        format: u32,
        value: i64,
    }

    fn temporary_root(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "rbx-services-root-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("time")
                .as_nanos()
        ));
        fs::create_dir_all(&path).expect("temp root");
        path
    }

    #[test]
    fn update_creates_and_replaces_documents() {
        let path = temporary_root("update");
        let root = DataRoot::new(&path);
        let first = root
            .update_json::<Document, _>("state.json", |current| {
                assert!(current.is_none());
                Ok((
                    Document {
                        format: 1,
                        value: 1,
                    },
                    1,
                ))
            })
            .expect("first");
        assert_eq!(first, 1);
        let second = root
            .update_json::<Document, _>("state.json", |current| {
                let mut document = current.expect("existing");
                document.value += 1;
                Ok((document, 2))
            })
            .expect("second");
        assert_eq!(second, 2);
        let document: Document = root.read_json("state.json").expect("read").expect("some");
        assert_eq!(document.value, 2);
        fs::remove_dir_all(path).expect("cleanup");
    }

    #[test]
    fn malformed_documents_are_reported_and_not_overwritten() {
        let path = temporary_root("malformed");
        let root = DataRoot::new(&path);
        let file = root.join("state.json");
        fs::create_dir_all(file.parent().expect("parent")).expect("dir");
        fs::write(&file, b"{not json").expect("write");
        assert!(root.read_json::<Document>("state.json").is_err());
        assert!(
            root.update_json::<Document, ()>(
                "state.json",
                |_| -> Result<(Document, ()), ServiceError> {
                    panic!("update must not be called");
                }
            )
            .is_err()
        );
        assert_eq!(fs::read(&file).expect("read"), b"{not json");
        fs::remove_dir_all(path).expect("cleanup");
    }

    #[test]
    fn failed_update_leaves_the_previous_file() {
        let path = temporary_root("failed");
        let root = DataRoot::new(&path);
        let document = Document {
            format: 1,
            value: 5,
        };
        root.write_json("state.json", &document).expect("write");
        let result = root.update_json::<Document, ()>("state.json", |current| {
            assert!(current.is_some());
            Err(ServiceError::internal())
        });
        assert!(result.is_err());
        let stored: Document = root.read_json("state.json").expect("read").expect("some");
        assert_eq!(stored, document);
        fs::remove_dir_all(path).expect("cleanup");
    }

    #[test]
    fn reset_removes_owned_state_only() {
        let path = temporary_root("reset");
        let root = DataRoot::new(&path);
        fs::create_dir_all(root.join("datastores/x")).expect("datastores");
        fs::write(root.join("datastores/x/a.json"), b"{}").expect("state");
        fs::create_dir_all(root.join("marketplace")).expect("marketplace");
        fs::write(root.join("marketplace/catalog.json"), b"{}").expect("catalog");
        fs::write(root.join("marketplace/receipts.json"), b"{}").expect("receipts");
        fs::create_dir_all(root.join("teleport")).expect("teleport");
        fs::write(root.join("teleport/servers.json"), b"{}").expect("servers");
        root.reset().expect("reset");
        assert!(!root.exists("datastores"));
        assert!(!root.exists("teleport"));
        assert!(root.exists("marketplace/catalog.json"));
        assert!(!root.exists("marketplace/receipts.json"));
        fs::remove_dir_all(path).expect("cleanup");
    }
}
