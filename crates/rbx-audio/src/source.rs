//! Decoded sample buffers and the trait that content providers implement.

use std::fmt;

use crate::error::{AudioError, AudioResult};

/// A decoded PCM audio source.
///
/// Asset decoding and device capture are out of this crate's scope; a content
/// provider implements this trait so the mixers can read frames without
/// knowing the codec.
pub trait SampleSource: fmt::Debug {
    /// Samples per second.
    fn sample_rate(&self) -> u32;

    /// Interleaved channel count, at least 1.
    fn channels(&self) -> usize;

    /// Total frame count.
    fn frames(&self) -> u64;

    /// Reads one sample.
    ///
    /// Out-of-range frames and channels return 0, so a truncated source is
    /// silent rather than a panic.
    fn sample(&self, frame: u64, channel: usize) -> f32;

    /// Reads a frame position with linear interpolation.
    ///
    /// `position` is in source frames. A fractional position interpolates
    /// between the two neighbouring frames; the last frame is held for the
    /// fractional part past it.
    fn sample_linear(&self, position: f64, channel: usize) -> f32 {
        if !position.is_finite() || position < 0.0 {
            return 0.0;
        }
        let frames = self.frames();
        if frames == 0 || position >= frames as f64 {
            return 0.0;
        }
        let index = position.floor() as u64;
        let fraction = (position - index as f64) as f32;
        let current = self.sample(index, channel);
        if fraction == 0.0 {
            return current;
        }
        if index + 1 >= frames {
            return current;
        }
        let next = self.sample(index + 1, channel);
        current + (next - current) * fraction
    }
}

/// A decoded PCM buffer held in memory.
#[derive(Debug, Clone, PartialEq)]
pub struct SampleBuffer {
    sample_rate: u32,
    channels: usize,
    samples: Vec<f32>,
}

impl SampleBuffer {
    /// Builds a buffer from interleaved f32 samples.
    ///
    /// Fails when the sample rate or channel count is zero, when the sample
    /// count is not a whole number of frames, or when a sample is NaN or
    /// infinite.
    pub fn new(sample_rate: u32, channels: usize, samples: Vec<f32>) -> AudioResult<Self> {
        if sample_rate == 0 || channels == 0 {
            return Err(AudioError::ChannelMismatch);
        }
        if !samples.len().is_multiple_of(channels) {
            return Err(AudioError::ChannelMismatch);
        }
        if samples.iter().any(|sample| !sample.is_finite()) {
            return Err(AudioError::NotANumber);
        }
        Ok(Self {
            sample_rate,
            channels,
            samples,
        })
    }

    /// Builds a mono buffer.
    pub fn mono(sample_rate: u32, samples: Vec<f32>) -> AudioResult<Self> {
        Self::new(sample_rate, 1, samples)
    }

    /// Samples per second.
    #[must_use]
    pub const fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Interleaved channel count.
    #[must_use]
    pub const fn channels(&self) -> usize {
        self.channels
    }

    /// Interleaved samples.
    #[must_use]
    pub fn samples(&self) -> &[f32] {
        &self.samples
    }

    /// The duration in seconds.
    #[must_use]
    pub fn duration(&self) -> f64 {
        if self.sample_rate == 0 {
            0.0
        } else {
            self.frame_count() as f64 / f64::from(self.sample_rate)
        }
    }

    /// Total frame count.
    #[must_use]
    pub fn frame_count(&self) -> u64 {
        self.samples.len().checked_div(self.channels).unwrap_or(0) as u64
    }
}

impl SampleSource for SampleBuffer {
    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn channels(&self) -> usize {
        self.channels
    }

    fn frames(&self) -> u64 {
        self.frame_count()
    }

    fn sample(&self, frame: u64, channel: usize) -> f32 {
        if channel >= self.channels {
            return 0.0;
        }
        let index = frame as usize * self.channels + channel;
        self.samples.get(index).copied().unwrap_or(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffer_validation_and_reads() {
        let buffer = SampleBuffer::new(2, 2, vec![0.0, 1.0, 0.5, -1.0]).unwrap();
        assert_eq!(buffer.frame_count(), 2);
        assert_eq!(buffer.duration(), 1.0);
        assert_eq!(buffer.sample(0, 1), 1.0);
        assert_eq!(buffer.sample(1, 0), 0.5);
        assert_eq!(buffer.sample(2, 0), 0.0);
        assert_eq!(buffer.sample(0, 2), 0.0);
        assert_eq!(buffer.sample_linear(0.5, 0), 0.25);
        assert_eq!(buffer.sample_linear(1.5, 0), 0.5);
        assert!(SampleBuffer::new(0, 1, vec![0.0]).is_err());
        assert!(SampleBuffer::new(1, 0, vec![]).is_err());
        assert!(SampleBuffer::new(1, 2, vec![0.0]).is_err());
        assert!(SampleBuffer::new(1, 1, vec![f32::NAN]).is_err());
    }
}
