//! The optional `manifest.json` id-to-file map.
//!
//! A malformed manifest is a fatal startup error. Entries whose ids are valid
//! but use a scheme other than `rbxassetid`, `rbxthumb`, `http` or `https` are
//! ignored with a warning, as are duplicate canonical ids after the first.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use serde_json::{Map, Value};

use crate::hash::parse_digest;
use crate::uri::{ContentRef, ContentSource};
use crate::{AssetKind, ManifestError, ManifestWarning};

/// One manifest entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestEntry {
    /// The original id string.
    pub id: String,
    /// The canonical key used for lookup.
    pub canonical_key: String,
    /// The decoded value kind.
    pub kind: AssetKind,
    /// The normalised path relative to the manifest directory.
    pub path: String,
    /// The expected SHA-256 digest of the file bytes.
    pub sha256: [u8; 32],
    /// The optional expected byte length.
    pub size: Option<u64>,
    /// The optional model name used by `InsertService:LoadAsset`.
    pub name: Option<String>,
}

/// A validated manifest.
#[derive(Debug, Clone, Default)]
pub struct Manifest {
    entries: HashMap<String, ManifestEntry>,
    warnings: Vec<ManifestWarning>,
}

impl Manifest {
    /// An empty manifest.
    pub fn empty() -> Self {
        Self::default()
    }

    /// Reads a manifest file, treating a missing file as an empty manifest.
    pub fn load(path: &Path) -> Result<Self, ManifestError> {
        match fs::read(path) {
            Ok(bytes) => Self::from_json(&bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::empty()),
            Err(error) => Err(ManifestError::new(format!(
                "could not read the manifest: {error}"
            ))),
        }
    }

    /// Parses and validates manifest bytes.
    pub fn from_json(bytes: &[u8]) -> Result<Self, ManifestError> {
        let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
        let value: Value = serde_json::from_slice(bytes)
            .map_err(|error| ManifestError::new(format!("invalid JSON: {error}")))?;
        let object = value
            .as_object()
            .ok_or_else(|| ManifestError::new("the top-level value must be an object"))?;
        match object.get("version") {
            Some(Value::Number(number)) if number.as_u64() == Some(1) => {}
            Some(_) => {
                return Err(ManifestError::new("version must be the integer 1"));
            }
            None => return Err(ManifestError::new("missing version")),
        }
        let entries_value = object
            .get("entries")
            .ok_or_else(|| ManifestError::new("missing entries"))?;
        let entries = entries_value
            .as_array()
            .ok_or_else(|| ManifestError::new("entries must be an array"))?;
        let mut manifest = Self::empty();
        for (index, value) in entries.iter().enumerate() {
            let parsed = parse_entry(value, index)?;
            let reference = ContentRef::parse(&parsed.entry.id);
            match reference.source() {
                ContentSource::AssetId(_)
                | ContentSource::Thumbnail(_)
                | ContentSource::RemoteUrl(_) => {
                    if manifest.entries.contains_key(&parsed.entry.canonical_key) {
                        manifest.warnings.push(ManifestWarning::new(format!(
                            "entry {index}: duplicate id {} ignored",
                            reference.key().unwrap_or_default()
                        )));
                    } else {
                        manifest
                            .entries
                            .insert(parsed.entry.canonical_key.clone(), parsed.entry);
                    }
                }
                ContentSource::Invalid(reason) => {
                    return Err(ManifestError::new(format!(
                        "entry {index}: invalid id ({})",
                        reason.as_str()
                    )));
                }
                ContentSource::Empty => {
                    return Err(ManifestError::new(format!("entry {index}: empty id")));
                }
                ContentSource::UnsupportedScheme
                | ContentSource::AssetPath(_)
                | ContentSource::LocalPath(_)
                | ContentSource::FilePath(_) => {
                    manifest.warnings.push(ManifestWarning::new(format!(
                        "entry {index}: id {} uses an unsupported scheme and was ignored",
                        parsed.entry.id
                    )));
                }
            }
        }
        Ok(manifest)
    }

    /// Looks up an entry by canonical key.
    pub fn get(&self, key: &str) -> Option<&ManifestEntry> {
        self.entries.get(key)
    }

    /// Iterates over the retained entries in unspecified order.
    pub fn entries(&self) -> impl Iterator<Item = &ManifestEntry> {
        self.entries.values()
    }

    /// The number of retained entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no entries were retained.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Non-fatal warnings produced while loading.
    pub fn warnings(&self) -> &[ManifestWarning] {
        &self.warnings
    }
}

struct ParsedEntry {
    entry: ManifestEntry,
}

fn parse_entry(value: &Value, index: usize) -> Result<ParsedEntry, ManifestError> {
    let object = value
        .as_object()
        .ok_or_else(|| ManifestError::new(format!("entry {index}: must be an object")))?;
    let id = required_string(object, "id", index)?.to_owned();
    let reference = ContentRef::parse(&id);
    if matches!(reference.source(), ContentSource::Empty) {
        return Err(ManifestError::new(format!("entry {index}: empty id")));
    }
    if let ContentSource::Invalid(reason) = reference.source() {
        return Err(ManifestError::new(format!(
            "entry {index}: invalid id ({})",
            reason.as_str()
        )));
    }
    let canonical_key = reference
        .key()
        .ok_or_else(|| ManifestError::new(format!("entry {index}: empty id")))?
        .to_owned();
    let kind_text = required_string(object, "kind", index)?;
    let kind = AssetKind::parse(kind_text)
        .ok_or_else(|| ManifestError::new(format!("entry {index}: unknown kind {kind_text:?}")))?;
    let path = normalise_path(required_string(object, "path", index)?)
        .map_err(|reason| ManifestError::new(format!("entry {index}: {reason}")))?;
    let sha256_text = required_string(object, "sha256", index)?;
    let sha256 = parse_digest(sha256_text).ok_or_else(|| {
        ManifestError::new(format!(
            "entry {index}: sha256 must be 64 hexadecimal digits"
        ))
    })?;
    let size = match object.get("size") {
        None => None,
        Some(value) => Some(value.as_u64().ok_or_else(|| {
            ManifestError::new(format!(
                "entry {index}: size must be a non-negative integer"
            ))
        })?),
    };
    let name = match object.get("name") {
        None => None,
        Some(value) => Some(
            value
                .as_str()
                .ok_or_else(|| ManifestError::new(format!("entry {index}: name must be a string")))?
                .to_owned(),
        ),
    };
    Ok(ParsedEntry {
        entry: ManifestEntry {
            id,
            canonical_key,
            kind,
            path,
            sha256,
            size,
            name,
        },
    })
}

fn required_string<'a>(
    object: &'a Map<String, Value>,
    field: &str,
    index: usize,
) -> Result<&'a str, ManifestError> {
    object
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| ManifestError::new(format!("entry {index}: {field} must be a string")))
}

fn normalise_path(path: &str) -> Result<String, &'static str> {
    if path.is_empty() {
        return Err("path is empty");
    }
    if path.starts_with('/') || path.starts_with('\\') {
        return Err("path must be relative");
    }
    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if segments.pop().is_none() {
                    return Err("path escapes the content directory");
                }
            }
            other => segments.push(other),
        }
    }
    if segments.is_empty() {
        return Err("path is empty");
    }
    if let Some(first) = segments.first() {
        let bytes = first.as_bytes();
        if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            return Err("path must be relative");
        }
    }
    Ok(segments.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digest() -> String {
        "6b86b273ff34fce19d6b804eff5a3f5747ada4eaa22f1d49c01e52ddb7875b4b".to_owned()
    }

    fn manifest(entries: &str) -> String {
        format!("{{\"version\":1,\"entries\":[{entries}]}}")
    }

    fn entry(id: &str, kind: &str, path: &str) -> String {
        format!(
            "{{\"id\":\"{id}\",\"kind\":\"{kind}\",\"path\":\"{path}\",\"sha256\":\"{}\"}}",
            digest()
        )
    }

    #[test]
    fn accepts_valid_entries_and_normalises_ids() {
        let json = manifest(&entry("rbxassetid://000100", "image", "files/100.png"));
        let manifest = Manifest::from_json(json.as_bytes()).unwrap();
        assert_eq!(manifest.len(), 1);
        let entry = manifest.get("rbxassetid://100").unwrap();
        assert_eq!(entry.path, "files/100.png");
        assert_eq!(entry.kind, AssetKind::Image);
        assert_eq!(entry.size, None);
    }

    #[test]
    fn ignores_non_store_schemes_with_a_warning() {
        let json = manifest(&format!(
            "{},{}",
            entry("rbxassetid://100", "image", "a.png"),
            entry("rbxlocal://x", "image", "b.png")
        ));
        let manifest = Manifest::from_json(json.as_bytes()).unwrap();
        assert_eq!(manifest.len(), 1);
        assert_eq!(manifest.warnings().len(), 1);
    }

    #[test]
    fn first_duplicate_wins() {
        let json = manifest(&format!(
            "{},{}",
            entry("rbxassetid://100", "image", "first.png"),
            entry("rbxassetid://000100", "image", "second.png")
        ));
        let manifest = Manifest::from_json(json.as_bytes()).unwrap();
        assert_eq!(manifest.len(), 1);
        assert_eq!(manifest.get("rbxassetid://100").unwrap().path, "first.png");
        assert_eq!(manifest.warnings().len(), 1);
    }

    #[test]
    fn fatal_errors() {
        let cases = [
            "{\"version\":2,\"entries\":[]}",
            "{\"version\":1}",
            "{\"version\":1,\"entries\":{}}",
            "{\"version\":1,\"entries\":[{\"id\":\"rbxassetid://1\",\"kind\":\"text\",\"path\":\"a\",\"sha256\":\"6b86b273ff34fce19d6b804eff5a3f5747ada4eaa22f1d49c01e52ddb7875b4b\"}]}",
            "{\"version\":1,\"entries\":[{\"id\":\"rbxassetid://1\",\"kind\":\"image\",\"path\":\"../a\",\"sha256\":\"6b86b273ff34fce19d6b804eff5a3f5747ada4eaa22f1d49c01e52ddb7875b4b\"}]}",
            "{\"version\":1,\"entries\":[{\"id\":\"rbxassetid://1\",\"kind\":\"image\",\"path\":\"/a\",\"sha256\":\"6b86b273ff34fce19d6b804eff5a3f5747ada4eaa22f1d49c01e52ddb7875b4b\"}]}",
            "{\"version\":1,\"entries\":[{\"id\":\"rbxassetid://12a\",\"kind\":\"image\",\"path\":\"a\",\"sha256\":\"6b86b273ff34fce19d6b804eff5a3f5747ada4eaa22f1d49c01e52ddb7875b4b\"}]}",
            "{\"version\":1,\"entries\":[{\"id\":\"rbxassetid://1\",\"kind\":\"image\",\"path\":\"a\",\"sha256\":\"zz\"}]}",
            "{\"version\":1,\"entries\":[{\"id\":\"rbxassetid://1\",\"kind\":\"image\",\"path\":\"a\",\"sha256\":\"6b86b273ff34fce19d6b804eff5a3f5747ada4eaa22f1d49c01e52ddb7875b4b\",\"size\":-1}]}",
            "{\"version\":1,\"entries\":[{\"id\":\"rbxassetid://1\",\"kind\":\"image\",\"path\":\"a\",\"sha256\":\"6b86b273ff34fce19d6b804eff5a3f5747ada4eaa22f1d49c01e52ddb7875b4b\",\"size\":1.5}]}",
            "{\"version\":1,\"entries\":[",
        ];
        for case in cases {
            assert!(Manifest::from_json(case.as_bytes()).is_err(), "{case}");
        }
    }

    #[test]
    fn missing_file_is_empty() {
        let manifest = Manifest::load(Path::new("/definitely/missing/manifest.json")).unwrap();
        assert!(manifest.is_empty());
    }
}
