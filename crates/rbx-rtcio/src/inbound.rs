//! Bounded inbound event queue (rtcio-app.md §16.3–§16.4).
//!
//! Every application event the transport delivers to the caller passes
//! through one FIFO queue. Payload events are admitted only while both an
//! item budget and a payload-byte budget have room:
//!
//! - a reliable message waits for room before it is queued, so a slow consumer
//!   stops the stream reader and QUIC's receive window applies backpressure
//!   instead of memory growing without bound (§16.3);
//! - an unreliable datagram is never waited for: when the queue is full it is
//!   dropped, which is the semantics of an unreliable channel (§16.4);
//! - lifecycle events (`ChannelOpened`, `ReliableClosed`, `ConnectionClosed`)
//!   have reserved space beyond the payload limits. Excessive channel churn
//!   terminates the queue rather than growing it without bound (§16.2).
//!
//! Capacity is released when an event is consumed or when the queue is shut
//! down; both wake a reliable sender waiting for room.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tokio::sync::Notify;

use crate::client::RtcioEvent;

/// Default number of events the inbound queue holds before reliable stream
/// reads wait for the consumer.
pub(crate) const INBOUND_MAX_ITEMS: usize = 4096;

// Reserve space for channel opens and finishes plus one terminal event.
const LIFECYCLE_RESERVE: usize = 1024;

/// Default number of payload bytes the inbound queue holds before reliable
/// stream reads wait for the consumer.
///
/// One framed message is capped at
/// [`DEFAULT_MAX_FRAMED_MESSAGE`](crate::channel::DEFAULT_MAX_FRAMED_MESSAGE);
/// this budget is twice that, so a single maximum-size message always fits and
/// the queue can still hold one more while the consumer drains the first.
pub(crate) const INBOUND_MAX_BYTES: usize = 2 * crate::channel::DEFAULT_MAX_FRAMED_MESSAGE;

// A reliable message that can never fit its own queue would wait forever
// instead of applying backpressure.
const _: () = assert!(
    INBOUND_MAX_BYTES >= crate::channel::DEFAULT_MAX_FRAMED_MESSAGE,
    "the inbound byte budget must fit the framing limit"
);

/// Result of a non-blocking queue insertion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TrySend {
    /// The event is now in the queue.
    Queued,
    /// The queue was open but had no room; the event was not queued.
    Full,
    /// The receiver is gone; the event was not queued.
    Closed,
}

/// The consumer side of [`RecvOutcome`] polling.
#[derive(Debug)]
pub(crate) enum RecvOutcome {
    /// The next event, in FIFO order.
    Event(RtcioEvent),
    /// No event arrived within the timeout.
    Timeout,
    /// The queue is shut down and the buffered events have been consumed.
    Closed,
}

struct State {
    events: VecDeque<RtcioEvent>,
    payload_bytes: usize,
    max_items: usize,
    max_bytes: usize,
    senders: usize,
    closed: bool,
}

impl State {
    fn has_room(&self, payload_bytes: usize) -> bool {
        self.events.len() < self.max_items
            && self.payload_bytes.saturating_add(payload_bytes) <= self.max_bytes
    }

    fn push_payload(&mut self, event: RtcioEvent, payload_bytes: usize) {
        self.payload_bytes += payload_bytes;
        self.events.push_back(event);
    }

    fn pop_event(&mut self) -> Option<RtcioEvent> {
        let event = self.events.pop_front()?;
        let payload_bytes = payload_len(&event).unwrap_or(0);
        debug_assert!(self.payload_bytes >= payload_bytes);
        self.payload_bytes = self.payload_bytes.saturating_sub(payload_bytes);
        Some(event)
    }
}

struct Inner {
    state: Mutex<State>,
    /// Wakes a blocking [`InboundReceiver::recv`].
    ready: Condvar,
    /// Waiters need different amounts of room, so wake all on release.
    changed: Notify,
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn wake_senders(&self) {
        self.changed.notify_waiters();
    }

    fn close(&self) {
        let mut state = self.lock();
        if state.closed {
            return;
        }
        state.closed = true;
        drop(state);
        self.ready.notify_all();
        self.wake_senders();
    }
}

/// Producer side of the inbound queue. Clone it for every task that delivers
/// events; the queue closes when the last clone is dropped.
pub(crate) struct InboundSender {
    queue: Arc<Inner>,
}

impl Clone for InboundSender {
    fn clone(&self) -> Self {
        Self::from_queue(Arc::clone(&self.queue))
    }
}

impl InboundSender {
    fn from_queue(queue: Arc<Inner>) -> Self {
        queue.lock().senders += 1;
        Self { queue }
    }

    /// Wait until the event can be queued.
    ///
    /// Returns `false` only when the queue has been shut down; a reliable
    /// stream reader then stops instead of dropping the message.
    pub(crate) async fn send_payload(&self, event: RtcioEvent) -> bool {
        let payload_bytes = payload_len(&event).unwrap_or(0);
        loop {
            // notify_waiters also reaches futures created but not yet polled.
            let changed = self.queue.changed.notified();
            {
                let mut state = self.queue.lock();
                if state.closed {
                    return false;
                }
                if state.has_room(payload_bytes) {
                    state.push_payload(event, payload_bytes);
                    drop(state);
                    self.queue.ready.notify_one();
                    return true;
                }
            }
            changed.await;
        }
    }

    /// Allocate the datagram copy only after admission to the queue.
    pub(crate) fn try_send_datagram(&self, app: u8, channel: u32, payload: &[u8]) -> TrySend {
        self.try_push(payload.len(), || RtcioEvent::Datagram {
            app,
            channel,
            payload: payload.to_vec(),
        })
    }

    #[cfg(test)]
    fn try_push_payload(&self, event: RtcioEvent) -> TrySend {
        self.try_push(payload_len(&event).unwrap_or(0), || event)
    }

    fn try_push(&self, payload_bytes: usize, event: impl FnOnce() -> RtcioEvent) -> TrySend {
        let mut state = self.queue.lock();
        if state.closed {
            return TrySend::Closed;
        }
        if !state.has_room(payload_bytes) {
            return TrySend::Full;
        }
        state.push_payload(event(), payload_bytes);
        drop(state);
        self.queue.ready.notify_one();
        TrySend::Queued
    }

    /// Preserve FIFO even on overflow. A terminal event seals the queue so
    /// later stream callbacks cannot enqueue data after connection closure.
    pub(crate) fn send_lifecycle(&self, event: RtcioEvent) -> bool {
        let mut state = self.queue.lock();
        if state.closed {
            return false;
        }
        let terminal = matches!(event, RtcioEvent::ConnectionClosed { .. });
        let overflow = !terminal && state.events.len() >= state.max_items + LIFECYCLE_RESERVE;
        state.events.push_back(if overflow {
            RtcioEvent::ConnectionClosed {
                application_code: None,
                reason: "inbound channel event limit exceeded".into(),
            }
        } else {
            event
        });
        state.closed = terminal || overflow;
        drop(state);
        self.queue.ready.notify_one();
        if terminal || overflow {
            self.queue.wake_senders();
        }
        !overflow
    }
}

impl Drop for InboundSender {
    fn drop(&mut self) {
        let mut state = self.queue.lock();
        state.senders -= 1;
        if state.senders > 0 {
            return;
        }
        state.closed = true;
        drop(state);
        self.queue.ready.notify_all();
        self.queue.wake_senders();
    }
}

/// Consumer side of the inbound queue.
pub(crate) struct InboundReceiver {
    queue: Arc<Inner>,
    /// Serialises concurrent [`InboundReceiver::recv`] calls, matching the
    /// transport's single-consumer contract.
    consumer: Mutex<()>,
}

impl InboundReceiver {
    /// Wait up to `timeout` for the next event.
    pub(crate) fn recv(&self, timeout: Duration) -> RecvOutcome {
        let _consumer = self
            .consumer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let deadline = Instant::now().checked_add(timeout);
        let mut state = self.queue.lock();
        loop {
            if let Some(event) = state.pop_event() {
                drop(state);
                self.queue.wake_senders();
                return RecvOutcome::Event(event);
            }
            if state.closed {
                return RecvOutcome::Closed;
            }
            state = match deadline {
                Some(deadline) => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return RecvOutcome::Timeout;
                    }
                    self.queue
                        .ready
                        .wait_timeout(state, remaining)
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .0
                }
                None => self
                    .queue
                    .ready
                    .wait(state)
                    .unwrap_or_else(|poisoned| poisoned.into_inner()),
            };
        }
    }

    /// Shut the queue down and wake every blocked sender; buffered events
    /// remain readable.
    pub(crate) fn close(&self) {
        self.queue.close();
    }
}

impl Drop for InboundReceiver {
    fn drop(&mut self) {
        self.queue.close();
    }
}

/// Create a bounded inbound queue with the default budgets.
pub(crate) fn inbound_channel() -> (InboundSender, InboundReceiver) {
    inbound_channel_with_limits(INBOUND_MAX_ITEMS, INBOUND_MAX_BYTES)
}

fn inbound_channel_with_limits(
    max_items: usize,
    max_bytes: usize,
) -> (InboundSender, InboundReceiver) {
    let queue = Arc::new(Inner {
        state: Mutex::new(State {
            events: VecDeque::new(),
            payload_bytes: 0,
            max_items,
            max_bytes,
            senders: 0,
            closed: false,
        }),
        ready: Condvar::new(),
        changed: Notify::new(),
    });
    (
        InboundSender::from_queue(queue.clone()),
        InboundReceiver {
            queue,
            consumer: Mutex::new(()),
        },
    )
}

fn payload_len(event: &RtcioEvent) -> Option<usize> {
    match event {
        RtcioEvent::Datagram { payload, .. } => Some(payload.len()),
        RtcioEvent::ReliableData { data, .. } => Some(data.len()),
        RtcioEvent::ChannelOpened { .. }
        | RtcioEvent::ReliableClosed { .. }
        | RtcioEvent::ConnectionClosed { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use std::task::{Context, Poll, Waker};

    use super::*;
    use crate::APP_REPLICATION;

    fn data(bytes: &[u8], stream: u64) -> RtcioEvent {
        RtcioEvent::ReliableData {
            app: APP_REPLICATION,
            channel: 0,
            stream,
            data: bytes.to_vec(),
        }
    }

    fn datagram(bytes: &[u8]) -> RtcioEvent {
        RtcioEvent::Datagram {
            app: APP_REPLICATION,
            channel: 0,
            payload: bytes.to_vec(),
        }
    }

    fn opened() -> RtcioEvent {
        RtcioEvent::ChannelOpened {
            app: APP_REPLICATION,
            channel: 0,
            stream: 7,
        }
    }

    fn stream_closed() -> RtcioEvent {
        RtcioEvent::ReliableClosed {
            app: APP_REPLICATION,
            channel: 0,
            stream: 7,
        }
    }

    fn connection_closed() -> RtcioEvent {
        RtcioEvent::ConnectionClosed {
            application_code: None,
            reason: "test".to_owned(),
        }
    }

    fn next(rx: &InboundReceiver) -> RtcioEvent {
        match rx.recv(Duration::ZERO) {
            RecvOutcome::Event(event) => event,
            other => panic!("expected an event, got {other:?}"),
        }
    }

    fn assert_empty(rx: &InboundReceiver) {
        assert!(
            matches!(rx.recv(Duration::ZERO), RecvOutcome::Timeout),
            "queue should be empty"
        );
    }

    #[test]
    fn item_pressure_preserves_fifo_and_recovers_on_consumption() {
        let (tx, rx) = inbound_channel_with_limits(2, 1024);
        assert_eq!(tx.try_push_payload(data(b"one", 1)), TrySend::Queued);
        assert_eq!(tx.try_push_payload(data(b"two", 1)), TrySend::Queued);
        assert_eq!(tx.try_push_payload(data(b"three", 1)), TrySend::Full);

        assert_eq!(next(&rx), data(b"one", 1));
        assert_eq!(tx.try_push_payload(data(b"three", 1)), TrySend::Queued);
        assert_eq!(next(&rx), data(b"two", 1));
        assert_eq!(next(&rx), data(b"three", 1));
        assert_empty(&rx);
    }

    #[test]
    fn byte_budget_blocks_and_releases_by_exact_payload_size() {
        let (tx, rx) = inbound_channel_with_limits(16, 100);
        assert_eq!(tx.try_push_payload(data(&[1; 60], 1)), TrySend::Queued);
        assert_eq!(tx.try_push_payload(data(&[2; 60], 1)), TrySend::Full);
        assert_eq!(tx.try_push_payload(data(&[3; 40], 1)), TrySend::Queued);
        // Full at exactly 100 bytes.
        assert_eq!(tx.try_push_payload(data(&[4; 1], 1)), TrySend::Full);

        assert_eq!(next(&rx), data(&[1; 60], 1));
        assert_eq!(tx.try_push_payload(data(&[2; 60], 1)), TrySend::Queued);
        assert_eq!(next(&rx), data(&[3; 40], 1));
        assert_eq!(next(&rx), data(&[2; 60], 1));
        assert_empty(&rx);
    }

    #[test]
    fn full_queue_drops_datagrams_and_accepts_them_after_recovery() {
        let (tx, rx) = inbound_channel_with_limits(2, 100);
        assert_eq!(tx.try_push_payload(data(b"first", 1)), TrySend::Queued);
        let send = |payload: &[u8]| tx.try_send_datagram(APP_REPLICATION, 0, payload);
        assert_eq!(send(&[7; 60]), TrySend::Queued);
        assert_eq!(send(&[8; 1]), TrySend::Full);

        assert_eq!(next(&rx), data(b"first", 1));
        assert_eq!(next(&rx), datagram(&[7; 60]));
        assert_empty(&rx);

        // Byte budget, not the item budget, rejects this one.
        assert_eq!(send(&[9; 60]), TrySend::Queued);
        assert_eq!(send(&[10; 41]), TrySend::Full);
        assert_eq!(next(&rx), datagram(&[9; 60]));
    }

    #[test]
    fn lifecycle_events_bypass_a_full_queue_in_fifo_order() {
        let (tx, rx) = inbound_channel_with_limits(1, 8);
        assert_eq!(tx.try_push_payload(data(b"12345678", 1)), TrySend::Queued);
        assert_eq!(tx.try_push_payload(data(b"x", 1)), TrySend::Full);

        assert!(tx.send_lifecycle(opened()));
        assert!(tx.send_lifecycle(stream_closed()));
        assert!(tx.send_lifecycle(connection_closed()));

        assert!(!tx.send_lifecycle(opened()));
        assert_eq!(next(&rx), data(b"12345678", 1));
        assert_eq!(next(&rx), opened());
        assert_eq!(next(&rx), stream_closed());
        assert_eq!(next(&rx), connection_closed());
        assert!(matches!(rx.recv(Duration::ZERO), RecvOutcome::Closed));
    }

    #[test]
    fn closing_one_stream_reader_leaves_other_readers_live() {
        let (tx, rx) = inbound_channel_with_limits(1, 8);
        let other = tx.clone();
        drop(tx);
        assert_eq!(other.try_push_payload(data(b"ok", 2)), TrySend::Queued);
        drop(other);
        assert_eq!(next(&rx), data(b"ok", 2));
        assert!(matches!(rx.recv(Duration::ZERO), RecvOutcome::Closed));
    }

    #[test]
    fn excess_lifecycle_events_report_one_terminal_error() {
        let (tx, rx) = inbound_channel_with_limits(1, 8);
        for _ in 0..=LIFECYCLE_RESERVE {
            assert!(tx.send_lifecycle(opened()));
        }
        assert!(!tx.send_lifecycle(opened()));
        for _ in 0..=LIFECYCLE_RESERVE {
            assert_eq!(next(&rx), opened());
        }
        assert!(matches!(next(&rx), RtcioEvent::ConnectionClosed { .. }));
        assert!(matches!(rx.recv(Duration::ZERO), RecvOutcome::Closed));
    }

    #[test]
    fn draining_buffered_events_ends_in_closed_after_senders_drop() {
        let (tx, rx) = inbound_channel_with_limits(4, 64);
        assert_eq!(tx.try_push_payload(data(b"last", 1)), TrySend::Queued);
        assert!(tx.send_lifecycle(connection_closed()));
        drop(tx);

        assert_eq!(next(&rx), data(b"last", 1));
        assert_eq!(next(&rx), connection_closed());
        assert!(matches!(rx.recv(Duration::ZERO), RecvOutcome::Closed));
    }

    #[test]
    fn reliable_send_waits_for_a_pop_then_completes() {
        let (tx, rx) = inbound_channel_with_limits(1, 64);
        assert_eq!(tx.try_push_payload(data(b"first", 1)), TrySend::Queued);

        let mut blocked = Box::pin(tx.send_payload(data(b"second", 1)));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(blocked.as_mut().poll(&mut cx).is_pending());

        assert_eq!(next(&rx), data(b"first", 1));
        assert_eq!(blocked.as_mut().poll(&mut cx), Poll::Ready(true));
        assert_eq!(next(&rx), data(b"second", 1));
        assert_empty(&rx);
    }

    #[test]
    fn shutdown_wakes_a_waiting_reliable_send() {
        let (tx, rx) = inbound_channel_with_limits(1, 64);
        assert_eq!(tx.try_push_payload(data(b"first", 1)), TrySend::Queued);

        let mut blocked = Box::pin(tx.send_payload(data(b"second", 1)));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(blocked.as_mut().poll(&mut cx).is_pending());

        drop(rx);
        assert_eq!(blocked.as_mut().poll(&mut cx), Poll::Ready(false));
        // The sender observes the shutdown instead of queueing.
        assert_eq!(tx.try_push_payload(data(b"third", 1)), TrySend::Closed);
        assert_eq!(tx.try_send_datagram(0, 0, b"d"), TrySend::Closed);
        assert!(!tx.send_lifecycle(opened()));
    }
}
