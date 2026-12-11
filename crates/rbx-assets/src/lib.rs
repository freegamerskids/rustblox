//! Local content store: URI resolution, manifest, caching and decoding of open
//! asset formats (dom-independent).
//!
//! This crate implements the dom-independent half of `docs/spec/assets.md`:
//!
//! - content-reference canonicalisation and offline resolution for every
//!   accepted scheme ([`ContentRef`], [`ContentStore`]);
//! - the read-only content directory and its `manifest.json`, with SHA-256
//!   verification ([`Manifest`], [`ManifestEntry`]);
//! - decoding of PNG, JPEG and TGA images ([`Image`]), glTF 2.0/GLB, Wavefront
//!   OBJ and Roblox FileMesh meshes normalised to the unit box ([`Mesh`]),
//!   WAV, Ogg Vorbis, FLAC and MP3 audio ([`AudioClip`]), and validated
//!   pass-through of `.rbxm`/`.rbxmx` containers ([`AssetContainer`]);
//! - per-kind cached artifacts and the explicit load-state machine
//!   ([`ContentProvider`], [`AssetFetchStatus`]);
//! - the injectable remote transport, fetch policy, request budget and
//!   on-disk cache ([`RemoteSource`], [`FetchManager`], [`DiskCache`]).
//!
//! The crate never performs network I/O itself. [`FetchManager`] drives a
//! [`RemoteSource`] installed by the caller; `http` and `https` references
//! remain lookup keys in the local manifest only.

mod audio;
mod cache;
mod client_packages;
mod container;
mod decode;
mod disk_cache;
mod error;
mod fetch;
mod hash;
mod image;
mod kind;
mod manifest;
mod mesh;
mod mesh_roblox;
mod percent;
mod provider;
mod remote;
mod store;
#[cfg(test)]
mod test_support;
mod translations;
mod uri;

pub use audio::AudioClip;
pub use cache::{Artifact, CacheBudgets, DecodedCache};
pub use client_packages::{
    CLIENT_PACKAGE_USER_AGENT, CLIENT_PACKAGES, CLIENT_VERSION_ENDPOINT, ClientPackage,
    ClientPackageError, ClientPackages, ClientVersion, MAX_MANIFEST_BYTES, MAX_PACKAGE_BYTES,
    MAX_PACKAGE_REQUESTS, PINNED_CLIENT_VERSION, PINNED_CLIENT_VERSION_UPLOAD, PackageCache,
    PackageEntry, PackageManifest, PackageRequest, PackageResponse, PackageRoot, PackageTransport,
    SETUP_CDN_BASE, candidate_packages, client_package,
};
pub use container::{AssetContainer, ContainerFormat};
pub use disk_cache::{CacheError, CacheWrite, CachedAsset, DiskCache};
pub use error::{LoadError, LoadErrorKind, ManifestError, ManifestWarning};
pub use fetch::{
    Clock, DEFAULT_USER_AGENT, FetchManager, FetchPolicy, FetchedAsset, Sleeper, SystemClock,
    ThreadSleeper,
};
pub use image::Image;
pub use kind::AssetKind;
pub use manifest::{Manifest, ManifestEntry};
pub use mesh::{Mesh, MeshBounds, MeshLod, decode_mesh_bytes};
pub use provider::{AssetFetchStatus, ContentProvider, ProviderEvent, RequestHandle};
pub use remote::{
    ACCEPT_ENCODING, MAX_REMOTE_ASSET_BYTES, RemoteError, RemoteErrorKind, RemoteRequest,
    RemoteResponse, RemoteSource, RemoteStatus, ThumbnailRequest,
};
pub use store::{AssetBytes, ContentStore, ResolvedAsset, ResolvedLocation};
pub use translations::{
    CORE_TRANSLATION_CSV, CORE_TRANSLATION_DIRECTORY, CORE_TRANSLATION_TRIMMED_CSV,
    CoreTranslationCsvs, load_core_translation_csvs,
};
pub use uri::{ContentRef, ContentSource, InvalidReason, ThumbnailRef, ThumbnailType};
