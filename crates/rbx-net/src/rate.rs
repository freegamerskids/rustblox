//! Integer token buckets for the client-to-server message rate.
//!
//! Refills are computed in millionths of a message, so a 60 Hz frame loop
//! accumulates the documented 500 messages per second without floating-point
//! rounding.

use crate::error::NetError;

/// One message's cost in the fixed-point token unit.
const ONE_MESSAGE: u64 = 1_000_000;

/// One rate-limited bucket.
#[derive(Debug, Clone)]
pub(crate) struct TokenBucket {
    capacity: u64,
    tokens: u64,
    numerator: u64,
    remainder: u64,
    tick_rate: u64,
}

impl TokenBucket {
    /// Builds a full bucket.
    pub(crate) fn new(capacity: u32, per_second: u32, tick_rate: u32) -> Result<Self, NetError> {
        if capacity == 0 {
            return Err(NetError::InvalidConfig("rate capacity must be positive"));
        }
        if per_second == 0 {
            return Err(NetError::InvalidConfig("message rate must be positive"));
        }
        if tick_rate == 0 {
            return Err(NetError::InvalidConfig("tick rate must be positive"));
        }
        let capacity = u64::from(capacity) * ONE_MESSAGE;
        Ok(Self {
            capacity,
            tokens: capacity,
            numerator: u64::from(per_second) * ONE_MESSAGE,
            remainder: 0,
            tick_rate: u64::from(tick_rate),
        })
    }

    /// Adds one tick's worth of tokens, capped at the capacity.
    pub(crate) fn refill(&mut self) {
        let total = self.remainder + self.numerator;
        self.tokens = (self.tokens + total / self.tick_rate).min(self.capacity);
        self.remainder = total % self.tick_rate;
    }

    /// Takes one message's worth of tokens when available.
    pub(crate) fn try_take(&mut self) -> bool {
        if self.tokens >= ONE_MESSAGE {
            self.tokens -= ONE_MESSAGE;
            true
        } else {
            false
        }
    }
}

/// The three client-to-server buckets.
#[derive(Debug, Clone)]
pub(crate) struct RemoteRate {
    pub(crate) reliable_events: TokenBucket,
    pub(crate) unreliable_events: TokenBucket,
    pub(crate) functions: TokenBucket,
}

impl RemoteRate {
    pub(crate) fn new(per_second: u32, capacity: u32, tick_rate: u32) -> Result<Self, NetError> {
        Ok(Self {
            reliable_events: TokenBucket::new(capacity, per_second, tick_rate)?,
            unreliable_events: TokenBucket::new(capacity, per_second, tick_rate)?,
            functions: TokenBucket::new(capacity, per_second, tick_rate)?,
        })
    }

    pub(crate) fn refill(&mut self) {
        self.reliable_events.refill();
        self.unreliable_events.refill();
        self.functions.refill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bucket_refills_and_exhausts() {
        let mut bucket = TokenBucket::new(2, 1, 1).expect("bucket");
        assert!(bucket.try_take());
        assert!(bucket.try_take());
        assert!(!bucket.try_take());
        bucket.refill();
        assert!(bucket.try_take());
        assert!(!bucket.try_take());
    }

    #[test]
    fn default_60hz_bucket_refills_500_per_second() {
        let mut bucket = TokenBucket::new(500, 500, 60).expect("bucket");
        for _ in 0..500 {
            assert!(bucket.try_take());
        }
        assert!(!bucket.try_take());
        // 60 ticks is one second.
        for _ in 0..60 {
            bucket.refill();
        }
        let mut taken = 0;
        while bucket.try_take() {
            taken += 1;
        }
        assert_eq!(taken, 500);
    }

    #[test]
    fn invalid_configuration_is_rejected() {
        assert!(matches!(
            TokenBucket::new(1, 0, 60),
            Err(NetError::InvalidConfig(_))
        ));
        assert!(matches!(
            TokenBucket::new(1, 1, 0),
            Err(NetError::InvalidConfig(_))
        ));
    }
}
