//! Frame pacing for the windowed client loop.
//!
//! The window loop is driven by the operating system's redraw events, but the
//! achieved frame rate is limited by a [`FrameCap`]. The cap never changes the
//! delta reported to the scheduler: `docs/spec/frame-pipeline.md` defines
//! `frameDelta` as the real wall-clock time between the starts of two frames,
//! so a late frame reports its full lateness even when the cap is the reason a
//! frame runs late.
//!
//! Everything here is pure arithmetic over caller-supplied instants, so the
//! timing rules are unit-testable without a window, GPU or clock.

use std::time::{Duration, Instant};

/// The default frame-rate cap of the windowed client in frames per second.
pub const DEFAULT_FPS_CAP: u32 = 60;

/// A frames-per-second cap.
///
/// A cap of `0` means uncapped: the host renders as fast as redraw events
/// arrive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FrameCap {
    per_second: u32,
}

impl FrameCap {
    /// Creates a cap from a target frame rate.
    pub const fn new(per_second: u32) -> Self {
        Self { per_second }
    }

    /// The target frame rate; `0` means uncapped.
    pub const fn per_second(self) -> u32 {
        self.per_second
    }

    /// The shortest time between two frame starts, or `None` when uncapped.
    ///
    /// The interval is truncated to whole nanoseconds and never zero, so even
    /// an absurdly high cap still advances time between frames.
    pub fn interval(self) -> Option<Duration> {
        if self.per_second == 0 {
            return None;
        }
        let nanos = 1_000_000_000_u64 / u64::from(self.per_second);
        Some(Duration::from_nanos(nanos.max(1)))
    }

    /// The time remaining until the next frame may start.
    ///
    /// Returns `None` when uncapped. A capped clock that is due returns
    /// [`Duration::ZERO`], never an underflow.
    pub fn next_frame_in(self, elapsed: Duration) -> Option<Duration> {
        self.interval()
            .map(|interval| interval.saturating_sub(elapsed))
    }
}

/// The real-time frame clock shared by the window loop and its tests.
///
/// The clock never reads a wall clock itself: every method takes the current
/// [`Instant`] from the caller.
#[derive(Debug, Clone)]
pub struct FrameClock {
    cap: FrameCap,
    last_frame: Option<Instant>,
}

impl FrameClock {
    /// Creates a clock with the given cap and no previous frame.
    pub fn new(cap: FrameCap) -> Self {
        Self {
            cap,
            last_frame: None,
        }
    }

    /// The configured cap.
    pub fn cap(&self) -> FrameCap {
        self.cap
    }

    /// Whether a frame may start at `now`.
    ///
    /// Before the first frame the answer is always yes. An uncapped clock is
    /// always due.
    pub fn is_due(&self, now: Instant) -> bool {
        let Some(interval) = self.cap.interval() else {
            return true;
        };
        match self.last_frame {
            None => true,
            Some(last) => now.saturating_duration_since(last) >= interval,
        }
    }

    /// Starts a frame and returns the real seconds since the previous start.
    ///
    /// The first frame reports `0.0`: there is no previous frame to measure
    /// against. The returned value is not clamped to the cap.
    pub fn begin_frame(&mut self, now: Instant) -> f64 {
        let delta = match self.last_frame {
            Some(last) => now.saturating_duration_since(last).as_secs_f64(),
            None => 0.0,
        };
        self.last_frame = Some(now);
        delta
    }

    /// The time until the next frame may start at `now`.
    ///
    /// `None` means uncapped. `Some(Duration::ZERO)` means due now.
    pub fn next_frame_in(&self, now: Instant) -> Option<Duration> {
        self.cap.interval()?;
        match self.last_frame {
            None => Some(Duration::ZERO),
            Some(last) => self.cap.next_frame_in(now.saturating_duration_since(last)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_FPS_CAP, FrameCap, FrameClock};
    use std::time::{Duration, Instant};

    fn at(base: Instant, millis: u64) -> Instant {
        base + Duration::from_millis(millis)
    }

    #[test]
    fn intervals_are_truncated_nanoseconds() {
        assert_eq!(DEFAULT_FPS_CAP, 60);
        assert_eq!(
            FrameCap::new(60).interval(),
            Some(Duration::from_nanos(16_666_666))
        );
        assert_eq!(
            FrameCap::new(30).interval(),
            Some(Duration::from_nanos(33_333_333))
        );
        assert_eq!(FrameCap::new(0).interval(), None);
        assert_eq!(
            FrameCap::new(u32::MAX).interval(),
            Some(Duration::from_nanos(1))
        );
    }

    #[test]
    fn the_cap_never_underflows_a_wait() {
        let cap = FrameCap::new(60);
        assert_eq!(
            cap.next_frame_in(Duration::ZERO),
            Some(Duration::from_nanos(16_666_666))
        );
        assert_eq!(
            cap.next_frame_in(Duration::from_nanos(16_666_666)),
            Some(Duration::ZERO)
        );
        assert_eq!(
            cap.next_frame_in(Duration::from_secs(1)),
            Some(Duration::ZERO)
        );
        assert_eq!(FrameCap::new(0).next_frame_in(Duration::ZERO), None);
    }

    #[test]
    fn the_first_frame_reports_zero_and_is_due() {
        let now = Instant::now();
        let mut clock = FrameClock::new(FrameCap::new(60));
        assert!(clock.is_due(now));
        assert_eq!(clock.next_frame_in(now), Some(Duration::ZERO));
        assert_eq!(clock.begin_frame(now), 0.0);
        assert!(!clock.is_due(at(now, 10)));
        assert!(clock.is_due(at(now, 17)));
    }

    #[test]
    fn real_delta_is_not_clamped_by_the_cap() {
        let base = Instant::now();
        let mut clock = FrameClock::new(FrameCap::new(10));
        assert_eq!(clock.begin_frame(base), 0.0);

        // A 10 FPS cap is 100 ms, but the frame after 16 ms reports the real
        // 16 ms and the clock still waits the remaining 84 ms.
        let next = base + Duration::from_millis(16);
        assert_eq!(clock.next_frame_in(next), Some(Duration::from_millis(84)));
        assert!(!clock.is_due(next));
        let delta = clock.begin_frame(next);
        assert!((delta - 0.016).abs() < 1e-12, "delta was {delta}");
    }

    #[test]
    fn uncapped_clock_is_always_due() {
        let base = Instant::now();
        let mut clock = FrameClock::new(FrameCap::new(0));
        assert!(clock.is_due(base));
        assert_eq!(clock.next_frame_in(base), None);
        // The delta is still real even without a cap.
        assert_eq!(clock.begin_frame(base), 0.0);
        let later = base + Duration::from_millis(5);
        let delta = clock.begin_frame(later);
        assert!((delta - 0.005).abs() < 1e-12, "delta was {delta}");
    }
}
