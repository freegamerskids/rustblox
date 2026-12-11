//! Local content store: URI resolution, manifest, caching and decoding of open
//! asset formats (dom-independent).
//!
//! This crate implements the dom-independent half of `docs/spec/assets.md`:
//!
//! - content-reference canonicalisation and offline resolution for every
//!   accepted scheme ([`ContentRef`], [`ContentStore`]);
//! - the read-only content directory and its `manifest.json`, with SHA-256
//!   verification ([`Manifest`], [`ManifestEntry`]);
//! - decoding of PNG, JPEG and TGA images ([`Image`]), glTF 2.0/GLB and
//!   Wavefront OBJ meshes normalised to the unit box ([`Mesh`]), WAV, Ogg
//!   Vorbis, FLAC and MP3 audio ([`AudioClip`]), and validated pass-through of
//!   `.rbxm`/`.rbxmx` containers ([`AssetContainer`]);
//! - per-kind cached artifacts and the explicit load-state machine
//!   ([`ContentProvider`], [`AssetFetchStatus`]).
//!
//! The crate performs no network I/O. `http` and `https` references are
//! lookup keys in the local manifest only.

mod audio;
mod cache;
mod container;
mod decode;
mod error;
mod hash;
mod image;
mod kind;
mod manifest;
mod mesh;
mod percent;
mod provider;
mod store;
#[cfg(test)]
mod test_support;
mod uri;

pub use audio::AudioClip;
pub use cache::{Artifact, CacheBudgets, DecodedCache};
pub use container::{AssetContainer, ContainerFormat};
pub use error::{LoadError, LoadErrorKind, ManifestError, ManifestWarning};
pub use image::Image;
pub use kind::AssetKind;
pub use manifest::{Manifest, ManifestEntry};
pub use mesh::{Mesh, MeshBounds};
pub use provider::{AssetFetchStatus, ContentProvider, ProviderEvent, RequestHandle};
pub use store::{AssetBytes, ContentStore, ResolvedAsset, ResolvedLocation};
pub use uri::{ContentRef, ContentSource, InvalidReason, ThumbnailRef, ThumbnailType};
