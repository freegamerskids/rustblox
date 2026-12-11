//! Remote-source policy, cache and precedence tests.
//!
//! Every transport is a scripted fake and every asset is synthetic. No test
//! opens a socket or reads a Roblox asset.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use flate2::Compression;
use flate2::write::GzEncoder;
use rbx_assets::{
    AssetFetchStatus, AssetKind, CacheWrite, Clock, ContentProvider, ContentStore, DiskCache,
    FetchManager, FetchPolicy, LoadErrorKind, RemoteError, RemoteErrorKind, RemoteRequest,
    RemoteResponse, RemoteSource, RemoteStatus, Sleeper,
};
use sha2::{Digest, Sha256};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rbx-assets-remote-{label}-{}-{sequence}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("temporary directory");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn write(&self, relative: &str, bytes: &[u8]) {
        let path = self.path.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("temporary parent");
        }
        std::fs::write(path, bytes).expect("temporary file");
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn png(pixel: [u8; 4], width: u32, height: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(Cursor::new(&mut bytes), width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("png header");
        let rgba: Vec<u8> = pixel
            .iter()
            .copied()
            .cycle()
            .take((width * height * 4) as usize)
            .collect();
        writer.write_image_data(&rgba).expect("png data");
    }
    bytes
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A synthetic version 1.01 one-triangle FileMesh, built from the spec text
/// form. Positions are (0,0,0), (1,0,0), (0,1,0).
fn filemesh_triangle() -> Vec<u8> {
    let mut bytes = b"version 1.01\n1\n".to_vec();
    bytes.extend_from_slice(b"[0,0,0][0,0,1][0,0,0][1,0,0][0,0,1][1,0,0][0,1,0][0,0,1][0,1,0]");
    bytes
}

fn sha256(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(bytes).expect("gzip data");
    encoder.finish().expect("gzip trailer")
}

#[derive(Debug, Default, Clone)]
struct FakeState {
    responses: VecDeque<Result<RemoteResponse, RemoteError>>,
    requests: Vec<RemoteRequest>,
}

#[derive(Debug, Default, Clone)]
struct FakeSource {
    state: Rc<RefCell<FakeState>>,
}

impl FakeSource {
    fn new(responses: Vec<Result<RemoteResponse, RemoteError>>) -> Self {
        Self {
            state: Rc::new(RefCell::new(FakeState {
                responses: responses.into(),
                requests: Vec::new(),
            })),
        }
    }

    fn requests(&self) -> Vec<RemoteRequest> {
        self.state.borrow().requests.clone()
    }

    fn request_count(&self) -> usize {
        self.state.borrow().requests.len()
    }
}

impl RemoteSource for FakeSource {
    fn fetch(&self, request: &RemoteRequest) -> Result<RemoteResponse, RemoteError> {
        let mut state = self.state.borrow_mut();
        state.requests.push(request.clone());
        state.responses.pop_front().unwrap_or_else(|| {
            panic!(
                "fake transport ran out of responses for asset {}",
                request.asset_id()
            )
        })
    }
}

#[derive(Debug, Clone)]
struct FixedClock(Rc<Cell<u64>>);

impl Clock for FixedClock {
    fn now_unix(&self) -> u64 {
        self.0.get()
    }
}

#[derive(Debug, Clone)]
struct RecordingSleeper(Rc<RefCell<Vec<Duration>>>);

impl Sleeper for RecordingSleeper {
    fn sleep(&mut self, duration: Duration) {
        self.0.borrow_mut().push(duration);
    }
}

struct Harness {
    source: FakeSource,
    clock: Rc<Cell<u64>>,
    sleeps: Rc<RefCell<Vec<Duration>>>,
    cache_root: PathBuf,
    policy: FetchPolicy,
}

impl Harness {
    fn new(label: &str, responses: Vec<Result<RemoteResponse, RemoteError>>) -> (Self, TempDir) {
        let directory = TempDir::new(label);
        let harness = Self {
            source: FakeSource::new(responses),
            clock: Rc::new(Cell::new(1_000)),
            sleeps: Rc::new(RefCell::new(Vec::new())),
            cache_root: directory.path().join("cache"),
            policy: FetchPolicy::default(),
        };
        (harness, directory)
    }

    fn manager(&self) -> FetchManager {
        let cache = DiskCache::open(&self.cache_root, true).expect("cache");
        FetchManager::with_io(
            Box::new(self.source.clone()),
            cache,
            self.policy.clone(),
            Box::new(FixedClock(Rc::clone(&self.clock))),
            Box::new(RecordingSleeper(Rc::clone(&self.sleeps))),
        )
    }

    fn sleeps(&self) -> Vec<Duration> {
        self.sleeps.borrow().clone()
    }
}

#[test]
fn cache_round_trip_avoids_a_second_request() {
    let directory = TempDir::new("round-trip");
    let image = png([10, 20, 30, 40], 2, 2);
    let source = FakeSource::new(vec![Ok(
        RemoteResponse::ok(image.clone(), "image/png").with_etag("\"v1\"")
    )]);
    let cache = DiskCache::open(directory.path().join("cache"), true).unwrap();
    let mut manager = FetchManager::new(Box::new(source.clone()), cache, FetchPolicy::default());

    let first = manager.fetch(100, AssetKind::Image).expect("first fetch");
    assert!(!first.from_cache);
    assert_eq!(first.bytes, image);
    assert_eq!(first.content_type.as_deref(), Some("image/png"));
    assert_eq!(first.etag.as_deref(), Some("\"v1\""));
    assert_eq!(source.request_count(), 1);

    let cache = DiskCache::open(directory.path().join("cache"), true).unwrap();
    let entry = cache.lookup_any(100).expect("cached entry");
    assert_eq!(entry.bytes, image);
    assert_eq!(entry.content_type.as_deref(), Some("image/png"));
    assert_eq!(entry.etag.as_deref(), Some("\"v1\""));

    let panicking = FakeSource::new(Vec::new());
    let mut manager = FetchManager::new(
        Box::new(panicking.clone()),
        DiskCache::open(directory.path().join("cache"), true).unwrap(),
        FetchPolicy::default(),
    );
    let second = manager.fetch(100, AssetKind::Image).expect("cache hit");
    assert!(second.from_cache);
    assert_eq!(second.bytes, image);
    assert_eq!(panicking.request_count(), 0);
}

#[test]
fn backoff_retries_rate_limits_then_succeeds() {
    let image = png([1, 2, 3, 255], 1, 1);
    let (harness, _directory) = Harness::new(
        "backoff",
        vec![
            Ok(RemoteResponse::status(RemoteStatus::RateLimited)),
            Ok(RemoteResponse::status(RemoteStatus::RateLimited)),
            Ok(RemoteResponse::ok(image.clone(), "image/png")),
        ],
    );
    let mut manager = harness.manager();
    let fetched = manager
        .fetch(7, AssetKind::Image)
        .expect("eventual success");
    assert_eq!(fetched.bytes, image);
    assert_eq!(harness.source.request_count(), 3);
    assert_eq!(
        harness.sleeps(),
        vec![Duration::from_millis(500), Duration::from_secs(1)]
    );
    assert_eq!(manager.budget_used(), 3);
}

#[test]
fn server_errors_exhaust_the_attempt_schedule() {
    let (harness, _directory) = Harness::new(
        "server-error",
        vec![
            Ok(RemoteResponse::status(RemoteStatus::ServerError(503))),
            Ok(RemoteResponse::status(RemoteStatus::ServerError(500))),
            Ok(RemoteResponse::status(RemoteStatus::ServerError(502))),
            Ok(RemoteResponse::status(RemoteStatus::ServerError(504))),
        ],
    );
    let mut manager = harness.manager();
    let error = manager.fetch(9, AssetKind::Image).unwrap_err();
    assert_eq!(error.kind(), LoadErrorKind::ServerError);
    assert_eq!(harness.source.request_count(), 4);
    assert_eq!(
        harness.sleeps(),
        vec![
            Duration::from_millis(500),
            Duration::from_secs(1),
            Duration::from_secs(2)
        ]
    );
    assert!(manager.cache().is_empty());
}

#[test]
fn budget_exhaustion_stops_before_the_next_request() {
    let (mut harness, _directory) = Harness::new(
        "budget",
        vec![
            Ok(RemoteResponse::status(RemoteStatus::ServerError(500))),
            Ok(RemoteResponse::status(RemoteStatus::ServerError(500))),
            Ok(RemoteResponse::ok(png([0, 0, 0, 255], 1, 1), "image/png")),
        ],
    );
    harness.policy.request_budget = 2;
    let mut manager = harness.manager();
    let error = manager.fetch(3, AssetKind::Image).unwrap_err();
    assert_eq!(error.kind(), LoadErrorKind::BudgetExhausted);
    assert_eq!(harness.source.request_count(), 2);
    assert_eq!(
        harness.sleeps(),
        vec![Duration::from_millis(500), Duration::from_secs(1)]
    );
}

#[test]
fn terminal_statuses_are_not_retried_or_cached() {
    for (status, expected) in [
        (RemoteStatus::Unauthorized, LoadErrorKind::Unauthorized),
        (RemoteStatus::Forbidden, LoadErrorKind::Forbidden),
        (RemoteStatus::NotFound, LoadErrorKind::Missing),
    ] {
        let (harness, _directory) =
            Harness::new("terminal", vec![Ok(RemoteResponse::status(status))]);
        let mut manager = harness.manager();
        let error = manager.fetch(1, AssetKind::Image).unwrap_err();
        assert_eq!(error.kind(), expected, "status {status}");
        assert_eq!(harness.source.request_count(), 1);
        assert!(harness.sleeps().is_empty());
        assert!(manager.cache().is_empty());
    }
}

#[test]
fn stale_cache_revalidates_with_an_etag_and_304_refreshes_it() {
    let directory = TempDir::new("revalidate");
    let image = png([4, 5, 6, 255], 1, 1);
    let cache = DiskCache::open(directory.path().join("cache"), true).unwrap();
    cache
        .store(
            11,
            CacheWrite {
                bytes: &image,
                content_type: Some("image/png"),
                content_encoding: None,
                etag: Some("\"abc\""),
                fetched_at: 0,
            },
            0,
        )
        .unwrap();

    let source = FakeSource::new(vec![Ok(RemoteResponse::status(RemoteStatus::NotModified))]);
    let clock = Rc::new(Cell::new(24 * 60 * 60 + 1));
    let sleeps = Rc::new(RefCell::new(Vec::new()));
    let mut manager = FetchManager::with_io(
        Box::new(source.clone()),
        DiskCache::open(directory.path().join("cache"), true).unwrap(),
        FetchPolicy::default(),
        Box::new(FixedClock(Rc::clone(&clock))),
        Box::new(RecordingSleeper(Rc::clone(&sleeps))),
    );
    let fetched = manager.fetch(11, AssetKind::Image).expect("304");
    assert!(fetched.from_cache);
    assert_eq!(fetched.bytes, image);
    assert_eq!(fetched.fetched_at, clock.get());
    let requests = source.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].if_none_match(), Some("\"abc\""));
    let entry = manager.cache().lookup_any(11).expect("entry");
    assert_eq!(entry.fetched_at, clock.get());
    assert!(sleeps.borrow().is_empty());
}

#[test]
fn stale_cache_403_removes_the_entry() {
    let directory = TempDir::new("stale-403");
    let image = png([0, 0, 0, 255], 1, 1);
    let cache = DiskCache::open(directory.path().join("cache"), true).unwrap();
    cache
        .store(
            12,
            CacheWrite {
                bytes: &image,
                content_type: Some("image/png"),
                content_encoding: None,
                etag: None,
                fetched_at: 0,
            },
            0,
        )
        .unwrap();
    let source = FakeSource::new(vec![Ok(RemoteResponse::status(RemoteStatus::Forbidden))]);
    let clock = Rc::new(Cell::new(24 * 60 * 60 + 1));
    let mut manager = FetchManager::with_io(
        Box::new(source),
        DiskCache::open(directory.path().join("cache"), true).unwrap(),
        FetchPolicy::default(),
        Box::new(FixedClock(clock)),
        Box::new(RecordingSleeper(Rc::new(RefCell::new(Vec::new())))),
    );
    let error = manager.fetch(12, AssetKind::Image).unwrap_err();
    assert_eq!(error.kind(), LoadErrorKind::Forbidden);
    assert!(manager.cache().lookup_any(12).is_none());
}

#[test]
fn offline_mode_uses_stale_cache_and_reports_fetch_disabled_on_a_miss() {
    let directory = TempDir::new("offline");
    let image = png([9, 8, 7, 255], 1, 1);
    let cache = DiskCache::open(directory.path().join("cache"), true).unwrap();
    cache
        .store(
            13,
            CacheWrite {
                bytes: &image,
                content_type: Some("image/png"),
                content_encoding: None,
                etag: None,
                fetched_at: 0,
            },
            0,
        )
        .unwrap();
    let source = FakeSource::new(Vec::new());
    let mut manager = FetchManager::with_io(
        Box::new(source.clone()),
        DiskCache::open(directory.path().join("cache"), true).unwrap(),
        FetchPolicy::default(),
        Box::new(FixedClock(Rc::new(Cell::new(u64::MAX)))),
        Box::new(RecordingSleeper(Rc::new(RefCell::new(Vec::new())))),
    );
    manager.set_network_enabled(false);
    let fetched = manager.fetch(13, AssetKind::Image).expect("stale cache");
    assert_eq!(fetched.bytes, image);
    assert_eq!(source.request_count(), 0);

    let error = manager.fetch(14, AssetKind::Image).unwrap_err();
    assert_eq!(error.kind(), LoadErrorKind::FetchDisabled);
    assert_eq!(source.request_count(), 0);
}

#[test]
fn derived_mesh_failures_name_the_asset_and_expected_containers() {
    let (harness, _directory) = Harness::new(
        "mesh",
        vec![Ok(RemoteResponse::ok(
            b"\x04\x00\x00\x00proprietary".to_vec(),
            "application/octet-stream",
        ))],
    );
    let mut manager = harness.manager();
    let error = manager.fetch(4242, AssetKind::Mesh).unwrap_err();
    assert_eq!(error.kind(), LoadErrorKind::UnsupportedFormat);
    assert!(error.detail().contains("rbxassetid://4242"));
    assert!(error.detail().contains(".mesh"));
}

#[test]
fn fetched_filemesh_body_decodes_with_expected_bounds() {
    let mesh = filemesh_triangle();
    let (harness, directory) = Harness::new(
        "filemesh",
        vec![Ok(RemoteResponse::ok(
            mesh.clone(),
            "application/octet-stream",
        ))],
    );
    let store = ContentStore::new(
        directory.path().join("content"),
        directory.path().join("project"),
    )
    .expect("store");
    let mut provider = ContentProvider::with_remote(store, harness.manager());
    let artifact = provider
        .load_sync("rbxassetid://4242", AssetKind::Mesh)
        .expect("FileMesh load");
    let decoded = artifact.as_mesh().expect("mesh artifact");
    assert_eq!(decoded.vertex_count(), 3);
    assert_eq!(decoded.triangle_count(), 1);
    let bounds = decoded.bounds();
    assert_eq!([bounds.min.x, bounds.min.y, bounds.min.z], [0.0, 0.0, 0.0]);
    assert_eq!([bounds.max.x, bounds.max.y, bounds.max.z], [1.0, 1.0, 0.0]);
    assert_eq!(artifact.kind(), AssetKind::Mesh);
    assert_eq!(
        provider.status("rbxassetid://4242"),
        AssetFetchStatus::Success
    );
    assert!(provider.failure("rbxassetid://4242").is_none());
    assert_eq!(harness.source.request_count(), 1);
}

#[test]
fn content_type_contradictions_are_rejected() {
    let (harness, _directory) = Harness::new(
        "content-type",
        vec![Ok(RemoteResponse::ok(
            png([1, 1, 1, 255], 1, 1),
            "image/jpeg",
        ))],
    );
    let mut manager = harness.manager();
    let error = manager.fetch(5, AssetKind::Image).unwrap_err();
    assert_eq!(error.kind(), LoadErrorKind::UnsupportedFormat);
}

#[test]
fn transport_failures_are_retried_then_reported_as_network() {
    let (harness, _directory) = Harness::new(
        "transport",
        vec![
            Err(RemoteError::new(RemoteErrorKind::Timeout, "timed out")),
            Err(RemoteError::new(
                RemoteErrorKind::Transport,
                "connection reset",
            )),
            Err(RemoteError::new(
                RemoteErrorKind::Transport,
                "connection reset",
            )),
            Err(RemoteError::new(
                RemoteErrorKind::Transport,
                "connection reset",
            )),
        ],
    );
    let mut manager = harness.manager();
    let error = manager.fetch(2, AssetKind::Image).unwrap_err();
    assert_eq!(error.kind(), LoadErrorKind::Network);
    assert_eq!(harness.source.request_count(), 4);
}

fn manifest(directory: &TempDir, id: &str, bytes: &[u8]) {
    let text = format!(
        "{{\"version\":1,\"entries\":[{{\"id\":\"{id}\",\"kind\":\"image\",\"path\":\"files/a.png\",\"sha256\":\"{}\",\"size\":{}}}]}}",
        sha256(bytes),
        bytes.len()
    );
    directory.write("content/files/a.png", bytes);
    directory.write("content/manifest.json", text.as_bytes());
}

#[test]
fn content_directory_wins_over_cache_and_network() {
    let directory = TempDir::new("precedence");
    let local = png([200, 100, 50, 255], 3, 2);
    manifest(&directory, "rbxassetid://100", &local);
    let cache_dir = directory.path().join("cache");
    let cache = DiskCache::open(&cache_dir, true).unwrap();
    let remote = png([1, 2, 3, 255], 1, 1);
    cache
        .store(
            100,
            CacheWrite {
                bytes: &remote,
                content_type: Some("image/png"),
                content_encoding: None,
                etag: None,
                fetched_at: 1_000,
            },
            0,
        )
        .unwrap();

    let source = FakeSource::new(vec![Ok(RemoteResponse::ok(remote, "image/png"))]);
    let manager = FetchManager::new(
        Box::new(source.clone()),
        DiskCache::open(&cache_dir, true).unwrap(),
        FetchPolicy::default(),
    );
    let store = ContentStore::new(directory.path().join("content"), directory.path()).unwrap();
    let mut provider = ContentProvider::with_remote(store, manager);
    let artifact = provider
        .load_sync("rbxassetid://100", AssetKind::Image)
        .unwrap();
    let image = artifact.as_image().unwrap();
    assert_eq!((image.width(), image.height()), (3, 2));
    assert_eq!(source.request_count(), 0);
}

#[test]
fn content_directory_hash_failures_do_not_fall_through() {
    let directory = TempDir::new("hash-precedence");
    let local = png([1, 1, 1, 255], 2, 2);
    directory.write("content/files/a.png", &local);
    let text = format!(
        "{{\"version\":1,\"entries\":[{{\"id\":\"rbxassetid://200\",\"kind\":\"image\",\"path\":\"files/a.png\",\"sha256\":\"{}\"}}]}}",
        "00".repeat(32)
    );
    directory.write("content/manifest.json", text.as_bytes());
    let source = FakeSource::new(vec![Ok(RemoteResponse::ok(
        png([2, 2, 2, 255], 1, 1),
        "image/png",
    ))]);
    let manager = FetchManager::new(
        Box::new(source.clone()),
        DiskCache::open(directory.path().join("cache"), true).unwrap(),
        FetchPolicy::default(),
    );
    let store = ContentStore::new(directory.path().join("content"), directory.path()).unwrap();
    let mut provider = ContentProvider::with_remote(store, manager);
    let error = provider
        .load_sync("rbxassetid://200", AssetKind::Image)
        .unwrap_err();
    assert_eq!(error.kind(), LoadErrorKind::HashMismatch);
    assert_eq!(source.request_count(), 0);
}

#[test]
fn provider_fetches_and_then_serves_the_disk_cache() {
    let directory = TempDir::new("provider-cache");
    let image = png([10, 20, 30, 40], 1, 1);
    let source = FakeSource::new(vec![Ok(RemoteResponse::ok(image.clone(), "image/png"))]);
    let manager = FetchManager::new(
        Box::new(source.clone()),
        DiskCache::open(directory.path().join("cache"), true).unwrap(),
        FetchPolicy::default(),
    );
    let store = ContentStore::without_content(directory.path());
    let mut provider = ContentProvider::with_remote(store, manager);
    let artifact = provider
        .load_sync("rbxassetid://300", AssetKind::Image)
        .unwrap();
    let decoded = artifact.as_image().unwrap();
    assert_eq!(decoded.rgba(), [10, 20, 30, 40]);
    assert_eq!(source.request_count(), 1);

    let second = FakeSource::new(Vec::new());
    let manager = FetchManager::new(
        Box::new(second.clone()),
        DiskCache::open(directory.path().join("cache"), true).unwrap(),
        FetchPolicy::default(),
    );
    let store = ContentStore::without_content(directory.path());
    let mut provider = ContentProvider::with_remote(store, manager);
    let artifact = provider
        .load_sync("rbxassetid://300", AssetKind::Image)
        .unwrap();
    assert_eq!(artifact.as_image().unwrap().rgba(), [10, 20, 30, 40]);
    assert_eq!(second.request_count(), 0);
}

#[test]
fn remote_failure_events_carry_the_reason_category() {
    let directory = TempDir::new("events");
    let source = FakeSource::new(vec![Ok(RemoteResponse::status(RemoteStatus::Forbidden))]);
    let manager = FetchManager::new(
        Box::new(source),
        DiskCache::open(directory.path().join("cache"), true).unwrap(),
        FetchPolicy::default(),
    );
    let store = ContentStore::without_content(directory.path());
    let mut provider = ContentProvider::with_remote(store, manager);
    provider.request("rbxassetid://403", AssetKind::Image);
    let events = provider.step();
    assert!(events.iter().any(|event| matches!(
        event,
        rbx_assets::ProviderEvent::AssetFetchFailed {
            reason: LoadErrorKind::Forbidden,
            ..
        }
    )));
    assert_eq!(provider.request_queue_size(), 0);
}

#[test]
fn gzip_encoded_filemesh_is_inflated_decoded_and_cached() {
    let directory = TempDir::new("gzip-filemesh");
    let filemesh = filemesh_triangle();
    let wire = gzip(&filemesh);
    let source = FakeSource::new(vec![Ok(RemoteResponse::ok(
        wire.clone(),
        "binary/octet-stream",
    )
    .with_content_encoding("gzip"))]);
    let cache_dir = directory.path().join("cache");
    let mut manager = FetchManager::new(
        Box::new(source.clone()),
        DiskCache::open(&cache_dir, true).unwrap(),
        FetchPolicy::default(),
    );
    let fetched = manager.fetch(1086413449, AssetKind::Mesh).unwrap();
    assert!(!fetched.from_cache);
    assert_eq!(fetched.bytes, filemesh);
    assert_eq!(fetched.content_encoding.as_deref(), Some("gzip"));
    assert_eq!(
        manager.cache().body_path(1086413449),
        cache_dir.join("v1/1086413449/body.bin")
    );
    let entry = manager.cache().lookup_any(1086413449).expect("cache entry");
    assert_eq!(entry.bytes, filemesh);
    assert_eq!(entry.content_encoding.as_deref(), Some("gzip"));
    assert_eq!(entry.content_type.as_deref(), Some("binary/octet-stream"));
    assert_eq!(
        std::fs::read(manager.cache().body_path(1086413449)).unwrap(),
        filemesh
    );

    let panicking = FakeSource::new(Vec::new());
    let manager = FetchManager::new(
        Box::new(panicking),
        DiskCache::open(&cache_dir, true).unwrap(),
        FetchPolicy::default(),
    );
    let mut provider =
        ContentProvider::with_remote(ContentStore::without_content(directory.path()), manager);
    let artifact = provider
        .load_sync("rbxassetid://1086413449", AssetKind::Mesh)
        .expect("cached FileMesh");
    let mesh = artifact.as_mesh().unwrap();
    let extent = mesh.extent();
    assert!(extent.x > 0.0 && extent.y > 0.0, "extent {extent:?}");
    assert!(mesh.vertex_count() >= 3);
    assert!(mesh.triangle_count() >= 1);
}

#[test]
fn gzip_magic_without_content_encoding_is_not_inflated() {
    let (harness, _directory) = Harness::new(
        "gzip-no-header",
        vec![Ok(RemoteResponse::ok(
            gzip(&png([1, 2, 3, 255], 1, 1)),
            "image/png",
        ))],
    );
    let mut manager = harness.manager();
    let error = manager.fetch(20, AssetKind::Image).unwrap_err();
    assert_eq!(error.kind(), LoadErrorKind::UnsupportedFormat);
    assert!(manager.cache().is_empty());
}

#[test]
fn gzip_encoding_with_a_wrong_magic_is_a_decode_failure() {
    let (harness, _directory) = Harness::new(
        "gzip-wrong-magic",
        vec![Ok(RemoteResponse::ok(
            b"not a gzip stream".to_vec(),
            "image/png",
        )
        .with_content_encoding("gzip"))],
    );
    let mut manager = harness.manager();
    let error = manager.fetch(21, AssetKind::Image).unwrap_err();
    assert_eq!(error.kind(), LoadErrorKind::Decode);
    assert!(manager.cache().is_empty());
}

#[test]
fn unknown_content_encoding_is_a_typed_failure() {
    let (harness, _directory) = Harness::new(
        "encoding-unknown",
        vec![Ok(RemoteResponse::ok(
            png([1, 2, 3, 255], 1, 1),
            "image/png",
        )
        .with_content_encoding("br"))],
    );
    let mut manager = harness.manager();
    let error = manager.fetch(22, AssetKind::Image).unwrap_err();
    assert_eq!(error.kind(), LoadErrorKind::UnsupportedEncoding);
    assert!(manager.cache().is_empty());

    let (harness, _directory) = Harness::new(
        "encoding-list",
        vec![Ok(RemoteResponse::ok(
            png([1, 2, 3, 255], 1, 1),
            "image/png",
        )
        .with_content_encoding("gzip, br"))],
    );
    let mut manager = harness.manager();
    let error = manager.fetch(23, AssetKind::Image).unwrap_err();
    assert_eq!(error.kind(), LoadErrorKind::UnsupportedEncoding);
}

#[test]
fn gzip_decompression_bomb_stops_at_the_policy_cap() {
    let directory = TempDir::new("gzip-bomb");
    let policy = FetchPolicy {
        max_asset_bytes: 4_096,
        ..FetchPolicy::default()
    };
    let bomb = vec![0u8; 8_192];
    let wire = gzip(&bomb);
    assert!(wire.len() < 4_096, "the wire body must fit the cap");
    let source = FakeSource::new(vec![Ok(
        RemoteResponse::ok(wire, "image/png").with_content_encoding("gzip")
    )]);
    let mut manager = FetchManager::new(
        Box::new(source),
        DiskCache::open(directory.path().join("cache"), true).unwrap(),
        policy,
    );
    let error = manager.fetch(24, AssetKind::Image).unwrap_err();
    assert_eq!(error.kind(), LoadErrorKind::TooLarge);
    assert!(error.detail().contains("decompressed"));
    assert!(manager.cache().is_empty());
}

#[test]
fn compressed_wire_body_over_the_cap_fails_before_inflation() {
    let directory = TempDir::new("gzip-wire-cap");
    let policy = FetchPolicy {
        max_asset_bytes: 32,
        ..FetchPolicy::default()
    };
    let payload: Vec<u8> = (0..60u8).map(|index| index.wrapping_mul(37)).collect();
    let wire = gzip(&payload);
    assert!(wire.len() > 32, "the wire body must exceed the cap");
    let source = FakeSource::new(vec![Ok(
        RemoteResponse::ok(wire, "image/png").with_content_encoding("gzip")
    )]);
    let mut manager = FetchManager::new(
        Box::new(source),
        DiskCache::open(directory.path().join("cache"), true).unwrap(),
        policy,
    );
    let error = manager.fetch(25, AssetKind::Image).unwrap_err();
    assert_eq!(error.kind(), LoadErrorKind::TooLarge);
    assert!(error.detail().contains("wire"));
    assert!(manager.cache().is_empty());
}
