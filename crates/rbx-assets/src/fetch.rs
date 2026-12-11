//! The remote fetch manager: cache precedence, retry/backoff, request budget
//! and payload sniffing.

use std::fmt;
use std::io::Read;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use flate2::read::GzDecoder;

use crate::disk_cache::{CacheWrite, CachedAsset, DiskCache};
use crate::error::{LoadError, LoadErrorKind};
use crate::hash::sha256;
use crate::remote::{
    MAX_REMOTE_ASSET_BYTES, RemoteError, RemoteErrorKind, RemoteRequest, RemoteResponse,
    RemoteSource, RemoteStatus, ThumbnailRequest,
};
use crate::uri::ThumbnailRef;
use crate::{AssetKind, ContainerFormat, container};

/// The default user agent sent by the fetch manager.
pub const DEFAULT_USER_AGENT: &str = concat!(
    "rustblox/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/freegamerskids/rustblox)"
);

/// The fixed request policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchPolicy {
    /// The `User-Agent` header.
    pub user_agent: String,
    /// Total attempts per asset, including the first.
    pub max_attempts: u32,
    /// The first retry delay; later delays double.
    pub base_backoff: Duration,
    /// The largest retry delay.
    pub max_backoff: Duration,
    /// Network requests allowed per run, including retries.
    pub request_budget: u32,
    /// The concurrency cap. The synchronous manager issues one request at a
    /// time; the cap is still part of the public policy.
    pub max_concurrency: usize,
    /// How long a cached body is fresh.
    pub ttl: Duration,
    /// The largest accepted body.
    pub max_asset_bytes: u64,
    /// The total cache capacity; zero means unlimited.
    pub max_cache_bytes: u64,
}

impl Default for FetchPolicy {
    fn default() -> Self {
        Self {
            user_agent: DEFAULT_USER_AGENT.to_owned(),
            max_attempts: 4,
            base_backoff: Duration::from_millis(500),
            max_backoff: Duration::from_secs(8),
            request_budget: 256,
            max_concurrency: 4,
            ttl: Duration::from_secs(24 * 60 * 60),
            max_asset_bytes: MAX_REMOTE_ASSET_BYTES,
            max_cache_bytes: 2 * 1024 * 1024 * 1024,
        }
    }
}

impl FetchPolicy {
    fn attempts(&self) -> u32 {
        self.max_attempts.max(1)
    }

    fn backoff(&self, attempt: u32) -> Duration {
        let exponent = attempt.saturating_sub(1).min(20);
        let factor = 1u32 << exponent;
        let delay = self.base_backoff.saturating_mul(factor);
        if delay > self.max_backoff {
            self.max_backoff
        } else {
            delay
        }
    }
}

/// A wall-clock source for cache freshness.
pub trait Clock: fmt::Debug {
    /// The current Unix time in seconds.
    fn now_unix(&self) -> u64;
}

/// A real wall clock.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_unix(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or(0)
    }
}

/// A retry delay sink.
pub trait Sleeper: fmt::Debug {
    /// Waits for `duration`.
    fn sleep(&mut self, duration: Duration);
}

/// A sleeper that really waits.
#[derive(Debug, Default, Clone, Copy)]
pub struct ThreadSleeper;

impl Sleeper for ThreadSleeper {
    fn sleep(&mut self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

/// A remotely fetched body and its origin metadata.
#[derive(Debug, Clone)]
pub struct FetchedAsset {
    /// The decompressed payload bytes.
    pub bytes: Vec<u8>,
    /// SHA-256 of `bytes`.
    pub digest: [u8; 32],
    /// The response content type, when the server sent one.
    pub content_type: Option<String>,
    /// The wire content encoding, when the server sent one.
    pub content_encoding: Option<String>,
    /// The response ETag, when the server sent one.
    pub etag: Option<String>,
    /// Unix seconds of the fetch or revalidation.
    pub fetched_at: u64,
    /// Whether the bytes came from the cache.
    pub from_cache: bool,
}

/// The fetch manager: one transport, one cache and one policy.
pub struct FetchManager {
    source: Box<dyn RemoteSource>,
    cache: DiskCache,
    policy: FetchPolicy,
    clock: Box<dyn Clock>,
    sleeper: Box<dyn Sleeper>,
    network_enabled: bool,
    budget_used: u32,
}

impl fmt::Debug for FetchManager {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FetchManager")
            .field("source", &self.source)
            .field("cache", &self.cache)
            .field("policy", &self.policy)
            .field("network_enabled", &self.network_enabled)
            .field("budget_used", &self.budget_used)
            .finish_non_exhaustive()
    }
}

impl FetchManager {
    /// Builds a manager with the system clock and sleeper.
    pub fn new(source: Box<dyn RemoteSource>, cache: DiskCache, policy: FetchPolicy) -> Self {
        Self::with_io(
            source,
            cache,
            policy,
            Box::new(SystemClock),
            Box::new(ThreadSleeper),
        )
    }

    /// Builds a manager with an injected clock and sleeper.
    pub fn with_io(
        source: Box<dyn RemoteSource>,
        cache: DiskCache,
        policy: FetchPolicy,
        clock: Box<dyn Clock>,
        sleeper: Box<dyn Sleeper>,
    ) -> Self {
        Self {
            source,
            cache,
            policy,
            clock,
            sleeper,
            network_enabled: true,
            budget_used: 0,
        }
    }

    /// Builds a manager with an injected sleeper and the system clock.
    pub fn with_sleeper(
        source: Box<dyn RemoteSource>,
        cache: DiskCache,
        policy: FetchPolicy,
        sleeper: Box<dyn Sleeper>,
    ) -> Self {
        Self::with_io(source, cache, policy, Box::new(SystemClock), sleeper)
    }

    /// The configured policy.
    pub fn policy(&self) -> &FetchPolicy {
        &self.policy
    }

    /// The underlying cache.
    pub fn cache(&self) -> &DiskCache {
        &self.cache
    }

    /// Whether network requests are allowed.
    pub fn network_enabled(&self) -> bool {
        self.network_enabled
    }

    /// Enables or disables network requests. Cache reads stay available.
    pub fn set_network_enabled(&mut self, enabled: bool) {
        self.network_enabled = enabled;
    }

    /// Network requests consumed so far.
    pub fn budget_used(&self) -> u32 {
        self.budget_used
    }

    /// Fetches a body for `asset_id`, or serves it from cache.
    ///
    /// The returned bytes have passed the expected-kind content sniffing of
    /// section 5.5.2 but have not been decoded.
    pub fn fetch(&mut self, asset_id: u64, kind: AssetKind) -> Result<FetchedAsset, LoadError> {
        let label = format!("rbxassetid://{asset_id}");
        self.fetch_target(asset_id, kind, &label, None)
    }

    /// Fetches one thumbnail image, or serves it from cache.
    ///
    /// Thumbnails share the remote policy, request budget and on-disk cache
    /// with asset bodies. The cache key is a namespaced hash of the canonical
    /// `rbxthumb://` reference, so a thumbnail never collides with an asset
    /// id and a cached image survives across runs.
    pub fn fetch_thumbnail(&mut self, thumbnail: &ThumbnailRef) -> Result<FetchedAsset, LoadError> {
        let label = thumbnail.canonical_key();
        let key = thumbnail_cache_key(&label);
        self.fetch_target(key, AssetKind::Image, &label, Some(thumbnail))
    }

    fn fetch_target(
        &mut self,
        cache_key: u64,
        kind: AssetKind,
        label: &str,
        thumbnail: Option<&ThumbnailRef>,
    ) -> Result<FetchedAsset, LoadError> {
        let now = self.clock.now_unix();
        let cached = if self.network_enabled {
            match self.cache.lookup_fresh(cache_key, now, self.policy.ttl) {
                Some(entry) => return self.validate_cached(label, kind, entry),
                None => self.cache.lookup_any(cache_key),
            }
        } else {
            match self.cache.lookup_any(cache_key) {
                Some(entry) => return self.validate_cached(label, kind, entry),
                None => return Err(fetch_disabled(label)),
            }
        };

        let mut last_error = None;
        let attempts = self.policy.attempts();
        for attempt in 1..=attempts {
            if self.budget_used >= self.policy.request_budget {
                return Err(LoadError::new(
                    LoadErrorKind::BudgetExhausted,
                    format!(
                        "{label}: request budget of {} exhausted",
                        self.policy.request_budget
                    ),
                ));
            }
            self.budget_used += 1;
            let request = RemoteRequest::new(
                cache_key,
                cached.as_ref().and_then(|entry| entry.etag.clone()),
                self.policy.user_agent.clone(),
            );
            let thumbnail_request = thumbnail.and_then(|thumbnail| {
                thumbnail.id.parse::<u64>().ok().map(|id| {
                    ThumbnailRequest::new(
                        thumbnail.thumbnail_type,
                        id,
                        thumbnail.width,
                        thumbnail.height,
                    )
                })
            });
            let response = match &thumbnail_request {
                Some(thumbnail) => self.source.fetch_thumbnail(thumbnail),
                None => self.source.fetch(&request),
            };
            match response {
                Ok(response) => match response.status {
                    RemoteStatus::Ok => {
                        if response.bytes.len() as u64 > self.policy.max_asset_bytes {
                            return Err(LoadError::new(
                                LoadErrorKind::TooLarge,
                                format!(
                                    "{label}: wire body is {} bytes, limit is {}",
                                    response.bytes.len(),
                                    self.policy.max_asset_bytes
                                ),
                            ));
                        }
                        let RemoteResponse {
                            bytes: wire,
                            content_type,
                            content_encoding,
                            etag,
                            ..
                        } = response;
                        let payload = match WireEncoding::parse(label, content_encoding.as_deref())?
                        {
                            WireEncoding::Identity => wire,
                            WireEncoding::Gzip => {
                                gunzip(label, &wire, self.policy.max_asset_bytes)?
                            }
                        };
                        validate_payload(label, kind, &payload, content_type.as_deref())?;
                        let digest = sha256(&payload);
                        let fetched_at = self.clock.now_unix();
                        let _ = self.cache.store(
                            cache_key,
                            CacheWrite {
                                bytes: &payload,
                                content_type: content_type.as_deref(),
                                content_encoding: content_encoding.as_deref(),
                                etag: etag.as_deref(),
                                fetched_at,
                            },
                            self.policy.max_cache_bytes,
                        );
                        return Ok(FetchedAsset {
                            bytes: payload,
                            digest,
                            content_type,
                            content_encoding,
                            etag,
                            fetched_at,
                            from_cache: false,
                        });
                    }
                    RemoteStatus::NotModified => {
                        let Some(entry) = cached else {
                            return Err(http_status(
                                label,
                                RemoteStatus::NotModified,
                                "no cached body to revalidate",
                            ));
                        };
                        let mut fetched = self.validate_cached(label, kind, entry)?;
                        let _ = self.cache.touch(cache_key, now);
                        fetched.fetched_at = now;
                        return Ok(fetched);
                    }
                    status if status.is_retryable() => {
                        last_error = Some(status_error(label, status));
                        if attempt == attempts {
                            break;
                        }
                        let delay = self.policy.backoff(attempt);
                        self.sleeper.sleep(delay);
                    }
                    status => {
                        if matches!(
                            status,
                            RemoteStatus::Unauthorized
                                | RemoteStatus::Forbidden
                                | RemoteStatus::NotFound
                        ) {
                            self.cache.remove(cache_key);
                        }
                        return Err(status_error(label, status));
                    }
                },
                Err(error) => {
                    let retry = error.is_retryable();
                    last_error = Some(remote_error(label, &error));
                    if !retry || attempt == attempts {
                        break;
                    }
                    let delay = self.policy.backoff(attempt);
                    self.sleeper.sleep(delay);
                }
            }
        }
        Err(last_error.unwrap_or_else(|| {
            LoadError::new(
                LoadErrorKind::Network,
                format!("{label}: no attempt was made"),
            )
        }))
    }

    /// Discards the cache entry for `asset_id`.
    pub fn discard(&mut self, asset_id: u64) {
        self.cache.remove(asset_id);
    }

    fn validate_cached(
        &self,
        label: &str,
        kind: AssetKind,
        entry: CachedAsset,
    ) -> Result<FetchedAsset, LoadError> {
        if entry.bytes.len() as u64 > self.policy.max_asset_bytes {
            return Err(LoadError::new(
                LoadErrorKind::TooLarge,
                format!(
                    "{label}: cached body is {} bytes, limit is {}",
                    entry.bytes.len(),
                    self.policy.max_asset_bytes
                ),
            ));
        }
        validate_payload(label, kind, &entry.bytes, entry.content_type.as_deref())?;
        Ok(FetchedAsset {
            bytes: entry.bytes,
            digest: entry.digest,
            content_type: entry.content_type,
            content_encoding: entry.content_encoding,
            etag: entry.etag,
            fetched_at: entry.fetched_at,
            from_cache: true,
        })
    }
}

fn fetch_disabled(label: &str) -> LoadError {
    LoadError::new(
        LoadErrorKind::FetchDisabled,
        format!("{label}: fetching is disabled and the cache has no entry"),
    )
}

fn status_error(label: &str, status: RemoteStatus) -> LoadError {
    let kind = match status {
        RemoteStatus::Unauthorized => LoadErrorKind::Unauthorized,
        RemoteStatus::Forbidden => LoadErrorKind::Forbidden,
        RemoteStatus::NotFound => LoadErrorKind::Missing,
        RemoteStatus::RateLimited => LoadErrorKind::RateLimited,
        RemoteStatus::ServerError(_) => LoadErrorKind::ServerError,
        RemoteStatus::NotModified | RemoteStatus::Ok => LoadErrorKind::HttpStatus,
        RemoteStatus::Other(_) => LoadErrorKind::HttpStatus,
    };
    LoadError::new(kind, format!("{label}: {status}"))
}

fn http_status(label: &str, status: RemoteStatus, detail: &str) -> LoadError {
    LoadError::new(
        LoadErrorKind::HttpStatus,
        format!("{label}: {status}: {detail}"),
    )
}

fn remote_error(label: &str, error: &RemoteError) -> LoadError {
    let kind = match error.kind() {
        RemoteErrorKind::TooLarge => LoadErrorKind::TooLarge,
        RemoteErrorKind::Timeout
        | RemoteErrorKind::Transport
        | RemoteErrorKind::RedirectRefused
        | RemoteErrorKind::TooManyRedirects => LoadErrorKind::Network,
    };
    LoadError::new(kind, format!("{label}: {error}"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WireEncoding {
    Identity,
    Gzip,
}

impl WireEncoding {
    fn parse(label: &str, encoding: Option<&str>) -> Result<Self, LoadError> {
        let Some(encoding) = encoding else {
            return Ok(Self::Identity);
        };
        let encoding = encoding.trim();
        if encoding.is_empty() || encoding.eq_ignore_ascii_case("identity") {
            return Ok(Self::Identity);
        }
        if encoding.eq_ignore_ascii_case("gzip") || encoding.eq_ignore_ascii_case("x-gzip") {
            return Ok(Self::Gzip);
        }
        Err(LoadError::new(
            LoadErrorKind::UnsupportedEncoding,
            format!("{label}: unsupported content encoding `{encoding}`"),
        ))
    }
}

fn gunzip(label: &str, wire: &[u8], limit: u64) -> Result<Vec<u8>, LoadError> {
    let mut payload = Vec::new();
    GzDecoder::new(wire)
        .take(limit.saturating_add(1))
        .read_to_end(&mut payload)
        .map_err(|error| {
            LoadError::new(
                LoadErrorKind::Decode,
                format!("{label}: gzip stream: {error}"),
            )
        })?;
    if payload.len() as u64 > limit {
        return Err(LoadError::new(
            LoadErrorKind::TooLarge,
            format!("{label}: decompressed body is larger than {limit} bytes"),
        ));
    }
    Ok(payload)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RemoteFormat {
    Png,
    Jpeg,
    Wav,
    Ogg,
    Flac,
    MpegAudio,
    Gltf,
    Obj,
    FileMesh,
    Rbxm,
    Rbxmx,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MediaFamily {
    Png,
    Jpeg,
    Tga,
    Wav,
    Ogg,
    Flac,
    MpegAudio,
    Gltf,
    ObjText,
    Rbxm,
    Xml,
    Other,
}

fn media_family(content_type: &str) -> Option<MediaFamily> {
    let media_type = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let family = match media_type.as_str() {
        "" | "application/octet-stream" | "binary/octet-stream" => return None,
        "image/png" => MediaFamily::Png,
        "image/jpeg" | "image/jpg" => MediaFamily::Jpeg,
        "image/tga" | "image/x-tga" => MediaFamily::Tga,
        "audio/wav" | "audio/x-wav" | "audio/wave" | "audio/vnd.wave" => MediaFamily::Wav,
        "audio/ogg" | "application/ogg" | "audio/vorbis" => MediaFamily::Ogg,
        "audio/flac" | "audio/x-flac" => MediaFamily::Flac,
        "audio/mpeg" | "audio/mp3" | "audio/mpeg3" | "audio/x-mpeg" => MediaFamily::MpegAudio,
        "model/gltf+json" | "model/gltf-binary" => MediaFamily::Gltf,
        "text/plain" => MediaFamily::ObjText,
        "model/x-rbxm" | "application/x-rbxm" => MediaFamily::Rbxm,
        "application/xml" | "text/xml" => MediaFamily::Xml,
        _ => MediaFamily::Other,
    };
    Some(family)
}

fn family_matches(family: MediaFamily, kind: AssetKind, format: RemoteFormat) -> bool {
    match family {
        MediaFamily::Png => kind == AssetKind::Image && format == RemoteFormat::Png,
        MediaFamily::Jpeg => kind == AssetKind::Image && format == RemoteFormat::Jpeg,
        MediaFamily::Tga => false,
        MediaFamily::Wav => kind == AssetKind::Audio && format == RemoteFormat::Wav,
        MediaFamily::Ogg => kind == AssetKind::Audio && format == RemoteFormat::Ogg,
        MediaFamily::Flac => kind == AssetKind::Audio && format == RemoteFormat::Flac,
        MediaFamily::MpegAudio => kind == AssetKind::Audio && format == RemoteFormat::MpegAudio,
        MediaFamily::Gltf => kind == AssetKind::Mesh && format == RemoteFormat::Gltf,
        MediaFamily::ObjText => kind == AssetKind::Mesh && format == RemoteFormat::Obj,
        MediaFamily::Rbxm => {
            matches!(kind, AssetKind::Animation | AssetKind::Model)
                && matches!(format, RemoteFormat::Rbxm | RemoteFormat::Rbxmx)
        }
        MediaFamily::Xml => {
            matches!(kind, AssetKind::Animation | AssetKind::Model) && format == RemoteFormat::Rbxmx
        }
        MediaFamily::Other => false,
    }
}

fn validate_payload(
    label: &str,
    kind: AssetKind,
    bytes: &[u8],
    content_type: Option<&str>,
) -> Result<(), LoadError> {
    if bytes.is_empty() {
        return Err(unsupported_payload(
            label,
            kind,
            "the response body is empty",
        ));
    }
    let format = classify(kind, bytes);
    let Some(content_type) = content_type else {
        return match format {
            Some(_) => Ok(()),
            None => Err(unsupported_payload(
                label,
                kind,
                "the body has no accepted signature",
            )),
        };
    };
    let family = media_family(content_type);
    let Some(format) = format else {
        return Err(unsupported_payload(
            label,
            kind,
            &format!("the body has no accepted signature for content type `{content_type}`"),
        ));
    };
    match family {
        None => Ok(()),
        Some(family) if family_matches(family, kind, format) => Ok(()),
        Some(_) => Err(unsupported_payload(
            label,
            kind,
            &format!("content type `{content_type}` contradicts the body"),
        )),
    }
}

fn unsupported_payload(label: &str, kind: AssetKind, detail: &str) -> LoadError {
    let message = if kind == AssetKind::Mesh {
        format!(
            "{label}: the response is not a supported mesh \
             (glTF/GLB, Wavefront OBJ or the Roblox .mesh FileMesh container is expected); \
             {detail}"
        )
    } else {
        format!(
            "{label}: the response is not a supported {}; {detail}",
            kind.as_str()
        )
    };
    LoadError::new(LoadErrorKind::UnsupportedFormat, message)
}

/// The on-disk cache key for a thumbnail reference.
///
/// The high bit separates the thumbnail namespace from asset ids, and the
/// reference's SHA-256 gives a stable key across runs.
fn thumbnail_cache_key(canonical: &str) -> u64 {
    let digest = sha256(canonical.as_bytes());
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&digest[..8]);
    u64::from_le_bytes(bytes) | (1 << 63)
}

fn classify(kind: AssetKind, bytes: &[u8]) -> Option<RemoteFormat> {
    match kind {
        AssetKind::Image => {
            if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
                Some(RemoteFormat::Png)
            } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
                Some(RemoteFormat::Jpeg)
            } else {
                None
            }
        }
        AssetKind::Audio => {
            if bytes.starts_with(b"OggS") {
                Some(RemoteFormat::Ogg)
            } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WAVE" {
                Some(RemoteFormat::Wav)
            } else if bytes.starts_with(b"fLaC") {
                Some(RemoteFormat::Flac)
            } else if bytes.starts_with(b"ID3")
                || (bytes.len() >= 2 && bytes[0] == 0xFF && (bytes[1] & 0xE0) == 0xE0)
            {
                Some(RemoteFormat::MpegAudio)
            } else {
                None
            }
        }
        AssetKind::Mesh => {
            if bytes.starts_with(b"glTF") || starts_with_json_object(bytes) {
                Some(RemoteFormat::Gltf)
            } else if bytes.starts_with(b"version ") {
                Some(RemoteFormat::FileMesh)
            } else if looks_like_obj(bytes) {
                Some(RemoteFormat::Obj)
            } else {
                None
            }
        }
        AssetKind::Animation | AssetKind::Model => match container::sniff(bytes) {
            Some(ContainerFormat::Binary) => Some(RemoteFormat::Rbxm),
            Some(ContainerFormat::Xml) => Some(RemoteFormat::Rbxmx),
            None => None,
        },
    }
}

fn starts_with_json_object(bytes: &[u8]) -> bool {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    text.trim_start().starts_with('{')
}

fn looks_like_obj(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    if text.contains('\0') {
        return false;
    }
    text.lines().any(|line| {
        let line = line.trim_start();
        line.starts_with("v ")
            || line.starts_with("vt ")
            || line.starts_with("vn ")
            || line.starts_with("f ")
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use crate::uri::ThumbnailType;

    use super::*;

    #[test]
    fn backoff_doubles_and_caps() {
        let policy = FetchPolicy::default();
        assert_eq!(policy.backoff(1), Duration::from_millis(500));
        assert_eq!(policy.backoff(2), Duration::from_secs(1));
        assert_eq!(policy.backoff(3), Duration::from_secs(2));
        assert_eq!(policy.backoff(4), Duration::from_secs(4));
        assert_eq!(policy.backoff(5), Duration::from_secs(8));
        assert_eq!(policy.backoff(9), Duration::from_secs(8));
    }

    #[test]
    fn classify_matches_the_accepted_formats() {
        assert_eq!(
            classify(AssetKind::Image, b"\x89PNG\r\n\x1a\nrest"),
            Some(RemoteFormat::Png)
        );
        assert_eq!(
            classify(AssetKind::Image, b"\xff\xd8\xffrest"),
            Some(RemoteFormat::Jpeg)
        );
        assert_eq!(
            classify(AssetKind::Audio, b"OggSrest"),
            Some(RemoteFormat::Ogg)
        );
        assert!(classify(AssetKind::Mesh, b"glTFrest").is_some());
        assert!(classify(AssetKind::Mesh, b"v 0 0 0\nf 1 1 1\n").is_some());
        assert_eq!(
            classify(AssetKind::Mesh, b"version 1.00\nrest"),
            Some(RemoteFormat::FileMesh)
        );
        assert!(classify(AssetKind::Mesh, b"\x04\x00\x00\x00binary").is_none());
        assert!(classify(AssetKind::Model, b"<roblox!rest").is_some());
    }

    #[test]
    fn content_type_contradictions_are_rejected() {
        let png = RemoteResponse::ok(b"\x89PNG\r\n\x1a\nrest".to_vec(), "image/jpeg");
        let error = validate_payload(
            "rbxassetid://1",
            AssetKind::Image,
            &png.bytes,
            png.content_type.as_deref(),
        )
        .unwrap_err();
        assert_eq!(error.kind(), LoadErrorKind::UnsupportedFormat);

        let html = RemoteResponse::ok(b"<html>".to_vec(), "text/html");
        let error = validate_payload(
            "rbxassetid://1",
            AssetKind::Image,
            &html.bytes,
            html.content_type.as_deref(),
        )
        .unwrap_err();
        assert_eq!(error.kind(), LoadErrorKind::UnsupportedFormat);

        let mesh = RemoteResponse::ok(
            b"\x04\x00\x00\x00binary".to_vec(),
            "application/octet-stream",
        );
        let error = validate_payload(
            "rbxassetid://9",
            AssetKind::Mesh,
            &mesh.bytes,
            mesh.content_type.as_deref(),
        )
        .unwrap_err();
        assert_eq!(error.kind(), LoadErrorKind::UnsupportedFormat);
        assert!(error.detail().contains("rbxassetid://9"));
        assert!(error.detail().contains(".mesh"));
    }

    #[derive(Debug)]
    struct FixedClock;

    impl Clock for FixedClock {
        fn now_unix(&self) -> u64 {
            1_000
        }
    }

    #[derive(Debug)]
    struct NoSleep;

    impl Sleeper for NoSleep {
        fn sleep(&mut self, _duration: Duration) {}
    }

    /// One recorded thumbnail request: type, id, width, height.
    type ThumbnailCall = (ThumbnailType, u64, u32, u32);

    #[derive(Debug)]
    struct ThumbSource {
        requests: Rc<RefCell<Vec<ThumbnailCall>>>,
    }

    impl RemoteSource for ThumbSource {
        fn fetch(&self, request: &RemoteRequest) -> Result<RemoteResponse, RemoteError> {
            assert!(
                request.thumbnail().is_none(),
                "the manager must use fetch_thumbnail"
            );
            Ok(RemoteResponse::ok(
                b"\x89PNG\r\n\x1a\nasset".to_vec(),
                "image/png",
            ))
        }

        fn fetch_thumbnail(
            &self,
            request: &ThumbnailRequest,
        ) -> Result<RemoteResponse, RemoteError> {
            self.requests.borrow_mut().push((
                request.thumbnail_type(),
                request.id(),
                request.width(),
                request.height(),
            ));
            Ok(RemoteResponse::ok(
                b"\x89PNG\r\n\x1a\nthumb".to_vec(),
                "image/png",
            ))
        }
    }

    #[test]
    fn thumbnails_use_the_shared_remote_cache() {
        let directory = crate::test_support::TempDir::new("fetch-thumb");
        let cache = DiskCache::open(directory.path().join("cache"), true).unwrap();
        let requests = Rc::new(RefCell::new(Vec::new()));
        let source = ThumbSource {
            requests: Rc::clone(&requests),
        };
        let mut manager = FetchManager::with_io(
            Box::new(source),
            cache,
            FetchPolicy {
                max_attempts: 1,
                ..FetchPolicy::default()
            },
            Box::new(FixedClock),
            Box::new(NoSleep),
        );
        let reference = ThumbnailRef {
            thumbnail_type: ThumbnailType::AvatarHeadShot,
            id: "123".to_owned(),
            width: 150,
            height: 150,
        };
        let first = manager.fetch_thumbnail(&reference).expect("thumbnail");
        assert!(!first.from_cache);
        assert_eq!(requests.borrow().len(), 1);
        assert_eq!(
            requests.borrow()[0],
            (ThumbnailType::AvatarHeadShot, 123, 150, 150)
        );

        // A second request inside the TTL is served from the disk cache and
        // does not consume the transport.
        let again = manager.fetch_thumbnail(&reference).expect("cached");
        assert!(again.from_cache);
        assert_eq!(again.digest, first.digest);
        assert_eq!(requests.borrow().len(), 1);

        // The cache key is namespaced away from asset ids, so the same id as
        // a thumbnail and as an asset are separate entries.
        let asset = manager.fetch(123, AssetKind::Image).expect("asset");
        assert!(!asset.from_cache);
        assert_ne!(asset.digest, first.digest);
        assert_eq!(requests.borrow().len(), 1);
    }
}
