//! Player-level remote content wiring tests.
//!
//! The transport and sleeper are injected; every fixture is synthetic and no
//! test opens a socket.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use player::engine::{ContentConfig, ContentHost, RemoteConfig};
use rbx_assets::{
    AssetKind, CacheWrite, DiskCache, FetchPolicy, LoadErrorKind, RemoteError, RemoteRequest,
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
            "rustblox-assets-remote-{label}-{}-{sequence}",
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

fn sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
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
struct RecordingSleeper(Rc<RefCell<Vec<Duration>>>);

impl Sleeper for RecordingSleeper {
    fn sleep(&mut self, duration: Duration) {
        self.0.borrow_mut().push(duration);
    }
}

fn remote_config(cache_dir: impl Into<PathBuf>, policy: FetchPolicy) -> RemoteConfig {
    RemoteConfig::new(true, cache_dir).with_policy(policy)
}

fn host(
    config: &ContentConfig,
    source: FakeSource,
    sleeps: Rc<RefCell<Vec<Duration>>>,
) -> ContentHost {
    ContentHost::with_remote_source_and_sleeper(
        config,
        Box::new(source),
        Box::new(RecordingSleeper(sleeps)),
    )
    .expect("content host")
}

#[test]
fn cache_miss_fetches_and_a_second_host_hits_the_cache() {
    let directory = TempDir::new("cache");
    let image = png([10, 20, 30, 40], 1, 1);
    let cache_dir = directory.path().join("cache");
    let config = ContentConfig::empty(directory.path())
        .with_remote(remote_config(&cache_dir, FetchPolicy::default()));

    let source = FakeSource::new(vec![Ok(RemoteResponse::ok(image.clone(), "image/png"))]);
    let mut first = host(&config, source.clone(), Rc::new(RefCell::new(Vec::new())));
    let artifact = first
        .provider()
        .load_sync("rbxassetid://100", AssetKind::Image)
        .expect("first fetch");
    assert_eq!(artifact.as_image().unwrap().rgba(), [10, 20, 30, 40]);
    assert_eq!(source.request_count(), 1);

    let second_source = FakeSource::default();
    let mut second = host(
        &config,
        second_source.clone(),
        Rc::new(RefCell::new(Vec::new())),
    );
    let artifact = second
        .provider()
        .load_sync("rbxassetid://100", AssetKind::Image)
        .expect("cache hit");
    assert_eq!(artifact.as_image().unwrap().rgba(), [10, 20, 30, 40]);
    assert_eq!(second_source.request_count(), 0);
}

#[test]
fn backoff_between_retries_is_recorded() {
    let directory = TempDir::new("backoff");
    let image = png([1, 2, 3, 255], 1, 1);
    let policy = FetchPolicy {
        max_attempts: 2,
        base_backoff: Duration::from_millis(5),
        ..FetchPolicy::default()
    };
    let config = ContentConfig::empty(directory.path())
        .with_remote(remote_config(directory.path().join("cache"), policy));
    let source = FakeSource::new(vec![
        Ok(RemoteResponse::status(RemoteStatus::ServerError(503))),
        Ok(RemoteResponse::ok(image, "image/png")),
    ]);
    let sleeps = Rc::new(RefCell::new(Vec::new()));
    let mut content = host(&config, source.clone(), Rc::clone(&sleeps));
    let artifact = content
        .provider()
        .load_sync("rbxassetid://200", AssetKind::Image)
        .expect("eventual success");
    assert_eq!(artifact.as_image().unwrap().rgba(), [1, 2, 3, 255]);
    assert_eq!(source.request_count(), 2);
    assert_eq!(*sleeps.borrow(), vec![Duration::from_millis(5)]);
}

#[test]
fn exhausted_budget_is_a_typed_failure() {
    let directory = TempDir::new("budget");
    let policy = FetchPolicy {
        max_attempts: 4,
        base_backoff: Duration::from_millis(1),
        request_budget: 1,
        ..FetchPolicy::default()
    };
    let config = ContentConfig::empty(directory.path())
        .with_remote(remote_config(directory.path().join("cache"), policy));
    let source = FakeSource::new(vec![
        Ok(RemoteResponse::status(RemoteStatus::ServerError(500))),
        Ok(RemoteResponse::ok(png([0, 0, 0, 255], 1, 1), "image/png")),
    ]);
    let sleeps = Rc::new(RefCell::new(Vec::new()));
    let mut content = host(&config, source.clone(), Rc::clone(&sleeps));
    let error = content
        .provider()
        .load_sync("rbxassetid://300", AssetKind::Image)
        .unwrap_err();
    assert_eq!(error.kind(), LoadErrorKind::BudgetExhausted);
    assert_eq!(source.request_count(), 1);
    assert_eq!(sleeps.borrow().len(), 1);
}

#[test]
fn forbidden_is_terminal_and_not_cached() {
    let directory = TempDir::new("forbidden");
    let cache_dir = directory.path().join("cache");
    let config = ContentConfig::empty(directory.path())
        .with_remote(remote_config(&cache_dir, FetchPolicy::default()));
    let source = FakeSource::new(vec![Ok(RemoteResponse::status(RemoteStatus::Forbidden))]);
    let mut content = host(&config, source.clone(), Rc::new(RefCell::new(Vec::new())));
    let error = content
        .provider()
        .load_sync("rbxassetid://400", AssetKind::Image)
        .unwrap_err();
    assert_eq!(error.kind(), LoadErrorKind::Forbidden);
    assert_eq!(source.request_count(), 1);
    assert!(DiskCache::open(&cache_dir, false).unwrap().is_empty());
}

#[test]
fn content_directory_wins_over_cache_and_network() {
    let directory = TempDir::new("precedence");
    let local = png([200, 100, 50, 255], 3, 2);
    let manifest = format!(
        "{{\"version\":1,\"entries\":[{{\"id\":\"rbxassetid://500\",\"kind\":\"image\",\"path\":\"files/a.png\",\"sha256\":\"{}\",\"size\":{}}}]}}",
        sha256(&local),
        local.len()
    );
    directory.write("content/files/a.png", &local);
    directory.write("content/manifest.json", manifest.as_bytes());
    let cache_dir = directory.path().join("cache");
    let cached = png([1, 2, 3, 255], 1, 1);
    DiskCache::open(&cache_dir, true)
        .unwrap()
        .store(
            500,
            CacheWrite {
                bytes: &cached,
                content_type: Some("image/png"),
                content_encoding: None,
                etag: None,
                fetched_at: 1_000,
            },
            0,
        )
        .unwrap();

    let config = ContentConfig::resolve(
        &directory.path().join("place.rbxlx"),
        Some(directory.path().join("content")),
    )
    .expect("config")
    .with_remote(remote_config(&cache_dir, FetchPolicy::default()));
    let source = FakeSource::new(vec![Ok(RemoteResponse::ok(cached, "image/png"))]);
    let mut content = host(&config, source.clone(), Rc::new(RefCell::new(Vec::new())));
    let artifact = content
        .provider()
        .load_sync("rbxassetid://500", AssetKind::Image)
        .expect("local image");
    assert_eq!(
        (
            artifact.as_image().unwrap().width(),
            artifact.as_image().unwrap().height()
        ),
        (3, 2)
    );
    assert_eq!(source.request_count(), 0);
}

#[test]
fn fetch_off_uses_no_network() {
    let directory = TempDir::new("offline");
    let config = ContentConfig::empty(directory.path())
        .with_remote(RemoteConfig::new(false, directory.path().join("cache")));
    let source = FakeSource::default();
    let mut content = host(&config, source.clone(), Rc::new(RefCell::new(Vec::new())));
    let error = content
        .provider()
        .load_sync("rbxassetid://600", AssetKind::Image)
        .unwrap_err();
    assert_eq!(error.kind(), LoadErrorKind::FetchDisabled);
    assert_eq!(source.request_count(), 0);
}

#[test]
#[ignore = "needs network"]
fn live_filemesh_asset_decodes_with_non_empty_bounds() {
    let directory = TempDir::new("live-filemesh");
    let config = ContentConfig::empty(directory.path())
        .with_remote(RemoteConfig::new(true, directory.path().join("cache")));
    let mut content = ContentHost::new(&config).expect("content host");
    let artifact = content
        .provider()
        .load_sync("rbxassetid://1086413449", AssetKind::Mesh)
        .expect("live FileMesh fetch");
    let mesh = artifact.as_mesh().expect("mesh artifact");
    let bounds = mesh.bounds();
    let extent = mesh.extent();
    println!(
        "live FileMesh bounds min={:?} max={:?} extent={:?} vertices={} triangles={}",
        bounds.min,
        bounds.max,
        extent,
        mesh.vertex_count(),
        mesh.triangle_count()
    );
    assert!(mesh.vertex_count() > 0);
    assert!(mesh.triangle_count() > 0);
    assert!(extent.x > 0.0 || extent.y > 0.0 || extent.z > 0.0);
}
