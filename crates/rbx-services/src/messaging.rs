//! Cross-process messaging through the shared data root.
//!
//! A publish writes an immutable per-topic record. Each process keeps its
//! subscription cursors and delivers at its Heartbeat resumption point; the
//! host calls [`MessagingService::deliver`] and then
//! [`MessagingService::persist_cursors`] after its callbacks finish. A crash
//! before the cursor write replays messages, as the specification requires.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::error::ServiceError;
use crate::json;
use crate::path::percent_encode;
use crate::root::{DataRoot, write_atomic};
use crate::value::Value;

/// The supported messaging file format.
pub const MESSAGING_FORMAT: u32 = 1;
/// The maximum topic length in Unicode scalar values.
pub const TOPIC_LIMIT: usize = 80;
/// The maximum message JSON size.
pub const MESSAGE_LIMIT: usize = 1_024;
/// The retention window for undelivered messages.
pub const MESSAGE_RETENTION_MS: i64 = 300_000;

/// The identity of one subscription.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SubscriptionId(u64);

impl SubscriptionId {
    /// The numeric identity.
    pub fn get(self) -> u64 {
        self.0
    }
}

/// One message ready for a subscription callback.
#[derive(Debug, Clone, PartialEq)]
pub struct Delivery {
    /// The subscription that should run its callback.
    pub subscription: SubscriptionId,
    /// The topic sequence number.
    pub seq: u64,
    /// The decoded message.
    pub data: Value,
    /// `floor(sent_ms / 1000)`.
    pub sent_seconds: i64,
}

#[derive(Debug, Serialize, Deserialize)]
struct TopicRecord {
    format: u32,
    seq: u64,
    sent_ms: i64,
    publisher: String,
    data_json: String,
}

#[derive(Debug, Serialize, Deserialize, Default)]
struct CursorFile {
    format: u32,
    server_id: String,
    #[serde(default)]
    topics: BTreeMap<String, u64>,
}

#[derive(Debug)]
struct RateBucket {
    rate: u64,
    tokens: u64,
    remainder: u64,
    last_ms: i64,
}

impl RateBucket {
    fn new(rate: u64, now_ms: i64) -> Self {
        Self {
            rate,
            tokens: rate,
            remainder: 0,
            last_ms: now_ms,
        }
    }

    fn set_rate(&mut self, rate: u64) {
        self.rate = rate;
        self.tokens = self.tokens.min(rate);
    }

    fn refill(&mut self, now_ms: i64) {
        if now_ms > self.last_ms {
            let elapsed = (now_ms - self.last_ms) as u128;
            let total = u128::from(self.rate) * elapsed + u128::from(self.remainder);
            self.tokens = (u128::from(self.tokens) + total / 60).min(u128::from(self.rate)) as u64;
            self.remainder = (total % 60) as u64;
            self.last_ms = now_ms;
        } else if now_ms < self.last_ms {
            self.last_ms = now_ms;
        }
    }

    fn try_take(&mut self, now_ms: i64) -> bool {
        self.refill(now_ms);
        if self.tokens >= 1 {
            self.tokens -= 1;
            true
        } else {
            false
        }
    }
}

#[derive(Debug, Clone)]
struct SubscriptionState {
    id: SubscriptionId,
    topic: String,
    next_seq: u64,
}

#[derive(Debug)]
struct Inner {
    root: DataRoot,
    server_id: String,
    players: u64,
    publish: RateBucket,
    subscribe: RateBucket,
    topic_received: HashMap<String, RateBucket>,
    total_received: RateBucket,
    subscriptions: Vec<SubscriptionState>,
    next_subscription: u64,
}

/// The local MessagingService endpoint for one process.
#[derive(Debug, Clone)]
pub struct MessagingService {
    inner: Arc<Mutex<Inner>>,
}

impl MessagingService {
    /// Creates an endpoint for `server_id` at `now_ms`.
    pub fn new(root: impl Into<PathBuf>, server_id: impl Into<String>, now_ms: i64) -> Self {
        let root = DataRoot::new(root);
        let server_id = server_id.into();
        let players = 0;
        Self {
            inner: Arc::new(Mutex::new(Inner {
                root,
                server_id,
                players,
                publish: RateBucket::new(600, now_ms),
                subscribe: RateBucket::new(240, now_ms),
                topic_received: HashMap::new(),
                total_received: RateBucket::new(400, now_ms),
                subscriptions: Vec::new(),
                next_subscription: 1,
            })),
        }
    }

    /// The data root.
    pub fn root(&self) -> DataRoot {
        self.inner.lock().expect("messaging").root.clone()
    }

    /// Changes the player count used by the rate formulas.
    pub fn set_player_count(&self, players: u64, now_ms: i64) {
        let mut inner = self.inner.lock().expect("messaging");
        inner.players = players;
        let publish_rate = 600 + 240 * players;
        let subscribe_rate = 240;
        inner.publish.set_rate(publish_rate);
        inner.subscribe.set_rate(subscribe_rate);
        inner.publish.refill(now_ms);
        inner.subscribe.refill(now_ms);
    }

    /// The number of active subscriptions.
    pub fn active_subscriptions(&self) -> usize {
        self.inner.lock().expect("messaging").subscriptions.len()
    }

    /// `PublishAsync`.
    pub fn publish_async(
        &self,
        now_ms: i64,
        topic: &str,
        message: &Value,
    ) -> Result<(), ServiceError> {
        if !valid_topic(topic) {
            return Err(ServiceError::symbolic(
                "PublishAsync",
                "topic must be between 1 and 80 characters.",
            ));
        }
        let data_json = json::encode_value_or_null(message)
            .map_err(|_| ServiceError::symbolic("PublishAsync", "message is not serializable."))?;
        if data_json.len() > MESSAGE_LIMIT {
            return Err(ServiceError::symbolic(
                "PublishAsync",
                "message exceeds the 1kB limit.",
            ));
        }
        let (root, server_id) = {
            let mut inner = self.inner.lock().expect("messaging");
            if !inner.publish.try_take(now_ms) {
                return Err(ServiceError::symbolic(
                    "PublishAsync",
                    "message rate exceeded.",
                ));
            }
            (inner.root.clone(), inner.server_id.clone())
        };
        publish_record(&root, &server_id, topic, &data_json, now_ms)
    }

    /// `SubscribeAsync`. The host calls this for a function callback; the
    /// return value is the connection identity.
    pub fn subscribe(&self, now_ms: i64, topic: &str) -> Result<SubscriptionId, ServiceError> {
        if !valid_topic(topic) {
            return Err(ServiceError::symbolic(
                "SubscribeAsync",
                "topic must be between 1 and 80 characters.",
            ));
        }
        let mut inner = self.inner.lock().expect("messaging");
        if !inner.subscribe.try_take(now_ms) {
            return Err(ServiceError::symbolic(
                "SubscribeAsync",
                "subscribe rate exceeded.",
            ));
        }
        let limit = 20 + 8 * inner.players;
        if inner.subscriptions.len() as u64 >= limit {
            return Err(ServiceError::symbolic(
                "SubscribeAsync",
                "subscription limit exceeded.",
            ));
        }
        let persisted = load_cursor(&inner.root, &inner.server_id)
            .map(|cursor| cursor.topics.get(topic).copied().unwrap_or(0))
            .unwrap_or(0);
        let current = topic_max_seq(&inner.root, topic).unwrap_or(0);
        let next_seq = current.max(persisted).saturating_add(1);
        let id = SubscriptionId(inner.next_subscription);
        inner.next_subscription += 1;
        inner.subscriptions.push(SubscriptionState {
            id,
            topic: topic.to_owned(),
            next_seq,
        });
        Ok(id)
    }

    /// Disconnects a subscription immediately.
    pub fn disconnect(&self, id: SubscriptionId) {
        let mut inner = self.inner.lock().expect("messaging");
        inner
            .subscriptions
            .retain(|subscription| subscription.id != id);
    }

    /// Delivers every reachable message at this Heartbeat.
    pub fn deliver(&self, now_ms: i64) -> Vec<Delivery> {
        let mut inner = self.inner.lock().expect("messaging");
        let server_count = live_server_count(&inner.root).max(1) as u64;
        let topic_rate = 40 + 80 * server_count;
        let total_rate = 400 + 200 * server_count;
        for bucket in inner.topic_received.values_mut() {
            bucket.set_rate(topic_rate);
            bucket.refill(now_ms);
        }
        inner.total_received.set_rate(total_rate);
        inner.total_received.refill(now_ms);

        let root = inner.root.clone();
        let subscriptions = inner.subscriptions.clone();
        let mut deliveries = Vec::new();
        let mut positions = Vec::new();
        let mut pruned_topics = BTreeMap::<String, bool>::new();
        let Inner {
            topic_received,
            total_received,
            ..
        } = &mut *inner;
        for subscription in subscriptions {
            let Some(mut records) = topic_records(&root, &subscription.topic) else {
                continue;
            };
            records.sort_by_key(|record| record.seq);
            let topic_bucket = topic_received
                .entry(subscription.topic.clone())
                .or_insert_with(|| RateBucket::new(topic_rate, now_ms));
            let mut next_seq = subscription.next_seq;
            for record in records {
                if record.seq < next_seq {
                    continue;
                }
                if record.sent_ms.saturating_add(MESSAGE_RETENTION_MS) <= now_ms {
                    next_seq = record.seq.saturating_add(1);
                    pruned_topics.insert(subscription.topic.clone(), true);
                    continue;
                }
                let topic_allowed = topic_bucket.try_take(now_ms);
                let total_allowed = total_received.try_take(now_ms);
                if !topic_allowed || !total_allowed {
                    next_seq = record.seq.saturating_add(1);
                    continue;
                }
                let Ok(data) = json::decode(record.data_json.as_bytes()) else {
                    next_seq = record.seq.saturating_add(1);
                    continue;
                };
                deliveries.push(Delivery {
                    subscription: subscription.id,
                    seq: record.seq,
                    data,
                    sent_seconds: record.sent_ms.div_euclid(1_000),
                });
                next_seq = record.seq.saturating_add(1);
            }
            positions.push((subscription.id, next_seq));
        }
        for (id, next_seq) in positions {
            if let Some(state) = inner.subscriptions.iter_mut().find(|state| state.id == id) {
                state.next_seq = next_seq;
            }
        }
        for topic in pruned_topics.keys() {
            let _ = prune_topic(&root, topic, now_ms);
        }
        deliveries
    }

    /// Writes the per-server cursor file after callbacks complete.
    ///
    /// The persisted position is the minimum acknowledged position across
    /// active subscriptions of each topic, so one slow subscription cannot
    /// cause another to replay messages after a restart.
    pub fn persist_cursors(&self) -> Result<(), ServiceError> {
        let inner = self.inner.lock().expect("messaging");
        let mut cursor = load_cursor(&inner.root, &inner.server_id).unwrap_or_default();
        cursor.format = MESSAGING_FORMAT;
        cursor.server_id = inner.server_id.clone();
        let mut minimum: BTreeMap<String, u64> = BTreeMap::new();
        for subscription in &inner.subscriptions {
            let position = subscription.next_seq.saturating_sub(1);
            minimum
                .entry(subscription.topic.clone())
                .and_modify(|current| *current = (*current).min(position))
                .or_insert(position);
        }
        for (topic, position) in minimum {
            cursor
                .topics
                .entry(topic)
                .and_modify(|current| *current = (*current).max(position))
                .or_insert(position);
        }
        let relative = cursor_relative(&inner.server_id);
        let bytes = serde_json::to_vec(&cursor).map_err(|_| ServiceError::internal())?;
        write_atomic(&inner.root.join(relative), &bytes)
            .map_err(|error| ServiceError::symbolic("InternalServerError", error.to_string()))
    }
}

fn valid_topic(topic: &str) -> bool {
    !topic.is_empty() && topic.chars().count() <= TOPIC_LIMIT
}

fn topic_relative(topic: &str) -> String {
    format!("messaging/topics/{}", percent_encode(topic))
}

fn cursor_relative(server_id: &str) -> String {
    format!("messaging/cursors/{}.json", percent_encode(server_id))
}

fn publish_record(
    root: &DataRoot,
    server_id: &str,
    topic: &str,
    data_json: &str,
    now_ms: i64,
) -> Result<(), ServiceError> {
    let directory = topic_relative(topic);
    let lock_target = format!("{directory}/seq");
    root.with_lock(&lock_target, || {
        let names = root
            .list_names(&directory)
            .map_err(|error| ServiceError::symbolic("InternalServerError", error.to_string()))?;
        let mut max_seq = 0u64;
        for name in &names {
            if name.ends_with(".lock") || name.ends_with(".tmp") {
                continue;
            }
            let Some(stem) = name.strip_suffix(".json") else {
                continue;
            };
            if let Ok(seq) = stem.parse::<u64>() {
                let relative = format!("{directory}/{name}");
                if let Ok(Some(record)) = root.read_json::<TopicRecord>(&relative)
                    && record.sent_ms.saturating_add(MESSAGE_RETENTION_MS) <= now_ms
                {
                    let _ = std::fs::remove_file(root.join(&relative));
                    continue;
                }
                max_seq = max_seq.max(seq);
            }
        }
        let seq = max_seq.saturating_add(1);
        let record = TopicRecord {
            format: MESSAGING_FORMAT,
            seq,
            sent_ms: now_ms,
            publisher: server_id.to_owned(),
            data_json: data_json.to_owned(),
        };
        let bytes = serde_json::to_vec(&record).map_err(|_| ServiceError::internal())?;
        let relative = format!("{directory}/{seq:020}.json");
        write_atomic(&root.join(relative), &bytes)
            .map_err(|error| ServiceError::symbolic("InternalServerError", error.to_string()))
    })
}

fn topic_records(root: &DataRoot, topic: &str) -> Option<Vec<TopicRecord>> {
    let directory = topic_relative(topic);
    let names = root.list_names(&directory).ok()?;
    let mut records = Vec::new();
    for name in names {
        if name.ends_with(".lock") || name.ends_with(".tmp") {
            continue;
        }
        let relative = format!("{directory}/{name}");
        if let Ok(Some(record)) = root.read_json::<TopicRecord>(&relative) {
            records.push(record);
        }
    }
    Some(records)
}

fn topic_max_seq(root: &DataRoot, topic: &str) -> Option<u64> {
    topic_records(root, topic)
        .map(|records| records.iter().map(|record| record.seq).max().unwrap_or(0))
}

fn prune_topic(root: &DataRoot, topic: &str, now_ms: i64) -> Result<(), ServiceError> {
    let directory = topic_relative(topic);
    let names = root
        .list_names(&directory)
        .map_err(|error| ServiceError::symbolic("InternalServerError", error.to_string()))?;
    for name in names {
        if name.ends_with(".lock") || name.ends_with(".tmp") {
            continue;
        }
        let relative = format!("{directory}/{name}");
        if let Ok(Some(record)) = root.read_json::<TopicRecord>(&relative)
            && record.sent_ms.saturating_add(MESSAGE_RETENTION_MS) <= now_ms
        {
            let _ = std::fs::remove_file(root.join(&relative));
        }
    }
    Ok(())
}

fn load_cursor(root: &DataRoot, server_id: &str) -> Option<CursorFile> {
    root.read_json::<CursorFile>(cursor_relative(server_id))
        .ok()
        .flatten()
}

fn live_server_count(root: &DataRoot) -> usize {
    root.list_names("messaging/cursors")
        .map(|names| names.iter().filter(|name| name.ends_with(".json")).count())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    const T0: i64 = 1_735_689_600_000;
    static NEXT_ROOT: AtomicU64 = AtomicU64::new(1);

    fn root() -> PathBuf {
        let id = NEXT_ROOT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rbx-services-messaging-{}-{id}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("temp root");
        path
    }

    #[test]
    fn two_processes_share_a_topic() {
        let root = root();
        let p1 = MessagingService::new(&root, "p1", T0);
        let p2 = MessagingService::new(&root, "p2", T0);
        let s1 = p1.subscribe(T0, "T").expect("subscribe");
        let s2 = p2.subscribe(T0, "T").expect("subscribe");

        p1.publish_async(T0 + 100, "T", &Value::str("m1"))
            .expect("publish");
        let p1_deliveries = p1.deliver(T0 + 100);
        let p2_deliveries = p2.deliver(T0 + 100);
        assert_eq!(p1_deliveries.len(), 1);
        assert_eq!(p2_deliveries.len(), 1);
        assert_eq!(p1_deliveries[0].data, Value::str("m1"));
        assert_eq!(p2_deliveries[0].data, Value::str("m1"));
        assert_eq!(p1_deliveries[0].sent_seconds, 1_735_689_600);
        p1.persist_cursors().expect("cursor");
        p2.persist_cursors().expect("cursor");

        // P2 publishes after its own Heartbeat; the next pass on both sees it.
        p2.publish_async(
            T0 + 200,
            "T",
            &Value::Table(crate::value::Table::from_entries([(
                crate::value::TableKey::str("n"),
                Value::Number(1.0),
            )])),
        )
        .expect("publish");
        let p1_deliveries = p1.deliver(T0 + 200);
        let p2_deliveries = p2.deliver(T0 + 200);
        assert_eq!(p1_deliveries.len(), 1);
        assert_eq!(p2_deliveries.len(), 1);
        assert_eq!(
            p1_deliveries[0]
                .data
                .as_table()
                .and_then(|table| table.get_str("n")),
            Some(&Value::Number(1.0))
        );

        // One-kilobyte boundary is measured on the JSON text.
        p1.publish_async(T0 + 300, "T", &Value::str(&"a".repeat(1_022)))
            .expect("exactly 1024 bytes");
        assert_eq!(
            p1.publish_async(T0 + 400, "T", &Value::str(&"a".repeat(1_023)))
                .expect_err("too large")
                .to_string(),
            "PublishAsync: message exceeds the 1kB limit."
        );
        assert_eq!(
            p1.publish_async(T0 + 500, &"t".repeat(81), &Value::str("x"))
                .expect_err("topic")
                .to_string(),
            "PublishAsync: topic must be between 1 and 80 characters."
        );
        assert_eq!(
            p1.subscribe(T0 + 500, &"t".repeat(81))
                .expect_err("topic")
                .to_string(),
            "SubscribeAsync: topic must be between 1 and 80 characters."
        );

        // A subscription that disconnects before the next pass receives none.
        let p3 = MessagingService::new(&root, "p3", T0 + 600);
        let s3 = p3.subscribe(T0 + 600, "T").expect("subscribe");
        p3.disconnect(s3);
        p1.publish_async(T0 + 700, "T", &Value::str("late"))
            .expect("publish");
        assert!(p3.deliver(T0 + 700).is_empty());

        assert_eq!(
            p1.publish_async(
                T0 + 800,
                "T",
                &Value::Unsupported(crate::value::UnsupportedType::Function)
            )
            .expect_err("function")
            .to_string(),
            "PublishAsync: message is not serializable."
        );
        let _ = s1;
        let _ = s2;
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn subscriptions_start_after_registration_and_expire() {
        let root = root();
        let p1 = MessagingService::new(&root, "p1", T0);
        p1.publish_async(T0, "T", &Value::str("before"))
            .expect("publish");
        p1.subscribe(T0 + 10, "T").expect("subscribe");
        assert!(p1.deliver(T0 + 20).is_empty());
        p1.publish_async(T0 + 30, "T", &Value::str("after"))
            .expect("publish");
        let deliveries = p1.deliver(T0 + 40);
        assert_eq!(deliveries.len(), 1);
        assert_eq!(deliveries[0].data, Value::str("after"));

        p1.publish_async(T0 + 100, "T", &Value::str("expires"))
            .expect("publish");
        // The retention check prunes the old record and never delivers it.
        let deliveries = p1.deliver(T0 + 100 + MESSAGE_RETENTION_MS);
        assert!(
            deliveries
                .iter()
                .all(|delivery| delivery.data != Value::str("expires"))
        );
        std::fs::remove_dir_all(root).expect("cleanup");
    }
}
