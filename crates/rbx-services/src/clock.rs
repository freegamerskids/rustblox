//! Deterministic service time.
//!
//! Every observable expiry, cache lifetime, budget refill, rate window,
//! teleport wait and throttle queue uses this clock. In test mode the origin
//! is fixed and time advances only through [`ServiceClock::advance_ms`].

/// The default test-mode epoch: 2025-01-01T00:00:00Z in milliseconds.
pub const TEST_EPOCH_MS: i64 = 1_735_689_600_000;

/// A service clock: an origin plus simulated elapsed time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceClock {
    epoch_ms: i64,
    simulated_ms: i64,
}

impl ServiceClock {
    /// Creates a clock at `epoch_ms` with no elapsed time.
    pub fn new(epoch_ms: i64) -> Self {
        Self {
            epoch_ms,
            simulated_ms: 0,
        }
    }

    /// Creates the deterministic test-mode clock.
    pub fn test() -> Self {
        Self::new(TEST_EPOCH_MS)
    }

    /// The origin in milliseconds since the Unix epoch.
    pub fn epoch_ms(&self) -> i64 {
        self.epoch_ms
    }

    /// Changes the origin. Hosts do this before service start.
    pub fn set_epoch_ms(&mut self, epoch_ms: i64) {
        self.epoch_ms = epoch_ms;
    }

    /// The simulated elapsed milliseconds.
    pub fn simulated_ms(&self) -> i64 {
        self.simulated_ms
    }

    /// The current service time in milliseconds.
    pub fn now_ms(&self) -> i64 {
        self.epoch_ms.saturating_add(self.simulated_ms)
    }

    /// Advances service time by `ms` and returns the new time.
    ///
    /// A negative advance is allowed so a test can model a backwards clock
    /// reset; every backend keeps absolute timestamps and simply observes the
    /// new time.
    pub fn advance_ms(&mut self, ms: i64) -> i64 {
        self.simulated_ms = self.simulated_ms.saturating_add(ms);
        self.now_ms()
    }

    /// Sets the simulated elapsed time directly.
    pub fn set_simulated_ms(&mut self, simulated_ms: i64) {
        self.simulated_ms = simulated_ms;
    }
}

impl Default for ServiceClock {
    fn default() -> Self {
        Self::test()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_at_the_test_epoch() {
        let clock = ServiceClock::test();
        assert_eq!(clock.now_ms(), 1_735_689_600_000);
        assert_eq!(clock.now_ms(), TEST_EPOCH_MS);
    }

    #[test]
    fn advances_by_integer_milliseconds() {
        let mut clock = ServiceClock::new(1000);
        assert_eq!(clock.advance_ms(500), 1500);
        assert_eq!(clock.advance_ms(-250), 1250);
    }
}
