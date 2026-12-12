//! The explicit asset load-state machine: statuses, queue accounting and
//! request-order terminal transitions.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError};
use std::thread::JoinHandle;

use crate::decode::decode;
use crate::error::{LoadError, LoadErrorKind, missing};
use crate::{
    Artifact, AssetBytes, AssetKind, ContentRef, ContentSource, ContentStore, DecodedCache,
    FetchManager,
};

/// The status values of `Enum.AssetFetchStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum AssetFetchStatus {
    /// The asset decoded successfully.
    Success = 0,
    /// The asset is missing, unsupported or malformed.
    Failure = 1,
    /// No consumer has requested the key.
    #[default]
    None = 2,
    /// A request is queued or decoding.
    Loading = 3,
    /// Never produced by the local store; present for enum completeness.
    TimedOut = 4,
}

impl AssetFetchStatus {
    /// The numeric `AssetFetchStatus` value.
    pub fn as_u8(self) -> u8 {
        self as u8
    }

    /// Converts a numeric enum value.
    pub fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Success),
            1 => Some(Self::Failure),
            2 => Some(Self::None),
            3 => Some(Self::Loading),
            4 => Some(Self::TimedOut),
            _ => None,
        }
    }
}

/// A provider event, in the order the spec requires handlers to observe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderEvent {
    /// The status of `key` changed. The first event for a request is `Loading`.
    StatusChanged {
        /// The canonical key, or the trimmed raw string for an invalid
        /// reference.
        key: String,
        /// The new status.
        status: AssetFetchStatus,
    },
    /// A `Loading` to `Failure` transition.
    AssetFetchFailed {
        /// The canonical key, or the trimmed raw string for an invalid
        /// reference.
        key: String,
        /// The failure category.
        reason: LoadErrorKind,
        /// The human-readable detail.
        detail: String,
    },
}

/// A request handle returned by [`ContentProvider::request`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestHandle {
    key: Option<String>,
}

impl RequestHandle {
    /// The canonical key, or `None` for the empty reference.
    pub fn key(&self) -> Option<&str> {
        self.key.as_deref()
    }

    /// Whether the reference was empty and created no request.
    pub fn is_empty(&self) -> bool {
        self.key.is_none()
    }
}

#[derive(Debug)]
struct Record {
    status: AssetFetchStatus,
    reference: ContentRef,
    kind: Option<AssetKind>,
    digest: Option<[u8; 32]>,
    failure: Option<LoadError>,
}

#[derive(Debug)]
struct Job {
    reference: ContentRef,
    kind: AssetKind,
}

/// The content provider: status records, request queue and decoded cache.
#[derive(Debug)]
pub struct ContentProvider {
    store: ContentStore,
    cache: DecodedCache,
    remote: Option<FetchManager>,
    records: HashMap<String, Record>,
    queue: VecDeque<Job>,
    events: Vec<ProviderEvent>,
    queue_size: usize,
    step_count: u64,
    /// The persistent decode worker, created by the first
    /// [`ContentProvider::step_background`] call.
    decode_worker: Option<DecodeWorker>,
    /// Requests whose bytes were read and whose decode is in progress, in
    /// request order. Terminal transitions are applied from the front only.
    in_flight: VecDeque<InFlightJob>,
    /// Test hook: hold the decode of `test_hold_key` until released.
    #[cfg(test)]
    test_hold: Option<Arc<DecodeHold>>,
    /// Test hook: the canonical key whose decode the hold gates.
    #[cfg(test)]
    test_hold_key: Option<String>,
}

/// The number of decode tasks a worker accepts before the content phase stops
/// starting new jobs until the next frame.
const DECODE_QUEUE_DEPTH: usize = 64;

/// One decode request handed to the worker thread.
struct DecodeTask {
    kind: AssetKind,
    bytes: Vec<u8>,
    path_hint: Option<PathBuf>,
    content_dir: Option<PathBuf>,
    reply: mpsc::Sender<Result<Arc<Artifact>, LoadError>>,
    /// Test hook: gates this decode until the test releases it.
    #[cfg(test)]
    hold: Option<Arc<DecodeHold>>,
}

/// The provider's persistent decode thread.
struct DecodeWorker {
    tasks: SyncSender<DecodeTask>,
    thread: Option<JoinHandle<()>>,
}

impl DecodeWorker {
    /// Starts one worker thread with a bounded task queue.
    fn spawn() -> Option<Self> {
        let (tasks, receiver) = mpsc::sync_channel::<DecodeTask>(DECODE_QUEUE_DEPTH);
        let thread = std::thread::Builder::new()
            .name("rbx-asset-decode".to_owned())
            .spawn(move || {
                while let Ok(task) = receiver.recv() {
                    #[cfg(test)]
                    if let Some(hold) = &task.hold {
                        hold.wait_until_released();
                    }
                    let result = decode(
                        task.kind,
                        &task.bytes,
                        task.path_hint.as_deref(),
                        task.content_dir.as_deref(),
                    )
                    .map(Arc::new);
                    let _ = task.reply.send(result);
                }
            })
            .ok()?;
        Some(Self {
            tasks,
            thread: Some(thread),
        })
    }
}

impl Drop for DecodeWorker {
    fn drop(&mut self) {
        // Closing the task channel ends the loop; join so shutdown is
        // deterministic and no decode outlives the provider.
        let (closed, _) = mpsc::sync_channel(1);
        drop(std::mem::replace(&mut self.tasks, closed));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl std::fmt::Debug for DecodeWorker {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DecodeWorker")
            .field("running", &self.thread.is_some())
            .finish()
    }
}

/// One request waiting for its decoded artifact, in request order.
#[derive(Debug)]
struct InFlightJob {
    key: String,
    kind: AssetKind,
    digest: [u8; 32],
    thumbnail_dimensions: Option<(u32, u32)>,
    remote_id: Option<u64>,
    reply: Receiver<Result<Arc<Artifact>, LoadError>>,
}

/// A deterministic test gate for one worker decode.
#[cfg(test)]
#[derive(Debug, Default)]
pub(crate) struct DecodeHold {
    state: std::sync::Mutex<(bool, bool)>,
    ready: std::sync::Condvar,
}

#[cfg(test)]
impl DecodeHold {
    fn wait_until_released(&self) {
        let mut state = self.state.lock().expect("hold lock");
        state.0 = true;
        self.ready.notify_all();
        while !state.1 {
            state = self.ready.wait(state).expect("hold wait");
        }
    }

    /// Blocks until the worker reached the held decode.
    fn wait_started(&self) {
        let mut state = self.state.lock().expect("hold lock");
        while !state.0 {
            state = self.ready.wait(state).expect("hold wait");
        }
    }

    /// Lets the held decode proceed.
    fn release(&self) {
        let mut state = self.state.lock().expect("hold lock");
        state.1 = true;
        self.ready.notify_all();
    }
}

/// Bytes read for one request, plus the remote id when they were fetched.
struct ReadBytes {
    bytes: AssetBytes,
    remote_id: Option<u64>,
    thumbnail_dimensions: Option<(u32, u32)>,
}

impl ContentProvider {
    /// Creates a provider over a store with default cache budgets.
    pub fn new(store: ContentStore) -> Self {
        Self {
            store,
            cache: DecodedCache::default(),
            remote: None,
            records: HashMap::new(),
            queue: VecDeque::new(),
            events: Vec::new(),
            queue_size: 0,
            step_count: 0,
            decode_worker: None,
            in_flight: VecDeque::new(),
            #[cfg(test)]
            test_hold: None,
            #[cfg(test)]
            test_hold_key: None,
        }
    }

    /// Creates a provider with explicit cache budgets.
    pub fn with_cache(store: ContentStore, cache: DecodedCache) -> Self {
        Self {
            store,
            cache,
            remote: None,
            records: HashMap::new(),
            queue: VecDeque::new(),
            events: Vec::new(),
            queue_size: 0,
            step_count: 0,
            decode_worker: None,
            in_flight: VecDeque::new(),
            #[cfg(test)]
            test_hold: None,
            #[cfg(test)]
            test_hold_key: None,
        }
    }

    /// Creates a provider that falls through to a remote manager for
    /// `rbxassetid://` cache misses.
    pub fn with_remote(store: ContentStore, remote: FetchManager) -> Self {
        Self {
            store,
            cache: DecodedCache::default(),
            remote: Some(remote),
            records: HashMap::new(),
            queue: VecDeque::new(),
            events: Vec::new(),
            queue_size: 0,
            step_count: 0,
            decode_worker: None,
            in_flight: VecDeque::new(),
            #[cfg(test)]
            test_hold: None,
            #[cfg(test)]
            test_hold_key: None,
        }
    }

    /// Installs or replaces the remote manager.
    pub fn set_remote(&mut self, remote: FetchManager) {
        self.remote = Some(remote);
    }

    /// Whether a remote manager is installed.
    pub fn has_remote(&self) -> bool {
        self.remote.is_some()
    }

    /// Whether network fetching is enabled on the installed manager.
    pub fn remote_enabled(&self) -> bool {
        self.remote
            .as_ref()
            .is_some_and(FetchManager::network_enabled)
    }

    /// The underlying content store.
    pub fn store(&self) -> &ContentStore {
        &self.store
    }

    /// The decoded cache.
    pub fn cache(&self) -> &DecodedCache {
        &self.cache
    }

    /// Mutable access to the decoded cache, for pinning and budgets.
    pub fn cache_mut(&mut self) -> &mut DecodedCache {
        &mut self.cache
    }

    /// Requests a content string with an expected kind.
    ///
    /// An empty reference creates no request. A key already `Loading` or
    /// `Success` is a no-op. A key in `Failure` is retried with the new kind.
    pub fn request(&mut self, content: &str, kind: AssetKind) -> RequestHandle {
        self.request_ref(ContentRef::parse(content), kind)
    }

    /// Requests an already parsed reference.
    pub fn request_ref(&mut self, reference: ContentRef, kind: AssetKind) -> RequestHandle {
        let Some(key) = reference.key().map(str::to_owned) else {
            return RequestHandle { key: None };
        };
        let status = self
            .records
            .get(&key)
            .map_or(AssetFetchStatus::None, |record| record.status);
        if matches!(
            status,
            AssetFetchStatus::Loading | AssetFetchStatus::Success
        ) {
            return RequestHandle { key: Some(key) };
        }
        let record = self.records.entry(key.clone()).or_insert_with(|| Record {
            status: AssetFetchStatus::None,
            reference: reference.clone(),
            kind: None,
            digest: None,
            failure: None,
        });
        record.status = AssetFetchStatus::Loading;
        record.reference = reference.clone();
        record.kind = Some(kind);
        record.digest = None;
        record.failure = None;
        self.queue.push_back(Job { reference, kind });
        self.queue_size += 1;
        self.events.push(ProviderEvent::StatusChanged {
            key: key.clone(),
            status: AssetFetchStatus::Loading,
        });
        RequestHandle { key: Some(key) }
    }

    /// The status of a content string; the empty string is `None`.
    pub fn status(&self, content: &str) -> AssetFetchStatus {
        let reference = ContentRef::parse(content);
        match reference.key() {
            Some(key) => self.key_status(key),
            None => AssetFetchStatus::None,
        }
    }

    /// The status of an already canonical key.
    pub fn key_status(&self, key: &str) -> AssetFetchStatus {
        self.records
            .get(key)
            .map_or(AssetFetchStatus::None, |record| record.status)
    }

    /// The kind recorded by the first request for a key.
    pub fn kind(&self, key: &str) -> Option<AssetKind> {
        self.records.get(key).and_then(|record| record.kind)
    }

    /// The SHA-256 digest of a successfully loaded key, for cache pinning.
    pub fn digest(&self, key: &str) -> Option<[u8; 32]> {
        self.records.get(key).and_then(|record| record.digest)
    }

    /// The failure record for a key, when its status is `Failure`.
    pub fn failure(&self, key: &str) -> Option<&LoadError> {
        self.records
            .get(key)
            .and_then(|record| record.failure.as_ref())
    }

    /// `ContentProvider.RequestQueueSize`: the number of keys in `Loading`.
    pub fn request_queue_size(&self) -> usize {
        self.queue_size
    }

    /// The number of queued jobs not yet applied.
    pub fn pending_requests(&self) -> usize {
        self.queue.len()
    }

    /// The number of content phases run so far.
    pub fn step_count(&self) -> u64 {
        self.step_count
    }

    /// Runs one content phase.
    ///
    /// Every request queued before this call is decoded and applied in request
    /// order. Events accumulated since the previous call are returned,
    /// including the `Loading` events produced by requests.
    pub fn step(&mut self) -> Vec<ProviderEvent> {
        self.finish_in_flight();
        let count = self.queue.len();
        let mut applied = Vec::new();
        for _ in 0..count {
            let Some(job) = self.queue.pop_front() else {
                break;
            };
            let Some(key) = job.reference.key().map(str::to_owned) else {
                self.queue_size = self.queue_size.saturating_sub(1);
                continue;
            };
            let result = self.load(&job.reference, job.kind);
            self.queue_size = self.queue_size.saturating_sub(1);
            let Some(record) = self.records.get_mut(&key) else {
                continue;
            };
            match result {
                Ok(digest) => {
                    record.status = AssetFetchStatus::Success;
                    record.kind = Some(job.kind);
                    record.digest = Some(digest);
                    record.failure = None;
                    applied.push(ProviderEvent::StatusChanged {
                        key,
                        status: AssetFetchStatus::Success,
                    });
                }
                Err(error) => {
                    record.status = AssetFetchStatus::Failure;
                    record.failure = Some(error.clone());
                    applied.push(ProviderEvent::StatusChanged {
                        key: key.clone(),
                        status: AssetFetchStatus::Failure,
                    });
                    applied.push(ProviderEvent::AssetFetchFailed {
                        key,
                        reason: error.kind(),
                        detail: error.detail().to_owned(),
                    });
                }
            }
        }
        self.events.extend(applied);
        self.step_count += 1;
        std::mem::take(&mut self.events)
    }

    /// Runs one non-blocking content phase with decoding on the worker.
    ///
    /// Queued requests are started in request order. Terminal transitions are
    /// applied from the front of the in-flight queue only, so a slow first
    /// decode never lets a later one finish observably first. Starting stops
    /// at the worker's bounded queue; unfinished requests stay queued for the
    /// next call. The call never waits for a decode.
    pub fn step_background(&mut self) -> Vec<ProviderEvent> {
        self.drain_in_flight();
        self.start_background_jobs();
        self.drain_in_flight();
        self.step_count += 1;
        std::mem::take(&mut self.events)
    }

    /// Starts queued jobs, sending audio decodes to the worker.
    ///
    /// Non-audio kinds keep decoding in the content phase, so image, mesh and
    /// container readiness is unchanged. While an audio decode is in flight
    /// no later job starts, which keeps every terminal transition in request
    /// order.
    fn start_background_jobs(&mut self) {
        while let Some(job) = self.queue.pop_front() {
            if job.kind != AssetKind::Audio {
                if !self.in_flight.is_empty() {
                    // A later synchronous transition may not pass the in-flight
                    // audio job; keep it queued for a later phase.
                    self.queue.push_front(job);
                    break;
                }
                self.apply_sync_job(job);
                continue;
            }
            let Some(key) = job.reference.key().map(str::to_owned) else {
                self.queue_size = self.queue_size.saturating_sub(1);
                continue;
            };
            if self.decode_worker.is_none() {
                let Some(worker) = DecodeWorker::spawn() else {
                    // A thread could not be created; decode synchronously so
                    // the queue still makes progress in order.
                    self.queue.push_front(job);
                    self.step_synchronously();
                    return;
                };
                self.decode_worker = Some(worker);
            }
            let read = match self.read_bytes(&job.reference, job.kind) {
                Ok(read) => read,
                Err(error) => {
                    self.push_ready_error(key, job.kind, error);
                    continue;
                }
            };
            if let Some(artifact) = self.cache.get(job.kind, read.bytes.digest) {
                let (sender, receiver) = mpsc::channel();
                let _ = sender.send(Ok(artifact));
                self.in_flight.push_back(InFlightJob {
                    key,
                    kind: job.kind,
                    digest: read.bytes.digest,
                    thumbnail_dimensions: read.thumbnail_dimensions,
                    remote_id: read.remote_id,
                    reply: receiver,
                });
                continue;
            }
            let (sender, receiver) = mpsc::channel();
            let task = DecodeTask {
                kind: job.kind,
                bytes: read.bytes.bytes,
                path_hint: read.bytes.path_hint,
                content_dir: self.store.content_dir().map(Path::to_path_buf),
                reply: sender,
                #[cfg(test)]
                hold: self
                    .test_hold_key
                    .as_deref()
                    .filter(|candidate| *candidate == key)
                    .and_then(|_| self.test_hold.clone()),
            };
            let sent = self
                .decode_worker
                .as_ref()
                .expect("worker was created above")
                .tasks
                .try_send(task);
            match sent {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => {
                    // The worker's bounded queue is full; retry next phase.
                    self.queue.push_front(job);
                    break;
                }
                Err(TrySendError::Disconnected(_)) => {
                    // The worker stopped; keep the job and replace it.
                    self.queue.push_front(job);
                    self.decode_worker = None;
                    break;
                }
            }
            self.in_flight.push_back(InFlightJob {
                key,
                kind: job.kind,
                digest: read.bytes.digest,
                thumbnail_dimensions: read.thumbnail_dimensions,
                remote_id: read.remote_id,
                reply: receiver,
            });
        }
    }

    /// Queues an already-known failure as a ready in-flight result.
    fn push_ready_error(&mut self, key: String, kind: AssetKind, error: LoadError) {
        let (sender, receiver) = mpsc::channel();
        let _ = sender.send(Err(error));
        self.in_flight.push_back(InFlightJob {
            key,
            kind,
            digest: [0; 32],
            thumbnail_dimensions: None,
            remote_id: None,
            reply: receiver,
        });
    }

    /// Applies every completed in-flight request from the front, in order.
    fn drain_in_flight(&mut self) {
        while let Some(front) = self.in_flight.front() {
            match front.reply.try_recv() {
                Ok(result) => {
                    let job = self.in_flight.pop_front().expect("front exists");
                    self.apply_in_flight(job, result);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    let job = self.in_flight.pop_front().expect("front exists");
                    self.apply_in_flight(
                        job,
                        Err(crate::error::decode("the decode worker stopped")),
                    );
                }
            }
        }
    }

    /// Waits for every in-flight request and applies it in order.
    fn finish_in_flight(&mut self) {
        while let Some(job) = self.in_flight.pop_front() {
            let result = job
                .reply
                .recv()
                .unwrap_or_else(|_| Err(crate::error::decode("the decode worker stopped")));
            self.apply_in_flight(job, result);
        }
    }

    /// Applies one terminal result in request order.
    fn apply_in_flight(&mut self, job: InFlightJob, result: Result<Arc<Artifact>, LoadError>) {
        self.queue_size = self.queue_size.saturating_sub(1);
        let outcome = match result {
            Ok(artifact) => match check_thumbnail(&artifact, job.thumbnail_dimensions) {
                Ok(()) => {
                    self.cache
                        .insert(job.kind, job.digest, Arc::clone(&artifact));
                    Ok(job.digest)
                }
                Err(error) => Err(error),
            },
            Err(error) => Err(error),
        };
        if let Err(error) = &outcome {
            self.discard_remote(job.remote_id);
            let failure = error.clone();
            let Some(record) = self.records.get_mut(&job.key) else {
                return;
            };
            record.status = AssetFetchStatus::Failure;
            record.failure = Some(failure);
            self.events.push(ProviderEvent::StatusChanged {
                key: job.key.clone(),
                status: AssetFetchStatus::Failure,
            });
            self.events.push(ProviderEvent::AssetFetchFailed {
                key: job.key,
                reason: error.kind(),
                detail: error.detail().to_owned(),
            });
            return;
        }
        let digest = outcome.expect("failure returned above");
        let Some(record) = self.records.get_mut(&job.key) else {
            return;
        };
        record.status = AssetFetchStatus::Success;
        record.kind = Some(job.kind);
        record.digest = Some(digest);
        record.failure = None;
        self.events.push(ProviderEvent::StatusChanged {
            key: job.key,
            status: AssetFetchStatus::Success,
        });
    }

    /// Decodes every queued job synchronously, for the spawn-failure fallback.
    fn step_synchronously(&mut self) {
        let count = self.queue.len();
        for _ in 0..count {
            let Some(job) = self.queue.pop_front() else {
                break;
            };
            self.apply_sync_job(job);
        }
    }

    /// Decodes and applies one job in the content phase, in request order.
    fn apply_sync_job(&mut self, job: Job) {
        let Some(key) = job.reference.key().map(str::to_owned) else {
            self.queue_size = self.queue_size.saturating_sub(1);
            return;
        };
        let result = self.load(&job.reference, job.kind);
        self.queue_size = self.queue_size.saturating_sub(1);
        let Some(record) = self.records.get_mut(&key) else {
            return;
        };
        match result {
            Ok(digest) => {
                record.status = AssetFetchStatus::Success;
                record.kind = Some(job.kind);
                record.digest = Some(digest);
                record.failure = None;
                self.events.push(ProviderEvent::StatusChanged {
                    key,
                    status: AssetFetchStatus::Success,
                });
            }
            Err(error) => {
                record.status = AssetFetchStatus::Failure;
                record.failure = Some(error.clone());
                self.events.push(ProviderEvent::StatusChanged {
                    key: key.clone(),
                    status: AssetFetchStatus::Failure,
                });
                self.events.push(ProviderEvent::AssetFetchFailed {
                    key,
                    reason: error.kind(),
                    detail: error.detail().to_owned(),
                });
            }
        }
    }

    fn fetch(
        &mut self,
        reference: &ContentRef,
        kind: AssetKind,
    ) -> Result<([u8; 32], Arc<Artifact>), LoadError> {
        let read = self.read_bytes(reference, kind)?;
        let cached = self.cache.get(kind, read.bytes.digest);
        let was_cached = cached.is_some();
        let artifact = match cached {
            Some(artifact) => {
                check_thumbnail(&artifact, read.thumbnail_dimensions)?;
                artifact
            }
            None => self.decode_artifact(&read, kind)?,
        };
        if !was_cached {
            self.cache
                .insert(kind, read.bytes.digest, Arc::clone(&artifact));
        }
        Ok((read.bytes.digest, artifact))
    }

    fn read_bytes(
        &mut self,
        reference: &ContentRef,
        kind: AssetKind,
    ) -> Result<ReadBytes, LoadError> {
        match self.store.resolve(reference, kind) {
            Ok(resolved) => {
                let thumbnail_dimensions = resolved.thumbnail_dimensions;
                let bytes = self.store.read(&resolved)?;
                Ok(ReadBytes {
                    bytes,
                    remote_id: None,
                    thumbnail_dimensions,
                })
            }
            Err(error)
                if error.kind() == LoadErrorKind::Missing
                    && matches!(reference.source(), ContentSource::AssetId(_)) =>
            {
                self.remote_bytes(reference, kind, error)
            }
            Err(error)
                if error.kind() == LoadErrorKind::Missing
                    && matches!(reference.source(), ContentSource::Thumbnail(_)) =>
            {
                self.remote_thumbnail(reference, kind, error)
            }
            Err(error) => Err(error),
        }
    }

    /// Fetches a `rbxthumb://` reference through the public thumbnails API.
    ///
    /// This is the offline fallback when the local thumbnail tree has no
    /// entry: the transport resolves the type/size/id to an image URL, and the
    /// decoded bytes must be an image of exactly the requested size. The
    /// network manager's cache, retry policy and budget apply.
    fn remote_thumbnail(
        &mut self,
        reference: &ContentRef,
        kind: AssetKind,
        local_error: LoadError,
    ) -> Result<ReadBytes, LoadError> {
        if kind != AssetKind::Image {
            return Err(LoadError::new(
                LoadErrorKind::KindMismatch,
                "thumbnails are always images",
            ));
        }
        let ContentSource::Thumbnail(thumbnail) = reference.source() else {
            return Err(local_error);
        };
        let Some(remote) = self.remote.as_mut() else {
            return Err(local_error);
        };
        let fetched = remote.fetch_thumbnail(thumbnail)?;
        Ok(ReadBytes {
            bytes: AssetBytes {
                bytes: fetched.bytes,
                digest: fetched.digest,
                kind,
                path_hint: None,
            },
            remote_id: None,
            thumbnail_dimensions: Some((thumbnail.width, thumbnail.height)),
        })
    }

    fn remote_bytes(
        &mut self,
        reference: &ContentRef,
        kind: AssetKind,
        local_error: LoadError,
    ) -> Result<ReadBytes, LoadError> {
        let Some(remote) = self.remote.as_mut() else {
            return Err(local_error);
        };
        let ContentSource::AssetId(text) = reference.source() else {
            return Err(local_error);
        };
        let asset_id = text.parse::<u64>().map_err(|_| {
            LoadError::new(
                LoadErrorKind::InvalidReference,
                format!("asset id `{text}` does not fit in 64 bits"),
            )
        })?;
        let fetched = remote.fetch(asset_id, kind)?;
        Ok(ReadBytes {
            bytes: AssetBytes {
                bytes: fetched.bytes,
                digest: fetched.digest,
                kind,
                path_hint: None,
            },
            remote_id: Some(asset_id),
            thumbnail_dimensions: None,
        })
    }

    fn decode_artifact(
        &mut self,
        read: &ReadBytes,
        kind: AssetKind,
    ) -> Result<Arc<Artifact>, LoadError> {
        let result = decode(
            kind,
            &read.bytes.bytes,
            read.bytes.path_hint.as_deref(),
            self.store.content_dir(),
        );
        match result {
            Ok(artifact) => {
                let artifact = Arc::new(artifact);
                check_thumbnail(&artifact, read.thumbnail_dimensions)?;
                Ok(artifact)
            }
            Err(error) => {
                self.discard_remote(read.remote_id);
                Err(error)
            }
        }
    }

    fn discard_remote(&mut self, remote_id: Option<u64>) {
        if let (Some(asset_id), Some(remote)) = (remote_id, self.remote.as_mut()) {
            remote.discard(asset_id);
        }
    }

    fn load(&mut self, reference: &ContentRef, kind: AssetKind) -> Result<[u8; 32], LoadError> {
        let (digest, _) = self.fetch(reference, kind)?;
        Ok(digest)
    }

    /// Synchronously loads and decodes a reference without creating a status
    /// record, a queue entry or any event.
    ///
    /// This is the path used by synchronous consumers such as
    /// `Animator:LoadAnimation`, which must not affect `AssetFetchStatus` or
    /// `AssetFetchFailed`. The artifact is still stored in the decoded cache.
    pub fn load_untracked(
        &mut self,
        content: &str,
        kind: AssetKind,
    ) -> Result<Arc<Artifact>, LoadError> {
        let reference = ContentRef::parse(content);
        let (_, artifact) = self.fetch(&reference, kind)?;
        Ok(artifact)
    }

    /// The decoded artifact for a content string and expected kind.
    ///
    /// A cached artifact is returned directly. If it was evicted while the
    /// status stayed `Success`, the file is read and decoded again without
    /// changing the status.
    pub fn artifact(&mut self, content: &str, kind: AssetKind) -> Result<Arc<Artifact>, LoadError> {
        let reference = ContentRef::parse(content);
        let key = reference
            .key()
            .ok_or_else(|| missing("empty content reference"))?;
        self.artifact_for_key(key, kind)
    }

    /// The decoded artifact for an already canonical key.
    pub fn artifact_for_key(
        &mut self,
        key: &str,
        kind: AssetKind,
    ) -> Result<Arc<Artifact>, LoadError> {
        let (status, record_kind, digest, failure, reference) = {
            let record = self
                .records
                .get(key)
                .ok_or_else(|| missing(format!("{key} has not been requested")))?;
            (
                record.status,
                record.kind,
                record.digest,
                record.failure.clone(),
                record.reference.clone(),
            )
        };
        match status {
            AssetFetchStatus::Success => {}
            AssetFetchStatus::Failure => {
                return Err(failure.unwrap_or_else(|| missing(format!("{key} failed"))));
            }
            AssetFetchStatus::Loading => {
                return Err(missing(format!("{key} is still loading")));
            }
            AssetFetchStatus::None | AssetFetchStatus::TimedOut => {
                return Err(missing(format!("{key} has not been loaded")));
            }
        }
        if record_kind != Some(kind) {
            return Err(LoadError::new(
                LoadErrorKind::KindMismatch,
                format!("{key} was requested as a different kind"),
            ));
        }
        if let Some(digest) = digest
            && let Some(artifact) = self.cache.get(kind, digest)
        {
            return Ok(artifact);
        }
        let read = self.read_bytes(&reference, kind)?;
        let artifact = self.decode_artifact(&read, kind)?;
        self.cache
            .insert(kind, read.bytes.digest, Arc::clone(&artifact));
        Ok(artifact)
    }

    /// Synchronous test mode: request a key, run one content phase and return
    /// its terminal artifact.
    pub fn load_sync(
        &mut self,
        content: &str,
        kind: AssetKind,
    ) -> Result<Arc<Artifact>, LoadError> {
        let reference = ContentRef::parse(content);
        let Some(key) = reference.key().map(str::to_owned) else {
            return Err(missing("empty content reference"));
        };
        self.request_ref(reference, kind);
        if self.key_status(&key) == AssetFetchStatus::Loading {
            self.step();
        }
        self.artifact_for_key(&key, kind)
    }

    /// Runs content phases until the queue is empty and returns every event.
    pub fn run_until_idle(&mut self) -> Vec<ProviderEvent> {
        let mut events = Vec::new();
        let mut guard = 0;
        while !self.queue.is_empty() && guard < 1024 {
            events.extend(self.step());
            guard += 1;
        }
        if !self.events.is_empty() {
            events.append(&mut self.events);
        }
        events
    }
}

fn check_thumbnail(artifact: &Artifact, dimensions: Option<(u32, u32)>) -> Result<(), LoadError> {
    let Some((width, height)) = dimensions else {
        return Ok(());
    };
    let image = artifact
        .as_image()
        .ok_or_else(|| LoadError::new(LoadErrorKind::KindMismatch, "thumbnail is not an image"))?;
    if image.width() != width || image.height() != height {
        return Err(LoadError::new(
            LoadErrorKind::Decode,
            format!(
                "thumbnail is {}x{}, expected {width}x{height}",
                image.width(),
                image.height()
            ),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::sha256;
    use crate::test_support::TempDir;

    fn tga(width: u16, height: u16) -> Vec<u8> {
        let mut bytes = vec![0u8; 18];
        bytes[2] = 2;
        bytes[12..14].copy_from_slice(&width.to_le_bytes());
        bytes[14..16].copy_from_slice(&height.to_le_bytes());
        bytes[16] = 24;
        bytes[17] = 0x20;
        for pixel in 0..(width as usize * height as usize) {
            let value = (pixel * 13) as u8;
            bytes.extend_from_slice(&[value, value.wrapping_add(40), value.wrapping_add(80)]);
        }
        bytes
    }

    fn wav_mono_16(sample_rate: u32, samples: &[i16]) -> Vec<u8> {
        let data: Vec<u8> = samples
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect();
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        bytes.extend_from_slice(b"WAVE");
        bytes.extend_from_slice(b"fmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&sample_rate.to_le_bytes());
        bytes.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&data);
        bytes
    }

    fn hex(digest: [u8; 32]) -> String {
        digest.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    fn manifest_entry(
        id: &str,
        kind: &str,
        path: &str,
        bytes: &[u8],
        size: Option<usize>,
    ) -> String {
        let size = size.map_or(String::new(), |size| format!(",\"size\":{size}"));
        format!(
            "{{\"id\":\"{id}\",\"kind\":\"{kind}\",\"path\":\"{path}\",\"sha256\":\"{}\"{size}}}",
            hex(sha256(bytes))
        )
    }

    fn store_with(directory: &TempDir, entries: &[String]) -> ContentStore {
        let manifest = format!("{{\"version\":1,\"entries\":[{}]}}", entries.join(","));
        directory.write_str("content/manifest.json", &manifest);
        ContentStore::new(
            directory.path().join("content"),
            directory.path().join("project"),
        )
        .unwrap()
    }

    #[test]
    fn success_transitions_and_queue_accounting() {
        let directory = TempDir::new("provider-success");
        let image = tga(2, 2);
        directory.write("content/files/100.tga", &image);
        let entry = manifest_entry(
            "rbxassetid://100",
            "image",
            "files/100.tga",
            &image,
            Some(image.len()),
        );
        let store = store_with(&directory, &[entry]);
        let mut provider = ContentProvider::new(store);

        let handle = provider.request("rbxassetid://100", AssetKind::Image);
        assert_eq!(handle.key(), Some("rbxassetid://100"));
        assert_eq!(
            provider.status("rbxassetid://100"),
            AssetFetchStatus::Loading
        );
        assert_eq!(provider.request_queue_size(), 1);
        assert_eq!(provider.status(""), AssetFetchStatus::None);

        let events = provider.step();
        assert_eq!(
            events,
            vec![
                ProviderEvent::StatusChanged {
                    key: "rbxassetid://100".to_owned(),
                    status: AssetFetchStatus::Loading,
                },
                ProviderEvent::StatusChanged {
                    key: "rbxassetid://100".to_owned(),
                    status: AssetFetchStatus::Success,
                },
            ]
        );
        assert_eq!(
            provider.status("rbxassetid://100"),
            AssetFetchStatus::Success
        );
        assert_eq!(provider.request_queue_size(), 0);
        assert_eq!(provider.cache().len(), 1);
        assert_eq!(provider.kind("rbxassetid://100"), Some(AssetKind::Image));
        let digest = provider.digest("rbxassetid://100").unwrap();
        assert_eq!(digest, sha256(&image));
        let artifact = provider
            .artifact("rbxassetid://100", AssetKind::Image)
            .unwrap();
        let image = artifact.as_image().unwrap();
        assert_eq!((image.width(), image.height()), (2, 2));
        // Same request is a no-op.
        provider.request("rbxassetid://100", AssetKind::Image);
        assert_eq!(provider.request_queue_size(), 0);
        assert!(provider.step().is_empty());
    }

    #[test]
    fn failure_and_explicit_retry() {
        let directory = TempDir::new("provider-retry");
        let image = tga(1, 1);
        directory.write("content/files/100.tga", &image);
        let store = store_with(&directory, &[]);
        let mut provider = ContentProvider::new(store);

        provider.request("rbxassetid://404", AssetKind::Image);
        assert_eq!(
            provider.status("rbxassetid://404"),
            AssetFetchStatus::Loading
        );
        let events = provider.step();
        assert_eq!(
            provider.status("rbxassetid://404"),
            AssetFetchStatus::Failure
        );
        assert_eq!(provider.request_queue_size(), 0);
        assert!(events.iter().any(|event| matches!(
            event,
            ProviderEvent::AssetFetchFailed { key, reason: LoadErrorKind::Missing, .. } if key == "rbxassetid://404"
        )));
        assert_eq!(
            provider
                .artifact("rbxassetid://404", AssetKind::Image)
                .unwrap_err()
                .kind(),
            LoadErrorKind::Missing
        );

        // A second explicit request retries and fails again.
        provider.request("rbxassetid://404", AssetKind::Image);
        assert_eq!(
            provider.status("rbxassetid://404"),
            AssetFetchStatus::Loading
        );
        let events = provider.step();
        assert_eq!(
            provider.status("rbxassetid://404"),
            AssetFetchStatus::Failure
        );
        let failures = events
            .iter()
            .filter(|event| matches!(event, ProviderEvent::AssetFetchFailed { .. }))
            .count();
        assert_eq!(failures, 1);

        // A store that now has an entry makes a fresh provider succeed.
        let store = store_with(
            &directory,
            &[manifest_entry(
                "rbxassetid://404",
                "image",
                "files/100.tga",
                &image,
                None,
            )],
        );
        let mut provider = ContentProvider::new(store);
        assert!(
            provider
                .load_sync("rbxassetid://404", AssetKind::Image)
                .is_ok()
        );
        assert_eq!(
            provider.status("rbxassetid://404"),
            AssetFetchStatus::Success
        );
    }

    #[test]
    fn duplicate_consumers_share_one_job() {
        let directory = TempDir::new("provider-duplicate");
        let image = tga(2, 2);
        directory.write("content/files/100.tga", &image);
        let store = store_with(
            &directory,
            &[manifest_entry(
                "rbxassetid://100",
                "image",
                "files/100.tga",
                &image,
                None,
            )],
        );
        let mut provider = ContentProvider::new(store);
        provider.request("rbxassetid://100", AssetKind::Image);
        provider.request("RBXASSETID://000100", AssetKind::Image);
        assert_eq!(provider.request_queue_size(), 1);
        assert_eq!(provider.pending_requests(), 1);
        let events = provider.step();
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(
                    event,
                    ProviderEvent::StatusChanged {
                        status: AssetFetchStatus::Success,
                        ..
                    }
                ))
                .count(),
            1
        );
        assert_eq!(provider.request_queue_size(), 0);
    }

    #[test]
    fn invalid_reference_fails_with_its_raw_key() {
        let directory = TempDir::new("provider-invalid");
        let store = store_with(&directory, &[]);
        let mut provider = ContentProvider::new(store);
        provider.request("rbxassetid://12a", AssetKind::Image);
        assert_eq!(provider.request_queue_size(), 1);
        let events = provider.step();
        assert_eq!(
            provider.status("rbxassetid://12a"),
            AssetFetchStatus::Failure
        );
        assert!(events.iter().any(|event| matches!(
            event,
            ProviderEvent::AssetFetchFailed { key, reason: LoadErrorKind::InvalidReference, .. } if key == "rbxassetid://12a"
        )));
    }

    #[test]
    fn unsupported_scheme_and_url_are_offline_failures() {
        let directory = TempDir::new("provider-offline");
        let store = store_with(&directory, &[]);
        let mut provider = ContentProvider::new(store);
        provider.request("rbxhttp://Thumbs/x", AssetKind::Image);
        provider.request("https://example.invalid/a.png", AssetKind::Image);
        assert_eq!(provider.request_queue_size(), 2);
        provider.step();
        assert_eq!(
            provider.status("rbxhttp://Thumbs/x"),
            AssetFetchStatus::Failure
        );
        assert_eq!(
            provider.failure("rbxhttp://Thumbs/x").unwrap().kind(),
            LoadErrorKind::UnsupportedScheme
        );
        assert_eq!(
            provider.status("https://example.invalid/a.png"),
            AssetFetchStatus::Failure
        );
        assert_eq!(
            provider
                .failure("https://example.invalid/a.png")
                .unwrap()
                .kind(),
            LoadErrorKind::Missing
        );
        assert_eq!(provider.request_queue_size(), 0);
    }

    #[test]
    fn kind_mismatch_does_not_create_a_second_job() {
        let directory = TempDir::new("provider-kind");
        let image = tga(1, 1);
        directory.write("content/files/100.tga", &image);
        let store = store_with(
            &directory,
            &[manifest_entry(
                "rbxassetid://100",
                "image",
                "files/100.tga",
                &image,
                None,
            )],
        );
        let mut provider = ContentProvider::new(store);
        provider.request("rbxassetid://100", AssetKind::Image);
        provider.request("rbxassetid://100", AssetKind::Mesh);
        assert_eq!(provider.request_queue_size(), 1);
        provider.step();
        assert_eq!(
            provider.status("rbxassetid://100"),
            AssetFetchStatus::Success
        );
        assert_eq!(
            provider
                .artifact("rbxassetid://100", AssetKind::Mesh)
                .unwrap_err()
                .kind(),
            LoadErrorKind::KindMismatch
        );
    }

    #[test]
    fn manifest_hash_and_size_failures_reach_the_provider() {
        let directory = TempDir::new("provider-hash");
        let image = tga(1, 1);
        directory.write("content/files/100.tga", &image);
        // Correct digest but one byte too large.
        let store = store_with(
            &directory,
            &[manifest_entry(
                "rbxassetid://100",
                "image",
                "files/100.tga",
                &image,
                Some(image.len() + 1),
            )],
        );
        let mut provider = ContentProvider::new(store);
        provider.request("rbxassetid://100", AssetKind::Image);
        provider.step();
        assert_eq!(
            provider.failure("rbxassetid://100").unwrap().kind(),
            LoadErrorKind::SizeMismatch
        );
        assert!(provider.cache().is_empty());

        // Changed bytes with the old digest.
        let mut changed = image.clone();
        changed[20] ^= 0xFF;
        directory.write("content/files/100.tga", &changed);
        let store = store_with(
            &directory,
            &[manifest_entry(
                "rbxassetid://100",
                "image",
                "files/100.tga",
                &image,
                None,
            )],
        );
        let mut provider = ContentProvider::new(store);
        provider.request("rbxassetid://100", AssetKind::Image);
        provider.step();
        assert_eq!(
            provider.failure("rbxassetid://100").unwrap().kind(),
            LoadErrorKind::HashMismatch
        );
        assert!(provider.cache().is_empty());

        // A missing file fails as missing.
        let store = store_with(
            &directory,
            &[manifest_entry(
                "rbxassetid://100",
                "image",
                "files/nope.tga",
                &image,
                None,
            )],
        );
        let mut provider = ContentProvider::new(store);
        provider.request("rbxassetid://100", AssetKind::Image);
        provider.step();
        assert_eq!(
            provider.failure("rbxassetid://100").unwrap().kind(),
            LoadErrorKind::Missing
        );
    }

    #[test]
    fn audio_duration_reaches_the_artifact() {
        let directory = TempDir::new("provider-audio");
        let audio = wav_mono_16(8000, &[0, 16384, -32768, 32767]);
        directory.write("content/files/300.wav", &audio);
        let store = store_with(
            &directory,
            &[manifest_entry(
                "rbxassetid://300",
                "audio",
                "files/300.wav",
                &audio,
                None,
            )],
        );
        let mut provider = ContentProvider::new(store);
        let artifact = provider
            .load_sync("rbxassetid://300", AssetKind::Audio)
            .unwrap();
        let audio = artifact.as_audio().unwrap();
        assert_eq!(audio.frame_count(), 4);
        assert!((audio.duration_seconds() - 0.0005).abs() < 1e-12);
    }

    #[test]
    fn missing_asset_id_fails_once_and_returns_queue_to_zero() {
        let directory = TempDir::new("provider-r1");
        let store = store_with(&directory, &[]);
        let mut provider = ContentProvider::new(store);
        provider.request("rbxassetid://123", AssetKind::Image);
        assert_eq!(
            provider.status("rbxassetid://123"),
            AssetFetchStatus::Loading
        );
        assert_eq!(provider.request_queue_size(), 1);
        let events = provider.step();
        assert_eq!(
            provider.status("rbxassetid://123"),
            AssetFetchStatus::Failure
        );
        assert_eq!(provider.request_queue_size(), 0);
        assert_eq!(provider.pending_requests(), 0);
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, ProviderEvent::AssetFetchFailed { .. }))
                .count(),
            1
        );
    }

    #[test]
    fn mixed_cached_and_missing_requests() {
        let directory = TempDir::new("provider-mixed");
        let image = tga(2, 2);
        directory.write("content/files/200.tga", &image);
        let store = store_with(
            &directory,
            &[manifest_entry(
                "rbxassetid://200",
                "image",
                "files/200.tga",
                &image,
                None,
            )],
        );
        let mut provider = ContentProvider::new(store);
        assert!(
            provider
                .load_sync("rbxassetid://200", AssetKind::Image)
                .is_ok()
        );
        assert_eq!(
            provider.request("rbxassetid://200", AssetKind::Image).key(),
            Some("rbxassetid://200")
        );
        assert_eq!(provider.request_queue_size(), 0);
        provider.request("rbxassetid://201", AssetKind::Image);
        assert_eq!(provider.request_queue_size(), 1);
        assert_eq!(
            provider.status("rbxassetid://200"),
            AssetFetchStatus::Success
        );
        assert_eq!(
            provider.status("rbxassetid://201"),
            AssetFetchStatus::Loading
        );
        let events = provider.step();
        assert_eq!(
            events,
            vec![
                ProviderEvent::StatusChanged {
                    key: "rbxassetid://201".to_owned(),
                    status: AssetFetchStatus::Loading,
                },
                ProviderEvent::StatusChanged {
                    key: "rbxassetid://201".to_owned(),
                    status: AssetFetchStatus::Failure,
                },
                ProviderEvent::AssetFetchFailed {
                    key: "rbxassetid://201".to_owned(),
                    reason: LoadErrorKind::Missing,
                    detail: "no manifest entry for rbxassetid://201".to_owned(),
                },
            ]
        );
        assert_eq!(provider.request_queue_size(), 0);
        assert_eq!(
            provider.status("rbxassetid://200"),
            AssetFetchStatus::Success
        );
    }

    #[test]
    fn background_decoding_applies_terminal_transitions_in_request_order() {
        let directory = TempDir::new("provider-background-order");
        let slow = wav_mono_16(8_000, &[0, 1_000, -1_000, 0, 2_000]);
        let fast = wav_mono_16(8_000, &[0, 4_000]);
        directory.write("content/files/slow.wav", &slow);
        directory.write("content/files/fast.wav", &fast);
        let store = store_with(
            &directory,
            &[
                manifest_entry("rbxassetid://500", "audio", "files/slow.wav", &slow, None),
                manifest_entry("rbxassetid://501", "audio", "files/fast.wav", &fast, None),
            ],
        );
        struct ReleaseOnDrop<'a>(&'a DecodeHold);
        impl Drop for ReleaseOnDrop<'_> {
            fn drop(&mut self) {
                self.0.release();
            }
        }
        let mut provider = ContentProvider::new(store);
        let hold = Arc::new(DecodeHold::default());
        let _release = ReleaseOnDrop(&hold);
        provider.test_hold = Some(Arc::clone(&hold));
        provider.test_hold_key = Some("rbxassetid://500".to_owned());
        provider.request("rbxassetid://500", AssetKind::Audio);
        provider.request("rbxassetid://501", AssetKind::Audio);

        // Both jobs start; the first decode is held, the second is trivial.
        let started = provider.step_background();
        assert!(
            started
                .iter()
                .all(|event| matches!(event, ProviderEvent::StatusChanged { .. })),
            "only the requests' Loading transitions are reported"
        );
        hold.wait_started();
        assert_eq!(
            provider.status("rbxassetid://501"),
            AssetFetchStatus::Loading,
            "a completed later job is not applied while the first is in flight"
        );

        // Further non-blocking phases keep the later result invisible.
        for _ in 0..4 {
            let events = provider.step_background();
            assert!(
                !events.iter().any(|event| matches!(
                    event,
                    ProviderEvent::StatusChanged {
                        status: AssetFetchStatus::Success,
                        ..
                    }
                )),
                "no terminal transition may pass a held earlier job"
            );
            assert_eq!(
                provider.status("rbxassetid://501"),
                AssetFetchStatus::Loading
            );
        }

        // Releasing the slow decode applies both in request order.
        hold.release();
        let events = provider.step();
        let order: Vec<&str> = events
            .iter()
            .filter_map(|event| match event {
                ProviderEvent::StatusChanged {
                    key,
                    status: AssetFetchStatus::Success,
                } => Some(key.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(order, ["rbxassetid://500", "rbxassetid://501"]);
        assert_eq!(
            provider.status("rbxassetid://500"),
            AssetFetchStatus::Success
        );
        assert_eq!(
            provider.status("rbxassetid://501"),
            AssetFetchStatus::Success
        );
        assert_eq!(provider.request_queue_size(), 0);
    }

    #[test]
    fn byte_identical_keys_share_one_decoded_artifact() {
        let directory = TempDir::new("provider-shared");
        let image = tga(2, 2);
        directory.write("content/files/a.tga", &image);
        let store = store_with(
            &directory,
            &[
                manifest_entry("rbxassetid://100", "image", "files/a.tga", &image, None),
                manifest_entry("rbxassetid://101", "image", "files/a.tga", &image, None),
            ],
        );
        let mut provider = ContentProvider::new(store);
        provider
            .load_sync("rbxassetid://100", AssetKind::Image)
            .unwrap();
        provider
            .load_sync("rbxassetid://101", AssetKind::Image)
            .unwrap();
        let first = provider
            .artifact("rbxassetid://100", AssetKind::Image)
            .unwrap();
        let second = provider
            .artifact("rbxassetid://101", AssetKind::Image)
            .unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(provider.cache().len(), 1);
    }

    #[test]
    fn terminal_transitions_follow_request_order() {
        let directory = TempDir::new("provider-order");
        let image = tga(1, 1);
        directory.write("content/files/100.tga", &image);
        let store = store_with(
            &directory,
            &[manifest_entry(
                "rbxassetid://100",
                "image",
                "files/100.tga",
                &image,
                None,
            )],
        );
        let mut provider = ContentProvider::new(store);
        provider.request("rbxassetid://404", AssetKind::Image);
        provider.request("rbxassetid://100", AssetKind::Image);
        let events = provider.step();
        let transitions: Vec<AssetFetchStatus> = events
            .iter()
            .filter_map(|event| match event {
                ProviderEvent::StatusChanged { status, .. } => Some(*status),
                _ => None,
            })
            .collect();
        assert_eq!(
            transitions,
            vec![
                AssetFetchStatus::Loading,
                AssetFetchStatus::Loading,
                AssetFetchStatus::Failure,
                AssetFetchStatus::Success,
            ]
        );
        assert_eq!(provider.request_queue_size(), 0);
    }

    #[test]
    fn empty_reference_creates_no_request() {
        let directory = TempDir::new("provider-empty");
        let store = store_with(&directory, &[]);
        let mut provider = ContentProvider::new(store);
        let handle = provider.request("", AssetKind::Image);
        assert!(handle.is_empty());
        assert_eq!(handle.key(), None);
        assert_eq!(provider.status(""), AssetFetchStatus::None);
        assert_eq!(provider.request_queue_size(), 0);
        assert!(provider.step().is_empty());
        let handle = provider.request("   ", AssetKind::Image);
        assert!(handle.is_empty());
    }

    #[test]
    fn status_values_match_the_enum() {
        assert_eq!(AssetFetchStatus::Success.as_u8(), 0);
        assert_eq!(AssetFetchStatus::Failure.as_u8(), 1);
        assert_eq!(AssetFetchStatus::None.as_u8(), 2);
        assert_eq!(AssetFetchStatus::Loading.as_u8(), 3);
        assert_eq!(AssetFetchStatus::TimedOut.as_u8(), 4);
        for value in 0..=4 {
            assert_eq!(AssetFetchStatus::from_u8(value).unwrap().as_u8(), value);
        }
        assert_eq!(AssetFetchStatus::from_u8(5), None);
        assert_eq!(AssetFetchStatus::default(), AssetFetchStatus::None);
    }

    #[test]
    fn evicted_success_reloads_without_a_status_change() {
        let directory = TempDir::new("provider-evict");
        let image = tga(16, 16);
        directory.write("content/files/100.tga", &image);
        let store = store_with(
            &directory,
            &[manifest_entry(
                "rbxassetid://100",
                "image",
                "files/100.tga",
                &image,
                None,
            )],
        );
        let budgets = crate::CacheBudgets {
            image: 0,
            ..crate::CacheBudgets::default()
        };
        let mut provider = ContentProvider::with_cache(store, crate::DecodedCache::new(budgets));
        let artifact = provider
            .load_sync("rbxassetid://100", AssetKind::Image)
            .unwrap();
        assert_eq!(artifact.as_image().unwrap().width(), 16);
        assert!(provider.cache().is_empty());
        assert_eq!(
            provider.status("rbxassetid://100"),
            AssetFetchStatus::Success
        );
        let reloaded = provider
            .artifact("rbxassetid://100", AssetKind::Image)
            .unwrap();
        assert_eq!(reloaded.as_image().unwrap().width(), 16);
        assert_eq!(
            provider.status("rbxassetid://100"),
            AssetFetchStatus::Success
        );
        assert!(provider.step().is_empty());
    }

    #[test]
    fn untracked_load_creates_no_status_or_event() {
        let directory = TempDir::new("provider-untracked");
        let container = b"<roblox version=\"4\"></roblox>";
        directory.write("content/files/600.rbxmx", container);
        let store = store_with(
            &directory,
            &[manifest_entry(
                "rbxassetid://600",
                "animation",
                "files/600.rbxmx",
                container,
                None,
            )],
        );
        let mut provider = ContentProvider::new(store);
        let artifact = provider
            .load_untracked("rbxassetid://600", AssetKind::Animation)
            .unwrap();
        assert!(artifact.as_container().is_some());
        assert_eq!(provider.status("rbxassetid://600"), AssetFetchStatus::None);
        assert_eq!(provider.request_queue_size(), 0);
        assert!(provider.step().is_empty());
        assert_eq!(provider.cache().len(), 1);

        let error = provider
            .load_untracked("rbxassetid://601", AssetKind::Animation)
            .unwrap_err();
        assert_eq!(error.kind(), LoadErrorKind::Missing);
        assert_eq!(provider.status("rbxassetid://601"), AssetFetchStatus::None);
    }

    #[test]
    fn manifest_startup_failures_are_fatal() {
        for manifest in [
            "{\"version\":2,\"entries\":[]}",
            "{\"version\":1,\"entries\":[",
            "{\"version\":1,\"entries\":[{\"id\":\"rbxassetid://1\",\"kind\":\"text\",\"path\":\"a\",\"sha256\":\"6b86b273ff34fce19d6b804eff5a3f5747ada4eaa22f1d49c01e52ddb7875b4b\"}]}",
        ] {
            let directory = TempDir::new("provider-fatal");
            directory.write_str("content/manifest.json", manifest);
            assert!(
                ContentStore::new(
                    directory.path().join("content"),
                    directory.path().join("project")
                )
                .is_err(),
                "{manifest}"
            );
        }
    }

    #[test]
    fn manifest_warnings_and_first_duplicate() {
        let directory = TempDir::new("provider-warning");
        let image = tga(1, 1);
        directory.write("content/files/first.tga", &image);
        directory.write("content/files/second.tga", &image);
        let entries = [
            manifest_entry("rbxassetid://100", "image", "files/first.tga", &image, None),
            manifest_entry(
                "rbxassetid://000100",
                "image",
                "files/second.tga",
                &image,
                None,
            ),
            manifest_entry("rbxlocal://x", "image", "files/second.tga", &image, None),
        ];
        let store = store_with(&directory, &entries);
        assert_eq!(store.manifest().len(), 1);
        assert_eq!(store.warnings().len(), 2);
        assert_eq!(
            store.manifest().get("rbxassetid://100").unwrap().path,
            "files/first.tga"
        );
    }

    #[test]
    fn no_manifest_still_supports_direct_schemes() {
        let directory = TempDir::new("provider-direct");
        let image = tga(1, 1);
        directory.write("content/rbxasset/a.tga", &image);
        let store = ContentStore::new(
            directory.path().join("content"),
            directory.path().join("project"),
        )
        .unwrap();
        let mut provider = ContentProvider::new(store);
        assert!(
            provider
                .load_sync("rbxasset://a.tga", AssetKind::Image)
                .is_ok()
        );
        assert_eq!(
            provider.status("rbxasset://a.tga"),
            AssetFetchStatus::Success
        );
        assert!(
            provider
                .load_sync("rbxassetid://100", AssetKind::Image)
                .is_err()
        );
        assert_eq!(
            provider.status("rbxassetid://100"),
            AssetFetchStatus::Failure
        );
        assert_eq!(provider.request_queue_size(), 0);
    }

    #[derive(Debug)]
    struct PngThumbSource {
        width: u32,
        height: u32,
    }

    impl crate::RemoteSource for PngThumbSource {
        fn fetch(
            &self,
            _request: &crate::RemoteRequest,
        ) -> Result<crate::RemoteResponse, crate::RemoteError> {
            Err(crate::RemoteError::new(
                crate::RemoteErrorKind::Transport,
                "unexpected asset request",
            ))
        }

        fn fetch_thumbnail(
            &self,
            request: &crate::ThumbnailRequest,
        ) -> Result<crate::RemoteResponse, crate::RemoteError> {
            assert_eq!(
                request.thumbnail_type(),
                crate::ThumbnailType::AvatarHeadShot
            );
            assert_eq!(request.id(), 7);
            // The transport always answers 150x150; the 60x60 request below
            // checks that the provider rejects a mismatched image.
            let mut bytes = Vec::new();
            {
                let mut encoder = png::Encoder::new(&mut bytes, self.width, self.height);
                encoder.set_color(png::ColorType::Rgba);
                encoder.set_depth(png::BitDepth::Eight);
                let mut writer = encoder.write_header().expect("png header");
                writer
                    .write_image_data(&vec![255u8; (self.width * self.height * 4) as usize])
                    .expect("png data");
                writer.finish().expect("png finish");
            }
            Ok(crate::RemoteResponse::ok(bytes, "image/png"))
        }
    }

    #[test]
    fn thumbnail_requests_fall_back_to_the_thumbnails_api() {
        let directory = TempDir::new("provider-thumb");
        let store = store_with(&directory, &[]);
        let cache = crate::DiskCache::open(directory.path().join("cache"), true).unwrap();
        let manager = crate::FetchManager::new(
            Box::new(PngThumbSource {
                width: 150,
                height: 150,
            }),
            cache,
            crate::FetchPolicy::default(),
        );
        let mut provider = ContentProvider::with_remote(store, manager);
        let reference = "rbxthumb://type=AvatarHeadShot&id=7&w=150&h=150";
        provider.request(reference, AssetKind::Image);
        let events = provider.step();
        assert_eq!(provider.status(reference), AssetFetchStatus::Success);
        match provider.artifact(reference, AssetKind::Image).as_deref() {
            Ok(crate::Artifact::Image(image)) => {
                assert_eq!((image.width(), image.height()), (150, 150));
            }
            other => panic!("expected a decoded thumbnail image, got {other:?}"),
        }
        assert!(events.iter().any(|event| matches!(
            event,
            ProviderEvent::StatusChanged {
                status: AssetFetchStatus::Success,
                ..
            }
        )));

        // A size mismatch is a typed failure, not a success with that image.
        let other = "rbxthumb://type=AvatarHeadShot&id=7&w=60&h=60";
        provider.request(other, AssetKind::Image);
        provider.step();
        assert_eq!(provider.status(other), AssetFetchStatus::Failure);
        let failure = provider.failure(other).expect("failure record");
        assert_eq!(
            failure.kind(),
            LoadErrorKind::Decode,
            "{}",
            failure.detail()
        );
        assert!(failure.detail().contains("150x150"), "{failure}");
    }
}
