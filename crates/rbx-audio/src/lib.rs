//! Sound playback and mixing for the legacy and advanced audio systems.
//!
//! This crate is device- and asset-independent. It models the observable
//! behaviour in `docs/spec/audio.md` with plain Rust structs keyed by `u64`
//! ids:
//!
//! - [`sound::Sound`] is the legacy `Sound` playback state machine, driven by
//!   explicit mixer time steps.
//! - [`group::SoundGroup`] and [`group::SoundGroups`] compose the legacy
//!   volume/effect chain.
//! - [`graph::Graph`] holds the advanced wirable nodes and [`graph::Wire`]s,
//!   derives `Connected` and detects cycles.
//! - [`mixer::LegacyVoice`] and [`mixer::GraphMixer`] render interleaved f32
//!   PCM from decoded [`source::SampleSource`]s.
//! - [`stream::StreamRing`] is the fixed-capacity buffer behind
//!   `AudioStreamReader`, `AudioStreamWriter` and `AudioRecorder`, and
//!   [`analysis::SpectrumAnalyzer`] is the `AudioAnalyzer` FFT and meter.
//!
//! A host supplies decoded samples through [`source::SampleSource`] and turns
//! [`sound::SoundEvent`]s and [`graph::WiringChange`]s into its event queue.
//! Device output and asset decoding belong to integration code.

#![warn(missing_docs)]

pub mod analysis;
pub mod curve;
pub mod effects;
pub mod error;
pub mod graph;
pub mod group;
pub mod math;
pub mod mixer;
pub mod player;
pub mod sound;
pub mod source;
pub mod stream;
pub mod tap;

pub use analysis::{SpectrumAnalyzer, fft_in_place, hann_window, rms_spectrum};
pub use curve::{
    AttenuationCurve, Curve, CurveKind, DEFAULT_EMITTER_CURVE_MAX, DEFAULT_EMITTER_CURVE_MIN,
    DistanceAttenuationMode, MAX_CURVE_POINTS, RollOffMode, default_emitter_distance_gain,
    legacy_rolloff_gain, preset_distance_gain, scaled_inverse_gain,
};
pub use effects::{
    CompressorParams, EqualizerBand, EqualizerParams, EqualizerProcessor, FilterKind, FilterParams,
    FilterProcessor, Gate, GateParams, LEGACY_EQ_LOW_MID_HZ, LEGACY_EQ_MID_HIGH_HZ, LegacyEffect,
    LegacyEffectClass, LegacyEffectKind, LimiterParams,
};
pub use error::{AudioError, AudioResult};
pub use graph::{
    ChannelLayout, DeviceInputNode, DeviceOutputNode, EmitterNode, EqualizerNode, FaderNode,
    GateNode, Graph, GraphNode, ListenerNode, NodeData, WirableClass, Wire, WiringChange,
    combined_audibility, frame_at,
};
pub use group::{SoundGroup, SoundGroups};
pub use math::{
    DOPPLER_MAX, DOPPLER_MIN, SPEED_OF_SOUND_METRES_PER_SECOND, amplitude_to_db, angle_degrees,
    ball_surface_distance, block_surface_distance, cylinder_surface_distance, db_to_amplitude,
    direction_cosine, distance, doppler_factor, doppler_from_motion, pan_gains,
};
pub use mixer::{GraphMixer, LegacyVoice, LegacyVoiceOptions, VoiceStage, legacy_stages};
pub use player::{AudioPlayer, PlayerEvent};
pub use sound::{Sound, SoundEvent, TimeRange};
pub use source::{SampleBuffer, SampleSource};
pub use stream::{AudioWindowSize, StreamRing, StreamStats};
pub use tap::GraphTap;
