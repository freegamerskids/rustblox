//! Per-kind decoded-artifact cache with soft byte budgets and LRU eviction.

use std::collections::HashMap;
use std::sync::Arc;

use crate::{AssetContainer, AssetKind, AudioClip, Image, Mesh};

/// A decoded artifact.
#[derive(Debug, Clone)]
pub enum Artifact {
    /// Decoded RGBA8 image.
    Image(Image),
    /// Unit-box indexed triangle mesh.
    Mesh(Mesh),
    /// Interleaved `f32` audio.
    Audio(AudioClip),
    /// A validated animation container.
    Animation(AssetContainer),
    /// A validated model container.
    Model(AssetContainer),
}

impl Artifact {
    /// The kind of decoded value.
    pub fn kind(&self) -> AssetKind {
        match self {
            Self::Image(_) => AssetKind::Image,
            Self::Mesh(_) => AssetKind::Mesh,
            Self::Audio(_) => AssetKind::Audio,
            Self::Animation(_) => AssetKind::Animation,
            Self::Model(_) => AssetKind::Model,
        }
    }

    /// The decoded image, when this is an image artifact.
    pub fn as_image(&self) -> Option<&Image> {
        match self {
            Self::Image(image) => Some(image),
            _ => None,
        }
    }

    /// The decoded mesh, when this is a mesh artifact.
    pub fn as_mesh(&self) -> Option<&Mesh> {
        match self {
            Self::Mesh(mesh) => Some(mesh),
            _ => None,
        }
    }

    /// The decoded audio, when this is an audio artifact.
    pub fn as_audio(&self) -> Option<&AudioClip> {
        match self {
            Self::Audio(audio) => Some(audio),
            _ => None,
        }
    }

    /// The validated container, when this is an animation or model artifact.
    pub fn as_container(&self) -> Option<&AssetContainer> {
        match self {
            Self::Animation(container) | Self::Model(container) => Some(container),
            _ => None,
        }
    }

    /// The approximate retained size in bytes.
    pub fn size_bytes(&self) -> usize {
        match self {
            Self::Image(image) => image.rgba().len(),
            Self::Mesh(mesh) => mesh.retained_bytes(),
            Self::Audio(audio) => audio.retained_bytes(),
            Self::Animation(container) | Self::Model(container) => container.bytes.len(),
        }
    }
}

/// Soft per-kind cache budgets, in bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheBudgets {
    /// Budget for RGBA8 pixels.
    pub image: usize,
    /// Budget for vertex and index data.
    pub mesh: usize,
    /// Budget for `f32` samples.
    pub audio: usize,
    /// Budget for parsed animation data.
    pub animation: usize,
    /// Budget for parsed model data.
    pub model: usize,
}

impl Default for CacheBudgets {
    fn default() -> Self {
        Self {
            image: 64 * 1024 * 1024,
            mesh: 128 * 1024 * 1024,
            audio: 256 * 1024 * 1024,
            animation: 32 * 1024 * 1024,
            model: 64 * 1024 * 1024,
        }
    }
}

impl CacheBudgets {
    /// The budget for one kind.
    pub fn for_kind(&self, kind: AssetKind) -> usize {
        match kind {
            AssetKind::Image => self.image,
            AssetKind::Mesh => self.mesh,
            AssetKind::Audio => self.audio,
            AssetKind::Animation => self.animation,
            AssetKind::Model => self.model,
        }
    }

    /// Sets the budget for one kind.
    pub fn set(&mut self, kind: AssetKind, bytes: usize) {
        match kind {
            AssetKind::Image => self.image = bytes,
            AssetKind::Mesh => self.mesh = bytes,
            AssetKind::Audio => self.audio = bytes,
            AssetKind::Animation => self.animation = bytes,
            AssetKind::Model => self.model = bytes,
        }
    }
}

type CacheKey = (AssetKind, [u8; 32]);

#[derive(Debug)]
struct CacheEntry {
    artifact: Arc<Artifact>,
    size: usize,
    last_used: u64,
}

/// The two-layer decoded cache: artifacts keyed by `(kind, sha256)`.
#[derive(Debug)]
pub struct DecodedCache {
    budgets: CacheBudgets,
    entries: HashMap<CacheKey, CacheEntry>,
    retained: [usize; 5],
    pins: HashMap<CacheKey, u32>,
    clock: u64,
}

impl Default for DecodedCache {
    fn default() -> Self {
        Self::new(CacheBudgets::default())
    }
}

impl DecodedCache {
    /// Creates a cache with explicit budgets.
    pub fn new(budgets: CacheBudgets) -> Self {
        Self {
            budgets,
            entries: HashMap::new(),
            retained: [0; 5],
            pins: HashMap::new(),
            clock: 0,
        }
    }

    /// The configured budgets.
    pub fn budgets(&self) -> &CacheBudgets {
        &self.budgets
    }

    /// Looks up an artifact, refreshing its LRU position.
    pub fn get(&mut self, kind: AssetKind, digest: [u8; 32]) -> Option<Arc<Artifact>> {
        self.clock += 1;
        let clock = self.clock;
        let entry = self.entries.get_mut(&(kind, digest))?;
        entry.last_used = clock;
        Some(Arc::clone(&entry.artifact))
    }

    /// Inserts an artifact and returns it.
    ///
    /// An artifact larger than its kind's budget is returned but not retained.
    pub fn insert(
        &mut self,
        kind: AssetKind,
        digest: [u8; 32],
        artifact: Arc<Artifact>,
    ) -> Arc<Artifact> {
        if artifact.kind() != kind {
            return artifact;
        }
        let size = artifact.size_bytes();
        let budget = self.budgets.for_kind(kind);
        if size > budget {
            return artifact;
        }
        if let Some(previous) = self.entries.remove(&(kind, digest)) {
            self.retained[kind.index()] = self.retained[kind.index()].saturating_sub(previous.size);
        }
        let slot = kind.index();
        while self.retained[slot] + size > budget {
            let Some(victim) = self.lru_victim(kind) else {
                break;
            };
            if let Some(removed) = self.entries.remove(&victim) {
                self.retained[slot] = self.retained[slot].saturating_sub(removed.size);
            }
            self.pins.remove(&victim);
        }
        self.clock += 1;
        self.retained[slot] += size;
        self.entries.insert(
            (kind, digest),
            CacheEntry {
                artifact: Arc::clone(&artifact),
                size,
                last_used: self.clock,
            },
        );
        artifact
    }

    fn lru_victim(&self, kind: AssetKind) -> Option<CacheKey> {
        self.entries
            .iter()
            .filter(|((entry_kind, _), _)| *entry_kind == kind)
            .filter(|(key, _)| self.pins.get(key).copied().unwrap_or(0) == 0)
            .min_by_key(|(_, entry)| entry.last_used)
            .map(|(key, _)| *key)
    }

    /// Pins an artifact so it is not evicted while a consumer holds it.
    pub fn pin(&mut self, kind: AssetKind, digest: [u8; 32]) {
        *self.pins.entry((kind, digest)).or_insert(0) += 1;
    }

    /// Releases one pin.
    pub fn unpin(&mut self, kind: AssetKind, digest: [u8; 32]) {
        let key = (kind, digest);
        let Some(count) = self.pins.get_mut(&key) else {
            return;
        };
        *count = count.saturating_sub(1);
        if *count == 0 {
            self.pins.remove(&key);
        }
    }

    /// Whether an artifact is currently pinned.
    pub fn is_pinned(&self, kind: AssetKind, digest: [u8; 32]) -> bool {
        self.pins.get(&(kind, digest)).copied().unwrap_or(0) > 0
    }

    /// The retained bytes for one kind.
    pub fn retained_bytes(&self, kind: AssetKind) -> usize {
        self.retained[kind.index()]
    }

    /// The number of retained artifacts, across all kinds.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the cache holds no artifacts.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Drops every retained artifact. Pins are kept.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.retained = [0; 5];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(width: u32, height: u32) -> Arc<Artifact> {
        let rgba = vec![0u8; width as usize * height as usize * 4];
        Arc::new(Artifact::Image(Image::new(width, height, rgba).unwrap()))
    }

    fn container(kind: AssetKind, bytes: usize) -> Arc<Artifact> {
        let container = AssetContainer {
            format: crate::ContainerFormat::Binary,
            bytes: vec![0; bytes],
        };
        match kind {
            AssetKind::Animation => Arc::new(Artifact::Animation(container)),
            AssetKind::Model => Arc::new(Artifact::Model(container)),
            _ => unreachable!(),
        }
    }

    #[test]
    fn budgets_are_per_kind() {
        let budgets = CacheBudgets {
            image: 16,
            animation: 8,
            ..CacheBudgets::default()
        };
        let mut cache = DecodedCache::new(budgets);
        cache.insert(AssetKind::Image, [1; 32], image(2, 2));
        cache.insert(
            AssetKind::Animation,
            [1; 32],
            container(AssetKind::Animation, 8),
        );
        assert_eq!(cache.retained_bytes(AssetKind::Image), 16);
        assert_eq!(cache.retained_bytes(AssetKind::Animation), 8);
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn oversized_artifacts_are_not_retained() {
        let budgets = CacheBudgets {
            image: 4,
            ..CacheBudgets::default()
        };
        let mut cache = DecodedCache::new(budgets);
        let artifact = image(2, 2);
        let returned = cache.insert(AssetKind::Image, [2; 32], Arc::clone(&artifact));
        assert!(Arc::ptr_eq(&artifact, &returned));
        assert!(cache.is_empty());
    }

    #[test]
    fn least_recently_used_is_evicted() {
        let budgets = CacheBudgets {
            image: 8,
            ..CacheBudgets::default()
        };
        let mut cache = DecodedCache::new(budgets);
        cache.insert(AssetKind::Image, [1; 32], image(1, 1));
        cache.insert(AssetKind::Image, [2; 32], image(1, 1));
        assert!(cache.get(AssetKind::Image, [1; 32]).is_some());
        cache.insert(AssetKind::Image, [3; 32], image(1, 1));
        assert!(cache.get(AssetKind::Image, [2; 32]).is_none());
        assert!(cache.get(AssetKind::Image, [1; 32]).is_some());
        assert!(cache.get(AssetKind::Image, [3; 32]).is_some());
    }

    #[test]
    fn pinned_artifacts_survive_eviction() {
        let budgets = CacheBudgets {
            image: 8,
            ..CacheBudgets::default()
        };
        let mut cache = DecodedCache::new(budgets);
        cache.insert(AssetKind::Image, [1; 32], image(1, 1));
        cache.insert(AssetKind::Image, [2; 32], image(1, 1));
        cache.pin(AssetKind::Image, [1; 32]);
        cache.insert(AssetKind::Image, [3; 32], image(1, 1));
        assert!(cache.get(AssetKind::Image, [1; 32]).is_some());
        assert!(cache.get(AssetKind::Image, [2; 32]).is_none());
        cache.unpin(AssetKind::Image, [1; 32]);
        assert!(!cache.is_pinned(AssetKind::Image, [1; 32]));
    }

    #[test]
    fn same_digest_in_two_kinds_is_two_artifacts() {
        let mut cache = DecodedCache::default();
        cache.insert(AssetKind::Image, [7; 32], image(1, 1));
        cache.insert(
            AssetKind::Animation,
            [7; 32],
            container(AssetKind::Animation, 4),
        );
        assert!(cache.get(AssetKind::Image, [7; 32]).is_some());
        assert!(cache.get(AssetKind::Animation, [7; 32]).is_some());
    }
}
