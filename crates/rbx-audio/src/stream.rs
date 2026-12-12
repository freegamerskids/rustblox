//! Script-visible audio stream buffers.
//!
//! `AudioStreamWriter`, `AudioStreamReader` and `AudioRecorder` in
//! `docs/spec/audio.md` §8.14 are fixed-capacity interleaved buffers that the
//! engine drains at the mixer clock and scripts fill or read through Luau
//! `buffer` arrays. This module holds the plain ring buffer and the window
//! sizing rules; the script bindings live in the integration layer.
//!
//! Every operation is driven by frame counts, never by a wall clock: a host
//! advances the engine by a fixed timestep and the buffer reports what it
//! dropped or could not supply. That makes overrun and underrun deterministic
//! and reproducible.

/// The capacity class of a stream buffer.
///
/// The public reference names the three sizes but does not publish their
/// frame counts. `docs/spec/audio.md` records the chosen sizes: at the 48 kHz
/// mixer rate they are roughly 21 ms, 85 ms and 341 ms, which keep the
/// interactive `Small` window responsive while `Large` trades latency for
/// history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AudioWindowSize {
    /// About 21 ms of history.
    Small,
    /// About 85 ms of history.
    #[default]
    Medium,
    /// About 341 ms of history.
    Large,
}

impl AudioWindowSize {
    /// Frames held by a buffer of this size at the 48 kHz mixer rate.
    #[must_use]
    pub const fn frames(self) -> usize {
        match self {
            Self::Small => 1_024,
            Self::Medium => 4_096,
            Self::Large => 16_384,
        }
    }

    /// The transform length used for `AudioAnalyzer:GetSpectrum`.
    ///
    /// The analyzer window is the same length as a stream buffer, which makes
    /// the bin count a power of two plus one and the bin spacing exactly
    /// `48_000 / frames` hertz.
    #[must_use]
    pub const fn fft_size(self) -> usize {
        self.frames()
    }
}

/// The cumulative counters of one stream buffer.
///
/// They are diagnostics, not script properties: `AudioStreamWriter:Space`
/// and the `Write`/`Read` return values are the script-observable limits.
/// The counters make an overrun or an underrun visible to a test without a
/// wall clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StreamStats {
    /// Frames accepted by [`StreamRing::write`].
    pub written_frames: u64,
    /// Frames supplied by [`StreamRing::read`].
    pub read_frames: u64,
    /// Frames rejected by [`StreamRing::write`] because the buffer was full.
    pub dropped_frames: u64,
    /// Frames missing when [`StreamRing::read`] wanted more than the buffer
    /// held.
    pub underrun_frames: u64,
}

/// A fixed-capacity ring buffer of interleaved `f32` frames.
///
/// The buffer holds whole frames only. A write copies as many frames as fit
/// and counts the rest as dropped; a read copies as many frames as are
/// buffered and counts the shortfall as an underrun. `peek` copies without
/// consuming and never changes the counters.
#[derive(Debug, Clone, PartialEq)]
pub struct StreamRing {
    channels: usize,
    capacity_frames: usize,
    samples: Vec<f32>,
    /// Index of the next frame to read, in `0..capacity_frames`.
    read_frame: usize,
    /// Frames currently stored.
    len: usize,
    stats: StreamStats,
}

impl StreamRing {
    /// Builds an empty ring buffer.
    ///
    /// `channels` and `capacity_frames` are clamped up to 1 so a degenerate
    /// layout still has a well-defined buffer.
    #[must_use]
    pub fn new(channels: usize, capacity_frames: usize) -> Self {
        let channels = channels.max(1);
        let capacity_frames = capacity_frames.max(1);
        Self {
            channels,
            capacity_frames,
            samples: vec![0.0; channels * capacity_frames],
            read_frame: 0,
            len: 0,
            stats: StreamStats::default(),
        }
    }

    /// The ring's channel count.
    #[must_use]
    pub const fn channels(&self) -> usize {
        self.channels
    }

    /// The ring's capacity in frames.
    #[must_use]
    pub const fn capacity_frames(&self) -> usize {
        self.capacity_frames
    }

    /// Frames currently buffered.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Whether the buffer holds no frames.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Frames that can be written before the oldest must be dropped.
    #[must_use]
    pub const fn space(&self) -> usize {
        self.capacity_frames - self.len
    }

    /// The cumulative counters.
    #[must_use]
    pub const fn stats(&self) -> StreamStats {
        self.stats
    }

    /// Replaces the layout and capacity, dropping every buffered frame and
    /// keeping the counters.
    pub fn reconfigure(&mut self, channels: usize, capacity_frames: usize) {
        let channels = channels.max(1);
        let capacity_frames = capacity_frames.max(1);
        if channels == self.channels && capacity_frames == self.capacity_frames {
            return;
        }
        self.channels = channels;
        self.capacity_frames = capacity_frames;
        self.samples = vec![0.0; channels * capacity_frames];
        self.read_frame = 0;
        self.len = 0;
    }

    /// Drops every buffered frame, keeping the counters.
    pub fn clear(&mut self) {
        self.read_frame = 0;
        self.len = 0;
    }

    /// Appends whole frames from an interleaved slice.
    ///
    /// A trailing partial frame is ignored. Returns the number of frames
    /// copied; frames that did not fit are counted as dropped.
    pub fn write(&mut self, frames: &[f32]) -> usize {
        let wanted = frames.len() / self.channels;
        if wanted == 0 {
            return 0;
        }
        if !frames.iter().all(|sample| sample.is_finite()) {
            return 0;
        }
        let take = wanted.min(self.space());
        let start = (self.read_frame + self.len) % self.capacity_frames;
        for frame in 0..take {
            let target = (start + frame) % self.capacity_frames;
            let source = frame * self.channels;
            let destination = target * self.channels;
            self.samples[destination..destination + self.channels]
                .copy_from_slice(&frames[source..source + self.channels]);
        }
        self.len += take;
        self.stats.written_frames += take as u64;
        self.stats.dropped_frames += (wanted - take) as u64;
        take
    }

    /// Consumes whole frames into an interleaved slice.
    ///
    /// Returns the number of frames copied. A request for more than the
    /// buffer holds copies what is there and counts the shortfall as an
    /// underrun.
    pub fn read(&mut self, out: &mut [f32]) -> usize {
        let wanted = out.len() / self.channels;
        if wanted == 0 {
            return 0;
        }
        let take = wanted.min(self.len);
        for frame in 0..take {
            let source = ((self.read_frame + frame) % self.capacity_frames) * self.channels;
            let destination = frame * self.channels;
            out[destination..destination + self.channels]
                .copy_from_slice(&self.samples[source..source + self.channels]);
        }
        self.read_frame = (self.read_frame + take) % self.capacity_frames;
        self.len -= take;
        self.stats.read_frames += take as u64;
        self.stats.underrun_frames += (wanted - take) as u64;
        take
    }

    /// Copies whole frames without consuming them.
    ///
    /// Returns the number of frames copied. The counters are unchanged, so a
    /// repeated peek returns the same samples.
    pub fn peek(&self, out: &mut [f32]) -> usize {
        let wanted = out.len() / self.channels;
        if wanted == 0 {
            return 0;
        }
        let take = wanted.min(self.len);
        for frame in 0..take {
            let source = ((self.read_frame + frame) % self.capacity_frames) * self.channels;
            let destination = frame * self.channels;
            out[destination..destination + self.channels]
                .copy_from_slice(&self.samples[source..source + self.channels]);
        }
        take
    }

    /// Reads one sample at a frame offset from the read head.
    ///
    /// Out-of-range frames and channels return 0, which is also what an
    /// unwritten slot holds.
    #[must_use]
    pub fn sample(&self, frame: usize, channel: usize) -> f32 {
        if frame >= self.len || channel >= self.channels {
            return 0.0;
        }
        let index = (self.read_frame + frame) % self.capacity_frames;
        self.samples[index * self.channels + channel]
    }
}

/// Borrows a ring as a read-only [`crate::source::SampleSource`].
///
/// The source starts at the ring's read head, so a tap that samples it sees
/// the buffered frames in playback order without consuming them.
impl crate::source::SampleSource for StreamRing {
    fn sample_rate(&self) -> u32 {
        48_000
    }

    fn channels(&self) -> usize {
        self.channels
    }

    fn frames(&self) -> u64 {
        self.len as u64
    }

    fn sample(&self, frame: u64, channel: usize) -> f32 {
        let Ok(frame) = usize::try_from(frame) else {
            return 0.0;
        };
        StreamRing::sample(self, frame, channel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_without_losing_order() {
        let mut ring = StreamRing::new(1, 4);
        assert_eq!(ring.write(&[1.0, 2.0, 3.0]), 3);
        let mut out = [0.0; 2];
        assert_eq!(ring.read(&mut out), 2);
        assert_eq!(out, [1.0, 2.0]);
        // The next write wraps past the end of the storage array.
        assert_eq!(ring.write(&[4.0, 5.0, 6.0]), 3);
        let mut all = [0.0; 4];
        assert_eq!(ring.peek(&mut all), 4);
        assert_eq!(all, [3.0, 4.0, 5.0, 6.0]);
        assert_eq!(ring.read(&mut all), 4);
        assert_eq!(all, [3.0, 4.0, 5.0, 6.0]);
        assert!(ring.is_empty());
        assert_eq!(ring.space(), 4);
        assert_eq!(ring.stats().written_frames, 6);
        assert_eq!(ring.stats().read_frames, 6);
        assert_eq!(ring.stats().dropped_frames, 0);
        assert_eq!(ring.stats().underrun_frames, 0);
    }

    #[test]
    fn reports_overrun_and_underrun() {
        let mut ring = StreamRing::new(2, 3);
        // Four stereo frames into a three-frame buffer: one is dropped.
        let written = ring.write(&[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0]);
        assert_eq!(written, 3);
        assert_eq!(ring.stats().dropped_frames, 1);
        assert_eq!(ring.space(), 0);
        // Asking for five frames from a full ring consumes three.
        let mut out = [0.0; 10];
        assert_eq!(ring.read(&mut out), 3);
        assert_eq!(&out[..6], &[0.0, 1.0, 2.0, 3.0, 4.0, 5.0]);
        assert_eq!(ring.stats().underrun_frames, 2);
        // The channel count splits the interleaved slice into frames.
        assert_eq!(ring.read(&mut out[..2]), 0);
        assert_eq!(ring.stats().underrun_frames, 3);
    }

    #[test]
    fn peek_does_not_consume_or_count() {
        let mut ring = StreamRing::new(1, 8);
        ring.write(&[0.25, -0.5]);
        let mut first = [0.0; 2];
        let mut second = [0.0; 4];
        assert_eq!(ring.peek(&mut first), 2);
        assert_eq!(ring.peek(&mut second), 2);
        assert_eq!(first, second[..2]);
        assert_eq!(second, [0.25, -0.5, 0.0, 0.0]);
        assert_eq!(ring.len(), 2);
        assert_eq!(ring.stats().read_frames, 0);
        assert_eq!(ring.stats().underrun_frames, 0);
    }

    #[test]
    fn rejects_non_finite_samples() {
        let mut ring = StreamRing::new(1, 4);
        assert_eq!(ring.write(&[0.0, f32::NAN, 0.0]), 0);
        assert!(ring.is_empty());
    }

    #[test]
    fn reconfigure_and_clear_drop_buffered_frames() {
        let mut ring = StreamRing::new(1, 4);
        ring.write(&[1.0, 2.0, 3.0]);
        ring.clear();
        assert!(ring.is_empty());
        assert_eq!(ring.stats().written_frames, 3);
        ring.write(&[4.0, 5.0]);
        ring.reconfigure(2, 2);
        assert!(ring.is_empty());
        assert_eq!(ring.channels(), 2);
        assert_eq!(ring.capacity_frames(), 2);
    }

    #[test]
    fn window_sizes_are_powers_of_two() {
        for window in [
            AudioWindowSize::Small,
            AudioWindowSize::Medium,
            AudioWindowSize::Large,
        ] {
            assert!(window.frames().is_power_of_two());
            assert_eq!(window.fft_size(), window.frames());
        }
    }
}
