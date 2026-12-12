//! System audio output for the windowed client.
//!
//! The engine mixer produces interleaved stereo `f32` at a fixed
//! [`engine::AUDIO_SAMPLE_RATE`]. [`AudioOutput`] pulls that mix from the frame
//! loop, resamples it to the device rate with a streaming linear resampler and
//! hands it to cpal through a bounded single-producer/single-consumer ring
//! buffer.
//!
//! Threading is deliberately asymmetric:
//!
//! - the frame loop is the only producer; it calls [`AudioOutput::pump`] once
//!   per presented frame and only writes to the ring;
//! - cpal's callback is the only consumer; it only reads from the ring and
//!   writes the device buffer, so it never waits for the frame loop;
//! - an empty ring is an underrun and becomes silence, not a block.
//!
//! The mixer rate is not forced onto the device. A device running at 44.1 kHz
//! receives linearly interpolated 48 kHz samples, so playback keeps the
//! wall-clock pace of the frame loop regardless of the hardware rate.
//!
//! A missing device, a stream that cannot be built and a device that is lost
//! while running all degrade to silence with an [`AudioWarning`]. They never
//! stop the frame loop and never become a fatal [`super::PlayError`]. `--mute`
//! skips device discovery altogether.

use std::fmt;
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};

use crate::engine;

/// Device frames the ring is topped up to on every pump, in milliseconds.
const TARGET_FILL_MILLIS: u64 = 60;
/// Ring capacity in milliseconds of device audio.
const RING_CAPACITY_MILLIS: u64 = 500;
/// Largest number of mixer frames rendered by one pump chunk.
const MAX_RENDER_FRAMES: usize = 8_192;
/// Pump chunks per call; bounds frame work when the ring cannot reach target.
const MAX_PUMP_CHUNKS: usize = 2;
/// Extra mixer frames rendered to keep the interpolator supplied.
const RESAMPLER_MARGIN_FRAMES: usize = 2;
/// Mixer frames rendered per block by the null backend and recorder.
pub(crate) const NULL_BLOCK_FRAMES: usize = 1_024;
/// The mixer rate the recorder writes, in hertz.
const CAPTURE_SAMPLE_RATE: u32 = 48_000;
/// The recorder's channel count (stereo).
const CAPTURE_CHANNELS: u16 = 2;
/// The recorder's bits per sample (signed 16-bit PCM).
const CAPTURE_BITS: u16 = 16;

/// Which output backend `player play` uses for the mixer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AudioMode {
    /// Open the default system output device.
    #[default]
    Auto,
    /// Render the mix without a device; the frame clock drives the mixer and
    /// `--audio-capture` can record it.
    Null,
}

impl AudioMode {
    /// Parses the `--audio` value.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "auto" | "device" => Some(Self::Auto),
            "null" | "off" | "none" => Some(Self::Null),
            _ => None,
        }
    }

    /// The name used by the command line.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Null => "null",
        }
    }
}

/// The recorder's file writer and accounting.
///
/// The header is written first with placeholder sizes and patched on
/// [`WavCapture::finish`], so a long run never buffers the whole recording in
/// memory. Samples are interleaved stereo 48 kHz signed 16-bit PCM.
#[derive(Debug)]
struct WavCapture {
    writer: BufWriter<File>,
    data_bytes: u32,
    finished: bool,
    bytes: Vec<u8>,
}

impl WavCapture {
    /// Creates the recording file and writes the header.
    fn create(path: &Path) -> Result<Self, String> {
        if path.as_os_str().is_empty() {
            return Err("the audio capture path cannot be empty".to_owned());
        }
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("could not create {}: {error}", parent.display()))?;
        }
        let file = File::create(path)
            .map_err(|error| format!("could not create {}: {error}", path.display()))?;
        let mut capture = Self {
            writer: BufWriter::new(file),
            data_bytes: 0,
            finished: false,
            bytes: Vec::new(),
        };
        capture.write_header()?;
        Ok(capture)
    }

    fn write_header(&mut self) -> Result<(), String> {
        let data_bytes = self.data_bytes;
        write_wav_header(&mut self.writer, data_bytes)
            .map_err(|error| format!("could not write the audio capture header: {error}"))
    }

    /// Appends interleaved stereo frames, truncating a partial frame.
    fn push(&mut self, samples: &[f32]) {
        if self.finished {
            return;
        }
        self.bytes.clear();
        self.bytes.reserve(samples.len() * 2);
        for frame in samples.as_chunks::<2>().0 {
            for sample in frame {
                let value = if sample.is_finite() {
                    (sample.clamp(-1.0, 1.0) * 32_767.0).round() as i16
                } else {
                    0
                };
                self.bytes.extend_from_slice(&value.to_le_bytes());
            }
        }
        let written = self.bytes.len() as u32;
        if u64::from(written) > u64::from(u32::MAX) - u64::from(self.data_bytes) {
            return;
        }
        if self.writer.write_all(&self.bytes).is_ok() {
            self.data_bytes += written;
        }
    }

    /// Flushes the samples and patches the header sizes.
    fn finish(&mut self) -> Result<(), String> {
        if self.finished {
            return Ok(());
        }
        self.finished = true;
        self.writer
            .flush()
            .map_err(|error| format!("could not flush the audio capture: {error}"))?;
        self.writer
            .seek(SeekFrom::Start(0))
            .map_err(|error| format!("could not rewrite the audio capture header: {error}"))?;
        self.write_header()?;
        self.writer
            .flush()
            .map_err(|error| format!("could not finish the audio capture: {error}"))
    }
}

impl Drop for WavCapture {
    fn drop(&mut self) {
        // A run that ends through an error still leaves a well-formed file.
        let _ = self.finish();
    }
}

/// Writes a canonical PCM WAVE header for `data_bytes` of sample data.
fn write_wav_header(writer: &mut impl Write, data_bytes: u32) -> std::io::Result<()> {
    let block_align = CAPTURE_CHANNELS * CAPTURE_BITS / 8;
    let byte_rate = CAPTURE_SAMPLE_RATE * u32::from(block_align);
    let mut header = Vec::with_capacity(44);
    header.extend_from_slice(b"RIFF");
    header.extend_from_slice(&(36_u32.saturating_add(data_bytes)).to_le_bytes());
    header.extend_from_slice(b"WAVEfmt ");
    header.extend_from_slice(&16_u32.to_le_bytes());
    header.extend_from_slice(&1_u16.to_le_bytes());
    header.extend_from_slice(&CAPTURE_CHANNELS.to_le_bytes());
    header.extend_from_slice(&CAPTURE_SAMPLE_RATE.to_le_bytes());
    header.extend_from_slice(&byte_rate.to_le_bytes());
    header.extend_from_slice(&block_align.to_le_bytes());
    header.extend_from_slice(&CAPTURE_BITS.to_le_bytes());
    header.extend_from_slice(b"data");
    header.extend_from_slice(&data_bytes.to_le_bytes());
    writer.write_all(&header)
}

/// A non-fatal problem with the system audio output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AudioWarning {
    /// No output device or stream was available; playback is silent.
    Unavailable(String),
    /// The open output stream reported an error; playback continues muted.
    DeviceLost(String),
}

impl fmt::Display for AudioWarning {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(message) => {
                write!(
                    formatter,
                    "system audio output unavailable ({message}); playback is muted"
                )
            }
            Self::DeviceLost(message) => {
                write!(
                    formatter,
                    "audio output device lost ({message}); playback continues muted"
                )
            }
        }
    }
}

/// The number of device frames a ring is topped up to.
#[must_use]
fn target_fill_frames(device_rate: u32) -> usize {
    let frames = u64::from(device_rate) * TARGET_FILL_MILLIS / 1_000;
    usize::try_from(frames).unwrap_or(usize::MAX).max(1)
}

/// The ring capacity for one device rate.
#[must_use]
fn ring_capacity_frames(device_rate: u32) -> usize {
    let frames = u64::from(device_rate) * RING_CAPACITY_MILLIS / 1_000;
    usize::try_from(frames).unwrap_or(usize::MAX).max(1)
}

/// How many mixer frames are needed to produce `missing` device frames.
///
/// The ratio is `mixer_rate / device_rate`; two extra frames cover the
/// resampler's interpolation state. The result is capped so one pump cannot
/// stall a frame on a pathological request.
#[must_use]
fn source_frames_for_missing(missing: usize, device_rate: u32) -> usize {
    if missing == 0 || device_rate == 0 {
        return 0;
    }
    let numerator =
        u128::try_from(missing).unwrap_or(u128::MAX) * u128::from(engine::AUDIO_SAMPLE_RATE);
    let denominator = u128::from(device_rate);
    let frames = numerator.div_ceil(denominator);
    if frames > MAX_RENDER_FRAMES as u128 {
        return MAX_RENDER_FRAMES;
    }
    (frames as usize)
        .saturating_add(RESAMPLER_MARGIN_FRAMES)
        .min(MAX_RENDER_FRAMES)
}

/// A bounded single-producer/single-consumer ring of stereo frames.
///
/// Samples are stored as the bit patterns of `f32` in atomics, so neither side
/// needs a lock or `unsafe` storage. The producer writes whole frames before
/// publishing the write index; the consumer reads the write index before
/// copying a frame. A full ring rejects the frame instead of blocking.
#[derive(Debug)]
pub(crate) struct StereoRing {
    slots: Box<[AtomicU32]>,
    capacity: usize,
    read: AtomicUsize,
    write: AtomicUsize,
}

impl StereoRing {
    /// Creates a ring holding at most `capacity_frames` stereo frames.
    #[must_use]
    pub(crate) fn new(capacity_frames: usize) -> Self {
        let capacity = capacity_frames.max(1);
        let slots = (0..capacity.saturating_mul(2))
            .map(|_| AtomicU32::new(0))
            .collect::<Vec<_>>()
            .into_boxed_slice();
        Self {
            slots,
            capacity,
            read: AtomicUsize::new(0),
            write: AtomicUsize::new(0),
        }
    }

    /// The number of frames currently readable.
    #[must_use]
    pub(crate) fn readable_frames(&self) -> usize {
        self.write
            .load(Ordering::Acquire)
            .wrapping_sub(self.read.load(Ordering::Relaxed))
    }

    /// Pushes one stereo frame, or returns `false` when the ring is full.
    pub(crate) fn push_frame(&self, frame: [f32; 2]) -> bool {
        let write = self.write.load(Ordering::Relaxed);
        let read = self.read.load(Ordering::Acquire);
        if write.wrapping_sub(read) >= self.capacity {
            return false;
        }
        let slot = (write % self.capacity) * 2;
        self.slots[slot].store(sanitize(frame[0]).to_bits(), Ordering::Relaxed);
        self.slots[slot + 1].store(sanitize(frame[1]).to_bits(), Ordering::Relaxed);
        self.write.store(write.wrapping_add(1), Ordering::Release);
        true
    }

    /// Pushes interleaved stereo samples, returning the frames written.
    pub(crate) fn push_interleaved(&self, samples: &[f32]) -> usize {
        let mut written = 0;
        for frame in samples.as_chunks::<2>().0 {
            if !self.push_frame([frame[0], frame[1]]) {
                break;
            }
            written += 1;
        }
        written
    }

    /// Pops one stereo frame, or returns `None` on an underrun.
    pub(crate) fn pop_frame(&self) -> Option<[f32; 2]> {
        let read = self.read.load(Ordering::Relaxed);
        let write = self.write.load(Ordering::Acquire);
        if read == write {
            return None;
        }
        let slot = (read % self.capacity) * 2;
        let left = f32::from_bits(self.slots[slot].load(Ordering::Relaxed));
        let right = f32::from_bits(self.slots[slot + 1].load(Ordering::Relaxed));
        self.read.store(read.wrapping_add(1), Ordering::Release);
        Some([left, right])
    }

    /// Pops interleaved stereo frames into `out`, returning the frames read.
    ///
    /// The tail of `out` that was not filled is left untouched, so the device
    /// callback's silence buffer becomes the underrun output.
    pub(crate) fn pop_into(&self, out: &mut [f32]) -> usize {
        let mut read = 0;
        for frame in out.as_chunks_mut::<2>().0 {
            let Some([left, right]) = self.pop_frame() else {
                break;
            };
            frame[0] = left;
            frame[1] = right;
            read += 1;
        }
        read
    }
}

/// Replaces non-finite samples and clamps to the device range.
fn sanitize(sample: f32) -> f32 {
    if sample.is_finite() {
        sample.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

/// A streaming linear-interpolation stereo resampler.
///
/// One source frame is pushed at a time; zero or more destination frames are
/// emitted. The fractional position and the previous source frame carry across
/// blocks, so chunk boundaries introduce no discontinuity. The step is the
/// number of source frames per destination frame.
#[derive(Debug)]
pub(crate) struct StereoResampler {
    step: f64,
    position: f64,
    previous: [f32; 2],
    started: bool,
}

impl StereoResampler {
    /// Creates a resampler from `mixer_rate` to `device_rate` hertz.
    #[must_use]
    pub(crate) fn new(mixer_rate: u32, device_rate: u32) -> Self {
        let step = if mixer_rate > 0 && device_rate > 0 {
            f64::from(mixer_rate) / f64::from(device_rate)
        } else {
            1.0
        };
        Self {
            step,
            position: 0.0,
            previous: [0.0; 2],
            started: false,
        }
    }

    /// Resamples interleaved stereo `input` into interleaved stereo `out`.
    pub(crate) fn resample_block(&mut self, input: &[f32], out: &mut Vec<f32>) {
        for frame in input.as_chunks::<2>().0 {
            self.push_frame([frame[0], frame[1]], out);
        }
    }

    fn push_frame(&mut self, frame: [f32; 2], out: &mut Vec<f32>) {
        if !self.started {
            self.started = true;
            self.previous = frame;
            self.position = self.step;
            out.extend_from_slice(&frame);
            return;
        }
        while self.position < 1.0 {
            let fraction = self.position as f32;
            let left = self.previous[0] + (frame[0] - self.previous[0]) * fraction;
            let right = self.previous[1] + (frame[1] - self.previous[1]) * fraction;
            out.push(sanitize(left));
            out.push(sanitize(right));
            self.position += self.step;
        }
        self.position -= 1.0;
        self.previous = frame;
        if self.position == 0.0 {
            out.extend_from_slice(&frame);
            self.position = self.step;
        }
    }
}

/// The system output stream and the producer side of its ring.
pub(crate) struct AudioOutput {
    ring: Option<Arc<StereoRing>>,
    resampler: StereoResampler,
    device_rate: u32,
    stream: Option<cpal::Stream>,
    lost: Arc<Mutex<Option<String>>>,
    pending: Option<AudioWarning>,
    /// A system device stream is open and the ring is being topped up.
    active: bool,
    /// Render on the frame clock without a device.
    null: bool,
    /// Mixer frames the frame clock still owes the null renderer.
    owed: f64,
    /// Stereo 48 kHz recording, when `--audio-capture` was supplied.
    capture: Option<WavCapture>,
    scratch: Vec<f32>,
}

impl fmt::Debug for AudioOutput {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AudioOutput")
            .field("device_rate", &self.device_rate)
            .field("active", &self.active)
            .field("null", &self.null)
            .field("capturing", &self.capture.is_some())
            .field("stream_open", &self.stream.is_some())
            .field(
                "fill_frames",
                &self.ring.as_ref().map(|ring| ring.readable_frames()),
            )
            .finish_non_exhaustive()
    }
}

impl AudioOutput {
    /// Opens the output backend named by `mode`, unless `mute` or `capture`
    /// asks for a silent host.
    ///
    /// A recording always runs on the null backend so its frames are exactly
    /// the frame clock's, regardless of hardware. Opening a device never
    /// fails: a missing device, an unusable configuration or a stream that
    /// cannot start leaves the output inactive and queues a warning for
    /// [`AudioOutput::take_warning`]. A capture file that cannot be created is
    /// the only hard error.
    pub(crate) fn new(
        mute: bool,
        mode: AudioMode,
        capture: Option<PathBuf>,
    ) -> Result<Self, String> {
        let capture = capture.as_deref().map(WavCapture::create).transpose()?;
        if mode == AudioMode::Null || capture.is_some() {
            return Ok(Self::silent(None, true, capture));
        }
        if mute {
            return Ok(Self::silent(None, false, None));
        }
        match open_stream() {
            Ok((stream, ring, lost, device_rate)) => Ok(Self {
                ring: Some(ring),
                resampler: StereoResampler::new(engine::AUDIO_SAMPLE_RATE, device_rate),
                device_rate,
                stream: Some(stream),
                lost,
                pending: None,
                active: true,
                null: false,
                owed: 0.0,
                capture,
                scratch: Vec::new(),
            }),
            Err(message) => Ok(Self::silent(
                Some(AudioWarning::Unavailable(message)),
                false,
                capture,
            )),
        }
    }

    fn silent(warning: Option<AudioWarning>, null: bool, capture: Option<WavCapture>) -> Self {
        Self {
            ring: None,
            resampler: StereoResampler::new(engine::AUDIO_SAMPLE_RATE, engine::AUDIO_SAMPLE_RATE),
            device_rate: engine::AUDIO_SAMPLE_RATE,
            stream: None,
            lost: Arc::new(Mutex::new(None)),
            pending: warning,
            active: false,
            null,
            owed: 0.0,
            capture,
            scratch: Vec::new(),
        }
    }

    /// Takes the next non-fatal warning, if any.
    pub(crate) fn take_warning(&mut self) -> Option<AudioWarning> {
        if let Some(message) = self.lost.lock().ok().and_then(|mut message| message.take()) {
            self.active = false;
            return Some(AudioWarning::DeviceLost(message));
        }
        self.pending.take()
    }

    /// Advances the output by one scheduler frame of `delta` seconds.
    ///
    /// In device mode the ring is topped up to [`TARGET_FILL_MILLIS`] with
    /// freshly rendered mix; `render` is called with a mixer-frame count and
    /// must return that many interleaved stereo frames. In null mode the same
    /// `delta` that advanced the mixer is converted to exactly
    /// `delta * 48_000` frames, rendered in blocks of at most
    /// [`NULL_BLOCK_FRAMES`] and recorded when a capture is open. `render`
    /// runs on the caller's thread; the device callback only ever reads the
    /// ring.
    pub(crate) fn pump(&mut self, delta: f64, mut render: impl FnMut(usize) -> Vec<f32>) {
        if self.null || self.capture.is_some() {
            self.pump_clock(delta, &mut render);
            return;
        }
        if !self.active {
            return;
        }
        let Some(ring) = self.ring.as_ref().map(Arc::clone) else {
            return;
        };
        let target = target_fill_frames(self.device_rate);
        for _ in 0..MAX_PUMP_CHUNKS {
            let fill = ring.readable_frames();
            if fill >= target {
                break;
            }
            let source_frames = source_frames_for_missing(target - fill, self.device_rate);
            if source_frames == 0 {
                break;
            }
            let rendered = render(source_frames);
            self.scratch.clear();
            self.resampler.resample_block(&rendered, &mut self.scratch);
            if self.scratch.is_empty() {
                break;
            }
            let written = ring.push_interleaved(&self.scratch);
            if written == 0 {
                break;
            }
        }
    }

    /// Renders the frames the null clock owes for one scheduler step.
    fn pump_clock(&mut self, delta: f64, render: &mut impl FnMut(usize) -> Vec<f32>) {
        if delta.is_finite() && delta > 0.0 {
            self.owed += delta * f64::from(CAPTURE_SAMPLE_RATE);
        }
        let mut frames = self.owed.floor() as usize;
        self.owed -= frames as f64;
        while frames > 0 {
            let block = frames.min(NULL_BLOCK_FRAMES);
            let rendered = render(block);
            if let Some(capture) = &mut self.capture {
                capture.push(&rendered);
            }
            frames -= block;
        }
    }

    /// Flushes a recording, if one is open.
    pub(crate) fn finish(&mut self) -> Result<(), String> {
        match &mut self.capture {
            Some(capture) => capture.finish(),
            None => Ok(()),
        }
    }
}

/// A started output stream and its producer-side state.
type OpenedStream = (
    cpal::Stream,
    Arc<StereoRing>,
    Arc<Mutex<Option<String>>>,
    u32,
);

/// Opens the default device and starts a stereo-adapted output stream.
fn open_stream() -> Result<OpenedStream, String> {
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| "no default output device".to_owned())?;
    let supported = device
        .default_output_config()
        .map_err(|error| format!("the default output device has no configuration: {error}"))?;
    let device_rate = supported.sample_rate().0;
    let sample_format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();
    let ring = Arc::new(StereoRing::new(ring_capacity_frames(device_rate)));
    let lost = Arc::new(Mutex::new(None));
    let stream = match sample_format {
        SampleFormat::I8 => build_stream::<i8>(&device, &config, &ring, &lost),
        SampleFormat::I16 => build_stream::<i16>(&device, &config, &ring, &lost),
        SampleFormat::I32 => build_stream::<i32>(&device, &config, &ring, &lost),
        SampleFormat::I64 => build_stream::<i64>(&device, &config, &ring, &lost),
        SampleFormat::U8 => build_stream::<u8>(&device, &config, &ring, &lost),
        SampleFormat::U16 => build_stream::<u16>(&device, &config, &ring, &lost),
        SampleFormat::U32 => build_stream::<u32>(&device, &config, &ring, &lost),
        SampleFormat::U64 => build_stream::<u64>(&device, &config, &ring, &lost),
        SampleFormat::F32 => build_stream::<f32>(&device, &config, &ring, &lost),
        SampleFormat::F64 => build_stream::<f64>(&device, &config, &ring, &lost),
        other => return Err(format!("unsupported output sample format: {other:?}")),
    }
    .map_err(|error| format!("could not build an output stream: {error}"))?;
    stream
        .play()
        .map_err(|error| format!("could not start the output stream: {error}"))?;
    Ok((stream, ring, lost, device_rate))
}

/// Builds one typed cpal stream whose callback drains the stereo ring.
fn build_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    ring: &Arc<StereoRing>,
    lost: &Arc<Mutex<Option<String>>>,
) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels as usize;
    let ring = Arc::clone(ring);
    let lost = Arc::clone(lost);
    let mut scratch = Vec::new();
    device.build_output_stream(
        config,
        move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
            for sample in data.iter_mut() {
                *sample = T::EQUILIBRIUM;
            }
            if channels == 0 {
                return;
            }
            let frames = data.len() / channels;
            if frames == 0 {
                return;
            }
            scratch.resize(frames * 2, 0.0);
            let read = ring.pop_into(&mut scratch);
            for (frame, output) in data.chunks_mut(channels).take(read).enumerate() {
                let left = scratch[frame * 2];
                let right = scratch[frame * 2 + 1];
                if channels == 1 {
                    output[0] = T::from_sample((left + right) * 0.5);
                } else {
                    output[0] = T::from_sample(left);
                    output[1] = T::from_sample(right);
                }
            }
        },
        move |error| {
            if let Ok(mut message) = lost.lock()
                && message.is_none()
            {
                *message = Some(error.to_string());
            }
        },
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output_with_ring(rate: u32, capacity: usize) -> (AudioOutput, Arc<StereoRing>) {
        let ring = Arc::new(StereoRing::new(capacity));
        let output = AudioOutput {
            ring: Some(Arc::clone(&ring)),
            resampler: StereoResampler::new(engine::AUDIO_SAMPLE_RATE, rate),
            device_rate: rate,
            stream: None,
            lost: Arc::new(Mutex::new(None)),
            pending: None,
            active: true,
            null: false,
            owed: 0.0,
            capture: None,
            scratch: Vec::new(),
        };
        (output, ring)
    }

    #[test]
    fn the_ring_returns_frames_in_order_and_wraps() {
        let ring = StereoRing::new(2);
        assert_eq!(ring.readable_frames(), 0);
        assert_eq!(ring.pop_frame(), None);
        assert!(ring.push_frame([0.1, 0.2]));
        assert!(ring.push_frame([0.3, 0.4]));
        assert_eq!(ring.readable_frames(), 2);
        assert!(
            !ring.push_frame([0.5, 0.6]),
            "a full ring rejects the frame"
        );
        assert_eq!(ring.pop_frame(), Some([0.1, 0.2]));
        assert!(ring.push_frame([0.5, 0.6]));
        assert_eq!(ring.pop_frame(), Some([0.3, 0.4]));
        assert_eq!(ring.pop_frame(), Some([0.5, 0.6]));
        assert_eq!(ring.pop_frame(), None);
    }

    #[test]
    fn the_ring_sanitises_samples_and_drains_interleaved_blocks() {
        let ring = StereoRing::new(4);
        assert_eq!(
            ring.push_interleaved(&[f32::NAN, 2.0, -2.0, f32::INFINITY]),
            2
        );
        let mut out = [9.0; 6];
        assert_eq!(ring.pop_into(&mut out), 2);
        assert_eq!(out, [0.0, 1.0, -1.0, 0.0, 9.0, 9.0]);
    }

    #[test]
    fn the_resampler_passes_samples_through_at_the_same_rate() {
        let mut resampler = StereoResampler::new(48_000, 48_000);
        let mut out = Vec::new();
        resampler.resample_block(&[0.0, 0.0, 1.0, -1.0, 0.5, 0.25], &mut out);
        assert_eq!(out, [0.0, 0.0, 1.0, -1.0, 0.5, 0.25]);
    }

    #[test]
    fn the_resampler_interpolates_across_block_boundaries() {
        let mut resampler = StereoResampler::new(24_000, 48_000);
        let mut out = Vec::new();
        resampler.resample_block(&[0.0, 0.0, 1.0, 1.0], &mut out);
        assert_eq!(out, [0.0, 0.0, 0.5, 0.5, 1.0, 1.0]);
        resampler.resample_block(&[1.0, 1.0], &mut out);
        assert_eq!(out, [0.0, 0.0, 0.5, 0.5, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0]);
    }

    #[test]
    fn the_resampler_downsamples_by_an_integer_step() {
        let mut resampler = StereoResampler::new(48_000, 24_000);
        let mut out = Vec::new();
        resampler.resample_block(
            &[0.0, 0.0, 0.25, 0.25, 0.5, 0.5, 0.75, 0.75, 1.0, 1.0],
            &mut out,
        );
        assert_eq!(out, [0.0, 0.0, 0.5, 0.5, 1.0, 1.0]);
    }

    #[test]
    fn frame_pacing_covers_sixty_milliseconds_at_the_device_rate() {
        assert_eq!(target_fill_frames(48_000), 2_880);
        assert_eq!(target_fill_frames(44_100), 2_646);
        assert_eq!(target_fill_frames(0), 1);
        assert_eq!(source_frames_for_missing(0, 48_000), 0);
        assert_eq!(source_frames_for_missing(2_880, 48_000), 2_882);
        assert_eq!(source_frames_for_missing(2_646, 44_100), 2_882);
        assert_eq!(source_frames_for_missing(1, 44_100), 4);
        assert_eq!(source_frames_for_missing(0, 0), 0);
        assert_eq!(
            source_frames_for_missing(usize::MAX, 48_000),
            MAX_RENDER_FRAMES,
            "one pump chunk is bounded"
        );
    }

    #[test]
    fn the_pump_fills_to_target_and_then_stops_rendering() {
        let rate = 48_000;
        let target = target_fill_frames(rate);
        let (mut output, ring) = output_with_ring(rate, target * 2);
        let mut calls = Vec::new();
        output.pump(1.0 / 60.0, |frames| {
            calls.push(frames);
            vec![0.1; frames * 2]
        });
        assert_eq!(calls, [target + RESAMPLER_MARGIN_FRAMES]);
        assert!(ring.readable_frames() >= target);
        output.pump(1.0 / 60.0, |frames| {
            calls.push(frames);
            vec![0.1; frames * 2]
        });
        assert_eq!(calls.len(), 1, "a full ring is not rendered again");

        let mut drained = vec![0.0; target * 2];
        assert_eq!(ring.pop_into(&mut drained), target);
        output.pump(1.0 / 60.0, |frames| {
            calls.push(frames);
            vec![0.1; frames * 2]
        });
        assert_eq!(calls.len(), 2, "an underrun asks for a top-up");
    }

    #[test]
    fn a_muted_output_never_renders() {
        let mut output = AudioOutput::new(true, AudioMode::Auto, None).expect("mute output");
        assert!(!output.active);
        assert!(!output.null);
        assert!(output.take_warning().is_none());
        let mut called = false;
        output.pump(1.0 / 60.0, |frames| {
            called = true;
            vec![0.0; frames * 2]
        });
        assert!(!called);

        let (mut output, ring) = output_with_ring(48_000, 128);
        assert!(output.active);
        output.pump(1.0 / 60.0, |frames| vec![0.5; frames * 2]);
        assert!(ring.readable_frames() > 0);
    }

    #[test]
    fn the_null_backend_renders_the_frame_clock_exactly() {
        let mut output = AudioOutput::new(true, AudioMode::Null, None).expect("null output");
        assert!(output.null);
        assert!(!output.active);
        assert!(output.take_warning().is_none());
        let mut blocks = Vec::new();
        output.pump(1.0 / 60.0, |frames| {
            blocks.push(frames);
            vec![0.25; frames * 2]
        });
        assert_eq!(blocks, [800], "1/60 s at 48 kHz is 800 frames");
        output.pump(1.0 / 60.0, |frames| {
            blocks.push(frames);
            vec![0.25; frames * 2]
        });
        assert_eq!(blocks, [800, 800]);
        output.pump(0.0, |frames| {
            blocks.push(frames);
            vec![0.0; frames * 2]
        });
        assert_eq!(blocks.len(), 2, "a zero delta renders nothing");
    }

    #[test]
    fn the_null_backend_keeps_the_fractional_frame_clock() {
        let mut output = AudioOutput::new(true, AudioMode::Null, None).expect("null output");
        let mut total = 0usize;
        for _ in 0..3 {
            output.pump(1.0 / 44_100.0, |frames| {
                total += frames;
                vec![0.0; frames * 2]
            });
        }
        assert_eq!(total, 3, "three 1/44100 s steps are three 48 kHz frames");
    }

    /// Reads a capture back as interleaved stereo i16 frames.
    fn read_capture(path: &Path) -> (u32, u32, u16, Vec<[i16; 2]>) {
        let bytes = std::fs::read(path).expect("read capture");
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        let channels = u16::from_le_bytes([bytes[22], bytes[23]]);
        let rate = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
        let bits = u16::from_le_bytes([bytes[34], bytes[35]]);
        assert_eq!(bits, 16);
        let data_len = u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]) as usize;
        assert_eq!(data_len, bytes.len() - 44, "the header sizes are patched");
        let mut frames = Vec::new();
        for frame in bytes[44..].as_chunks::<4>().0 {
            frames.push([
                i16::from_le_bytes([frame[0], frame[1]]),
                i16::from_le_bytes([frame[2], frame[3]]),
            ]);
        }
        (
            rate,
            u32::try_from(data_len).expect("capture fits in u32"),
            channels,
            frames,
        )
    }

    #[test]
    fn a_capture_records_the_null_backend_to_a_wav() {
        let directory =
            std::env::temp_dir().join(format!("rbx-audio-capture-{}-null", std::process::id()));
        std::fs::remove_dir_all(&directory).ok();
        let path = directory.join("nested/mix.wav");
        let mut output =
            AudioOutput::new(true, AudioMode::Auto, Some(path.clone())).expect("capture output");
        assert!(output.null, "a capture forces the null backend");
        assert!(!output.active, "a capture never opens a device");
        for _ in 0..4 {
            output.pump(1.0 / 60.0, |frames| {
                let mut block = Vec::with_capacity(frames * 2);
                for frame in 0..frames {
                    let sample = if frame % 2 == 0 { 0.5 } else { -0.5 };
                    block.push(sample);
                    block.push(sample);
                }
                block
            });
        }
        output.finish().expect("finish capture");
        let (rate, _bytes, channels, frames) = read_capture(&path);
        assert_eq!(rate, 48_000);
        assert_eq!(channels, 2);
        assert_eq!(frames.len(), 4 * 800);
        assert_eq!(frames[0], [16_384, 16_384]);
        assert_eq!(frames[1], [-16_384, -16_384]);
        std::fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn a_capture_path_failure_is_reported() {
        let directory = std::env::temp_dir().join(format!(
            "rbx-audio-capture-{}-missing-parent",
            std::process::id()
        ));
        std::fs::remove_dir_all(&directory).ok();
        std::fs::create_dir_all(&directory).ok();
        // A file where the parent directory should be makes creation fail.
        let blocker = directory.join("blocker");
        std::fs::write(&blocker, b"x").expect("write blocker");
        let path = blocker.join("mix.wav");
        let error = AudioOutput::new(true, AudioMode::Null, Some(path)).expect_err("fails");
        assert!(error.contains("could not create"), "{error}");
        std::fs::remove_file(&directory).ok();
    }

    #[test]
    #[ignore = "requires a system audio output device"]
    fn a_short_synthetic_tone_plays_through_the_device() {
        let mut output = AudioOutput::new(false, AudioMode::Auto, None).expect("device output");
        if !output.active {
            let reason = output
                .take_warning()
                .map_or_else(|| "no device".to_owned(), |warning| warning.to_string());
            eprintln!("skipping the audio device test: {reason}");
            return;
        }
        let ring = Arc::clone(output.ring.as_ref().expect("an active output has a ring"));
        let rate = engine::AUDIO_SAMPLE_RATE;
        let frames = (rate / 4) as usize;
        let mut tone = Vec::with_capacity(frames * 2);
        for index in 0..frames {
            let time = index as f32 / rate as f32;
            let sample = (time * 440.0 * std::f32::consts::TAU).sin() * 0.2;
            tone.push(sample);
            tone.push(sample);
        }
        let mut converted = Vec::new();
        output.resampler.resample_block(&tone, &mut converted);
        ring.push_interleaved(&converted);
        std::thread::sleep(std::time::Duration::from_millis(350));
        if let Some(warning) = output.take_warning() {
            eprintln!("audio device test warning: {warning}");
        }
    }
}
