//! WAV, Ogg Vorbis, FLAC and MP3 decoding to interleaved `f32` PCM.

use std::io::Cursor;

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_FLAC, CODEC_TYPE_MP3, CODEC_TYPE_VORBIS, CodecType};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use crate::error::{LoadError, decode, unsupported};

/// The largest accepted channel count.
pub const MAX_AUDIO_CHANNELS: u32 = 8;
/// The largest accepted sample rate.
pub const MAX_SAMPLE_RATE: u32 = 192_000;

/// Interleaved `f32` PCM with its channel count and sample rate.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioClip {
    samples: Vec<f32>,
    channels: u32,
    sample_rate: u32,
}

impl AudioClip {
    pub(crate) fn new(
        mut samples: Vec<f32>,
        channels: u32,
        sample_rate: u32,
    ) -> Result<Self, LoadError> {
        if !(1..=MAX_AUDIO_CHANNELS).contains(&channels) {
            return Err(unsupported(format!("{channels} audio channels")));
        }
        if !(1..=MAX_SAMPLE_RATE).contains(&sample_rate) {
            return Err(unsupported(format!("sample rate {sample_rate} Hz")));
        }
        if samples.is_empty() {
            return Err(decode("audio has no samples"));
        }
        if !samples.len().is_multiple_of(channels as usize) {
            return Err(decode(
                "sample count is not a multiple of the channel count",
            ));
        }
        for sample in &mut samples {
            if !sample.is_finite() {
                *sample = 0.0;
            } else {
                *sample = sample.clamp(-1.0, 1.0);
            }
        }
        Ok(Self {
            samples,
            channels,
            sample_rate,
        })
    }

    /// Interleaved `f32` samples clamped to `[-1, 1]`.
    pub fn samples(&self) -> &[f32] {
        &self.samples
    }

    /// The channel count, from 1 to 8.
    pub fn channels(&self) -> u32 {
        self.channels
    }

    /// The sample rate in hertz.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// The number of sample frames.
    pub fn frame_count(&self) -> usize {
        self.samples.len() / self.channels as usize
    }

    /// The duration in seconds.
    pub fn duration_seconds(&self) -> f64 {
        self.frame_count() as f64 / f64::from(self.sample_rate)
    }

    pub(crate) fn retained_bytes(&self) -> usize {
        self.samples.len() * std::mem::size_of::<f32>()
    }
}

pub(crate) fn decode_audio(bytes: &[u8]) -> Result<AudioClip, LoadError> {
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WAVE" {
        return decode_wav(bytes);
    }
    if bytes.starts_with(b"OggS") {
        return decode_ogg(bytes);
    }
    if bytes.starts_with(b"fLaC") {
        return decode_symphonia(bytes, CodecKind::Flac);
    }
    if bytes.starts_with(b"ID3") || starts_with_mpeg_audio(bytes) {
        if mp3_layer(bytes) != Some(3) {
            return Err(unsupported("MPEG audio is not Layer III"));
        }
        return decode_symphonia(bytes, CodecKind::Mp3);
    }
    Err(unsupported("unrecognised audio format"))
}

fn decode_wav(bytes: &[u8]) -> Result<AudioClip, LoadError> {
    let mut index = 12;
    let mut format = None;
    let mut data = None;
    while index + 8 <= bytes.len() {
        let id = &bytes[index..index + 4];
        let size = u32::from_le_bytes([
            bytes[index + 4],
            bytes[index + 5],
            bytes[index + 6],
            bytes[index + 7],
        ]) as usize;
        let body_start = index + 8;
        let body_end = body_start
            .checked_add(size)
            .ok_or_else(|| decode("WAV chunk size overflows"))?;
        if body_end > bytes.len() {
            return Err(decode("WAV chunk is truncated"));
        }
        match id {
            b"fmt " => format = Some(parse_wav_format(&bytes[body_start..body_end])?),
            b"data" => data = Some(&bytes[body_start..body_end]),
            _ => {}
        }
        index = body_end + (size & 1);
    }
    let format = format.ok_or_else(|| decode("WAV has no fmt chunk"))?;
    let data = data.ok_or_else(|| decode("WAV has no data chunk"))?;
    let bytes_per_sample = format.bits / 8;
    let frame_size = (format.channels as usize)
        .checked_mul(bytes_per_sample as usize)
        .ok_or_else(|| decode("WAV frame size overflows"))?;
    let frames = data.len() / frame_size;
    if frames == 0 {
        return Err(decode("WAV has no sample frames"));
    }
    let samples = &data[..frames * frame_size];
    let mut output = Vec::with_capacity(frames * format.channels as usize);
    match (format.codec, format.bits) {
        (WavCodec::Pcm, 8) => {
            for &byte in samples {
                output.push((f32::from(byte) - 128.0) / 128.0);
            }
        }
        (WavCodec::Pcm, 16) => {
            let (chunks, _) = samples.as_chunks::<2>();
            for chunk in chunks {
                let value = i16::from_le_bytes([chunk[0], chunk[1]]);
                output.push(f32::from(value) / 32768.0);
            }
        }
        (WavCodec::Pcm, 24) => {
            let (chunks, _) = samples.as_chunks::<3>();
            for chunk in chunks {
                let sign = if chunk[2] & 0x80 != 0 { 0xFF } else { 0x00 };
                let value = i32::from_le_bytes([chunk[0], chunk[1], chunk[2], sign]);
                output.push(value as f32 / 8_388_608.0);
            }
        }
        (WavCodec::Pcm, 32) => {
            let (chunks, _) = samples.as_chunks::<4>();
            for chunk in chunks {
                let value = i32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                output.push(value as f32 / 2_147_483_648.0);
            }
        }
        (WavCodec::Float, 32) => {
            let (chunks, _) = samples.as_chunks::<4>();
            for chunk in chunks {
                output.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
            }
        }
        (WavCodec::Float, 64) => {
            let (chunks, _) = samples.as_chunks::<8>();
            for chunk in chunks {
                let mut bytes = [0u8; 8];
                bytes.copy_from_slice(chunk);
                output.push(f64::from_le_bytes(bytes) as f32);
            }
        }
        _ => return Err(unsupported("WAV sample format")),
    }
    AudioClip::new(output, format.channels, format.sample_rate)
}

struct WavFormat {
    codec: WavCodec,
    channels: u32,
    sample_rate: u32,
    bits: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WavCodec {
    Pcm,
    Float,
}

fn parse_wav_format(bytes: &[u8]) -> Result<WavFormat, LoadError> {
    if bytes.len() < 16 {
        return Err(decode("WAV fmt chunk is short"));
    }
    let format_tag = u16::from_le_bytes([bytes[0], bytes[1]]);
    let channels = u32::from(u16::from_le_bytes([bytes[2], bytes[3]]));
    let sample_rate = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    let bits = u16::from_le_bytes([bytes[14], bytes[15]]);
    if !(1..=MAX_AUDIO_CHANNELS).contains(&channels) {
        return Err(unsupported(format!("WAV has {channels} channels")));
    }
    if !(1..=MAX_SAMPLE_RATE).contains(&sample_rate) {
        return Err(unsupported(format!("WAV sample rate {sample_rate} Hz")));
    }
    let codec = match format_tag {
        1 => WavCodec::Pcm,
        3 => WavCodec::Float,
        other => {
            return Err(unsupported(format!(
                "WAV format tag {other} is not PCM or IEEE float"
            )));
        }
    };
    let valid = match codec {
        WavCodec::Pcm => matches!(bits, 8 | 16 | 24 | 32),
        WavCodec::Float => matches!(bits, 32 | 64),
    };
    if !valid {
        return Err(unsupported(format!("WAV bit depth {bits} for {codec:?}")));
    }
    Ok(WavFormat {
        codec,
        channels,
        sample_rate,
        bits,
    })
}

fn starts_with_mpeg_audio(bytes: &[u8]) -> bool {
    let offset = skip_id3v2(bytes);
    bytes
        .get(offset..offset + 2)
        .is_some_and(|sync| sync[0] == 0xFF && sync[1] & 0xE0 == 0xE0)
}

fn skip_id3v2(bytes: &[u8]) -> usize {
    if bytes.len() >= 10 && bytes.starts_with(b"ID3") {
        let size = ((bytes[6] as usize & 0x7F) << 21)
            | ((bytes[7] as usize & 0x7F) << 14)
            | ((bytes[8] as usize & 0x7F) << 7)
            | (bytes[9] as usize & 0x7F);
        10 + size
    } else {
        0
    }
}

fn mp3_layer(bytes: &[u8]) -> Option<u8> {
    let start = skip_id3v2(bytes);
    let mut index = start;
    while index + 1 < bytes.len() {
        if bytes[index] == 0xFF && bytes[index + 1] & 0xE0 == 0xE0 {
            let layer_bits = (bytes[index + 1] >> 1) & 0x03;
            return match layer_bits {
                0b01 => Some(3),
                0b10 => Some(2),
                0b11 => Some(1),
                _ => None,
            };
        }
        index += 1;
    }
    None
}

fn decode_ogg(bytes: &[u8]) -> Result<AudioClip, LoadError> {
    let Some(packet) = ogg_first_packet(bytes) else {
        return Err(decode("Ogg page is truncated"));
    };
    if !packet.starts_with(b"\x01vorbis") {
        return Err(unsupported("Ogg stream is not Vorbis"));
    }
    decode_symphonia(bytes, CodecKind::Vorbis)
}

fn ogg_first_packet(bytes: &[u8]) -> Option<&[u8]> {
    if bytes.len() < 27 || !bytes.starts_with(b"OggS") {
        return None;
    }
    let segments = usize::from(bytes[26]);
    let table_end = 27usize.checked_add(segments)?;
    if bytes.len() < table_end {
        return None;
    }
    let length: usize = bytes[27..table_end]
        .iter()
        .map(|byte| usize::from(*byte))
        .sum();
    let packet_end = table_end.checked_add(length)?;
    bytes.get(table_end..packet_end)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CodecKind {
    Vorbis,
    Flac,
    Mp3,
}

impl CodecKind {
    fn matches(self, codec: CodecType) -> bool {
        match self {
            Self::Vorbis => codec == CODEC_TYPE_VORBIS,
            Self::Flac => codec == CODEC_TYPE_FLAC,
            Self::Mp3 => codec == CODEC_TYPE_MP3,
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Vorbis => "ogg",
            Self::Flac => "flac",
            Self::Mp3 => "mp3",
        }
    }

    fn max_channels(self) -> u32 {
        match self {
            Self::Mp3 => 2,
            Self::Vorbis | Self::Flac => MAX_AUDIO_CHANNELS,
        }
    }
}

fn decode_symphonia(bytes: &[u8], kind: CodecKind) -> Result<AudioClip, LoadError> {
    let source = MediaSourceStream::new(Box::new(Cursor::new(bytes.to_vec())), Default::default());
    let mut hint = Hint::new();
    hint.with_extension(kind.extension());
    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            source,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|error| symphonia_error(error, "container"))?;
    let mut format = probed.format;
    let track = format
        .default_track()
        .ok_or_else(|| decode("audio has no default track"))?;
    let track_id = track.id;
    let codec_type = track.codec_params.codec;
    if !kind.matches(codec_type) {
        return Err(unsupported(format!(
            "audio codec {codec_type:?} is not {}",
            kind.extension()
        )));
    }
    let parameters = track.codec_params.clone();
    let channels = parameters
        .channels
        .map_or(0, |channels| channels.count() as u32);
    let sample_rate = parameters.sample_rate.unwrap_or(0);
    if !(1..=kind.max_channels()).contains(&channels) {
        return Err(unsupported(format!("{channels} audio channels")));
    }
    if !(1..=MAX_SAMPLE_RATE).contains(&sample_rate) {
        return Err(unsupported(format!("sample rate {sample_rate} Hz")));
    }
    if let Some(bits) = parameters.bits_per_sample
        && !(4..=32).contains(&bits)
    {
        return Err(unsupported(format!("{bits} bits per sample")));
    }
    let mut decoder = symphonia::default::get_codecs()
        .make(
            &parameters,
            &symphonia::core::codecs::DecoderOptions::default(),
        )
        .map_err(|error| symphonia_error(error, "codec"))?;
    let mut samples = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            Err(SymphoniaError::IoError(error))
                if error.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(error) => return Err(symphonia_error(error, "stream")),
        };
        if packet.track_id() != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(audio) => {
                let mut buffer = SampleBuffer::<f32>::new(audio.capacity() as u64, *audio.spec());
                buffer.copy_interleaved_ref(audio);
                samples.extend_from_slice(buffer.samples());
            }
            Err(SymphoniaError::IoError(error))
                if error.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(error) => return Err(symphonia_error(error, "decode")),
        }
    }
    AudioClip::new(samples, channels, sample_rate)
}

fn symphonia_error(error: SymphoniaError, stage: &str) -> LoadError {
    match error {
        SymphoniaError::Unsupported(_) => unsupported(format!("{stage}: {error}")),
        _ => decode(format!("{stage}: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(format_tag: u16, channels: u16, sample_rate: u32, bits: u16, data: &[u8]) -> Vec<u8> {
        let block_align = channels * (bits / 8);
        let byte_rate = sample_rate * u32::from(block_align);
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        bytes.extend_from_slice(b"WAVE");
        bytes.extend_from_slice(b"fmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&format_tag.to_le_bytes());
        bytes.extend_from_slice(&channels.to_le_bytes());
        bytes.extend_from_slice(&sample_rate.to_le_bytes());
        bytes.extend_from_slice(&byte_rate.to_le_bytes());
        bytes.extend_from_slice(&block_align.to_le_bytes());
        bytes.extend_from_slice(&bits.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
        bytes.extend_from_slice(data);
        bytes
    }

    #[test]
    fn wav_pcm16_values_and_duration() {
        let data = [0i16, 16384, -32768, 32767]
            .into_iter()
            .flat_map(i16::to_le_bytes)
            .collect::<Vec<_>>();
        let clip = decode_audio(&wav(1, 1, 8000, 16, &data)).unwrap();
        let samples = clip.samples();
        assert!(samples[0].abs() < 1e-6);
        assert!((samples[1] - 0.5).abs() < 1e-6);
        assert_eq!(samples[2], -1.0);
        assert!((samples[3] - 32767.0 / 32768.0).abs() < 1e-6);
        assert!((clip.duration_seconds() - 0.0005).abs() < 1e-12);
    }

    #[test]
    fn wav_pcm24_sign_extends() {
        let data = [0x00, 0x00, 0x80];
        let clip = decode_audio(&wav(1, 1, 8000, 24, &data)).unwrap();
        assert_eq!(clip.samples()[0], -1.0);
    }

    #[test]
    fn wav_float32_is_preserved() {
        let data = 0.25f32.to_le_bytes();
        let clip = decode_audio(&wav(3, 1, 48000, 32, &data)).unwrap();
        assert_eq!(clip.samples(), &[0.25]);
        assert!((clip.duration_seconds() - 1.0 / 48000.0).abs() < 1e-12);
    }

    #[test]
    fn compressed_wav_is_unsupported() {
        let error = decode_audio(&wav(2, 1, 8000, 4, &[0, 0, 0, 0])).unwrap_err();
        assert_eq!(error.kind(), crate::LoadErrorKind::UnsupportedFormat);
    }

    #[test]
    fn nine_channel_wav_is_unsupported() {
        let data = vec![0u8; 18];
        let error = decode_audio(&wav(1, 9, 8000, 16, &data)).unwrap_err();
        assert_eq!(error.kind(), crate::LoadErrorKind::UnsupportedFormat);
    }

    #[test]
    fn empty_and_random_audio_fails() {
        assert!(decode_audio(&[]).is_err());
        assert!(decode_audio(&[0x12, 0x34, 0x56, 0x78]).is_err());
    }

    #[test]
    fn flac_fixture_duration_is_exact() {
        let clip = decode_audio(include_bytes!("../testdata/mono_44100_4410.flac")).unwrap();
        assert_eq!(clip.channels(), 1);
        assert_eq!(clip.sample_rate(), 44100);
        assert_eq!(clip.frame_count(), 4410);
        assert_eq!(clip.duration_seconds(), 0.1);
    }

    #[test]
    fn vorbis_fixture_is_stereo_48k() {
        let clip = decode_audio(include_bytes!("../testdata/stereo_48000.ogg")).unwrap();
        assert_eq!(clip.channels(), 2);
        assert_eq!(clip.sample_rate(), 48000);
        assert!((clip.duration_seconds() - 0.1).abs() < 0.02);
    }

    #[test]
    fn mp3_fixture_is_mono_44k() {
        let clip = decode_audio(include_bytes!("../testdata/mono_44100.mp3")).unwrap();
        assert_eq!(clip.channels(), 1);
        assert_eq!(clip.sample_rate(), 44100);
        assert!((0.09..=0.12).contains(&clip.duration_seconds()));
    }

    #[test]
    fn opus_is_unsupported() {
        let error = decode_audio(include_bytes!("../testdata/stereo_48000.opus")).unwrap_err();
        assert_eq!(error.kind(), crate::LoadErrorKind::UnsupportedFormat);
    }
}
