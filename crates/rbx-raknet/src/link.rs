//! Deterministic time and an in-memory lossy link for tests.
//!
//! Nothing here touches a socket or a wall clock. A session takes a [`Clock`]
//! and the caller moves datagrams between two sessions through [`LossyLink`].

use std::cell::Cell;
use std::cmp::Ordering;

/// A monotonic millisecond clock supplied by the caller.
///
/// Sessions never read the wall clock themselves.
pub trait Clock {
    /// Milliseconds since an arbitrary fixed origin. Must never go backwards.
    fn now_millis(&self) -> u64;
}

/// A clock advanced explicitly by tests.
#[derive(Debug, Default)]
pub struct ManualClock {
    now: Cell<u64>,
}

impl ManualClock {
    /// Creates a clock at zero.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a clock reading `now`.
    pub fn at(now: u64) -> Self {
        Self {
            now: Cell::new(now),
        }
    }

    /// Moves the clock forward by `milliseconds`.
    pub fn advance(&self, milliseconds: u64) {
        self.now.set(self.now.get().saturating_add(milliseconds));
    }

    /// Sets the clock to `now`.
    pub fn set(&self, now: u64) {
        self.now.set(now);
    }
}

impl Clock for ManualClock {
    fn now_millis(&self) -> u64 {
        self.now.get()
    }
}

/// A small deterministic PRNG (SplitMix64).
#[derive(Debug, Clone)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    /// Creates a generator from `seed`.
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    /// Returns the next 64-bit value.
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut value = self.state;
        value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        value ^ (value >> 31)
    }

    /// Returns a value in `0..bound`, or zero when `bound` is zero.
    pub fn next_below(&mut self, bound: u64) -> u64 {
        if bound == 0 {
            0
        } else {
            self.next_u64() % bound
        }
    }
}

#[derive(Debug, Clone)]
struct InFlight {
    due_ms: u64,
    order: u64,
    payload: Vec<u8>,
}

/// An in-memory link that can drop, duplicate, delay and reorder datagrams.
///
/// Latency jitter is what produces reordering: a datagram sent later can be
/// scheduled to arrive earlier than one sent before it.
#[derive(Debug, Clone)]
pub struct LossyLink {
    latency_ms: u64,
    jitter_ms: u64,
    drop_percent: u8,
    duplicate_percent: u8,
    rng: SplitMix64,
    pending: Vec<InFlight>,
    next_order: u64,
    sent: u64,
    dropped: u64,
    duplicated: u64,
}

impl LossyLink {
    /// A perfect link with the given PRNG seed.
    pub fn new(seed: u64) -> Self {
        Self {
            latency_ms: 10,
            jitter_ms: 0,
            drop_percent: 0,
            duplicate_percent: 0,
            rng: SplitMix64::new(seed),
            pending: Vec::new(),
            next_order: 0,
            sent: 0,
            dropped: 0,
            duplicated: 0,
        }
    }

    /// Sets the base one-way latency in milliseconds.
    pub fn with_latency(mut self, latency_ms: u64) -> Self {
        self.latency_ms = latency_ms;
        self
    }

    /// Sets the maximum random latency added to the base, in milliseconds.
    pub fn with_jitter(mut self, jitter_ms: u64) -> Self {
        self.jitter_ms = jitter_ms;
        self
    }

    /// Sets the per-datagram drop chance in percent (`0..=100`).
    pub fn with_drop_percent(mut self, percent: u8) -> Self {
        self.drop_percent = percent.min(100);
        self
    }

    /// Sets the per-datagram duplication chance in percent (`0..=100`).
    pub fn with_duplicate_percent(mut self, percent: u8) -> Self {
        self.duplicate_percent = percent.min(100);
        self
    }

    /// Datagrams accepted for delivery.
    pub fn sent(&self) -> u64 {
        self.sent
    }

    /// Datagrams silently dropped.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// Extra copies queued by duplication.
    pub fn duplicated(&self) -> u64 {
        self.duplicated
    }

    /// Datagrams still in flight.
    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    /// Queues one datagram for delivery, applying drop and duplication.
    pub fn send(&mut self, now_ms: u64, payload: Vec<u8>) {
        self.sent += 1;
        if self.drop_percent > 0 && self.rng.next_below(100) < u64::from(self.drop_percent) {
            self.dropped += 1;
            return;
        }
        let copies = if self.duplicate_percent > 0
            && self.rng.next_below(100) < u64::from(self.duplicate_percent)
        {
            self.duplicated += 1;
            2
        } else {
            1
        };
        for _ in 0..copies {
            let jitter = if self.jitter_ms > 0 {
                self.rng.next_below(self.jitter_ms + 1)
            } else {
                0
            };
            let due_ms = now_ms
                .saturating_add(self.latency_ms)
                .saturating_add(jitter);
            let order = self.next_order;
            self.next_order += 1;
            self.pending.push(InFlight {
                due_ms,
                order,
                payload: payload.clone(),
            });
        }
    }

    /// Returns every datagram due at `now_ms`, ordered by arrival time.
    pub fn deliver(&mut self, now_ms: u64) -> Vec<Vec<u8>> {
        self.pending
            .sort_by(|left, right| match left.due_ms.cmp(&right.due_ms) {
                Ordering::Equal => left.order.cmp(&right.order),
                other => other,
            });
        let mut delivered = Vec::new();
        let mut index = 0;
        while index < self.pending.len() {
            if self.pending[index].due_ms <= now_ms {
                let datagram = self.pending.remove(index);
                delivered.push(datagram.payload);
            } else {
                index += 1;
            }
        }
        delivered
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_clock_is_deterministic() {
        let clock = ManualClock::new();
        assert_eq!(clock.now_millis(), 0);
        clock.advance(17);
        clock.advance(5);
        assert_eq!(clock.now_millis(), 22);
        clock.set(3);
        assert_eq!(clock.now_millis(), 3);
    }

    #[test]
    fn split_mix_is_stable() {
        let mut rng = SplitMix64::new(42);
        let first: Vec<u64> = (0..4).map(|_| rng.next_u64()).collect();
        let mut again = SplitMix64::new(42);
        let second: Vec<u64> = (0..4).map(|_| again.next_u64()).collect();
        assert_eq!(first, second);
        assert_ne!(first[0], first[1]);
    }

    #[test]
    fn link_drops_and_duplicates_deterministically() {
        let mut link = LossyLink::new(7)
            .with_latency(5)
            .with_drop_percent(50)
            .with_duplicate_percent(50);
        for _ in 0..100 {
            link.send(0, vec![1, 2, 3]);
        }
        assert_eq!(link.sent(), 100);
        assert!(link.dropped() > 0);
        assert!(link.dropped() < 100);
        assert!(link.duplicated() > 0);
        let delivered = link.deliver(5);
        assert!(!delivered.is_empty());
        assert!(delivered.len() <= 200);
    }

    #[test]
    fn jitter_reorders() {
        let mut link = LossyLink::new(11).with_latency(10).with_jitter(50);
        for value in 0..20u8 {
            link.send(0, vec![value]);
        }
        let delivered: Vec<u8> = link.deliver(60).into_iter().map(|d| d[0]).collect();
        assert_eq!(delivered.len(), 20);
        assert_ne!(delivered, (0..20u8).collect::<Vec<u8>>());
    }

    #[test]
    fn nothing_delivers_early() {
        let mut link = LossyLink::new(1).with_latency(10);
        link.send(0, vec![1]);
        assert!(link.deliver(9).is_empty());
        assert_eq!(link.pending(), 1);
        assert_eq!(link.deliver(10), vec![vec![1]]);
        assert!(link.is_empty_now());
    }

    impl LossyLink {
        fn is_empty_now(&self) -> bool {
            self.pending.is_empty()
        }
    }
}
