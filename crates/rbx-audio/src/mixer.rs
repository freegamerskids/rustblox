//! Offline mixers: legacy voices and the advanced graph rendered to PCM.

use std::collections::{BTreeMap, BTreeSet};

use rbx_math::CFrame;

use crate::effects::{
    CompressorParams, EqualizerParams, EqualizerProcessor, FilterProcessor, Gate, LegacyEffect,
    LegacyEffectKind, LimiterParams,
};
use crate::graph::{Graph, NodeData, WirableClass};
use crate::group::SoundGroups;
use crate::math::{amplitude_to_db, pan_gains};
use crate::source::SampleSource;

/// One processing stage of a legacy voice, applied in chain order.
#[derive(Debug, Clone)]
pub enum VoiceStage {
    /// A constant amplitude multiplier, used for volumes and rolloff.
    Gain(f32),
    /// The documented compressor equation.
    Compressor(CompressorParams),
    /// The documented limiter equation.
    Limiter(LimiterParams),
    /// The stateful gate with hysteresis.
    Gate(Gate),
    /// A three-band equalizer with one-pole band splitting.
    Equalizer(EqualizerProcessor),
}

impl VoiceStage {
    /// Applies the stage to one interleaved frame.
    ///
    /// `sample_rate` supplies the gate's time step; it has no other use.
    pub fn process_frame(&mut self, frame: &mut [f32], sample_rate: f32) {
        let dt = if sample_rate > 0.0 {
            1.0 / sample_rate
        } else {
            0.0
        };
        match self {
            Self::Gain(gain) => {
                for sample in frame.iter_mut() {
                    *sample *= *gain;
                }
            }
            Self::Compressor(params) => {
                let gain = params.gain(level_db(peak(frame)));
                for sample in frame.iter_mut() {
                    *sample *= gain;
                }
            }
            Self::Limiter(params) => {
                let gain = params.gain(level_db(peak(frame)));
                for sample in frame.iter_mut() {
                    *sample *= gain;
                }
            }
            Self::Gate(gate) => {
                let gain = gate.process(level_db(peak(frame)), dt);
                for sample in frame.iter_mut() {
                    *sample *= gain;
                }
            }
            Self::Equalizer(equalizer) => {
                for (channel, sample) in frame.iter_mut().enumerate() {
                    *sample = equalizer.process_sample(channel, *sample);
                }
            }
        }
    }
}

/// The peak absolute sample of a frame.
fn peak(frame: &[f32]) -> f32 {
    frame
        .iter()
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
}

/// Converts a linear peak to dB, using a large negative floor for silence so
/// the documented equations keep working.
fn level_db(amplitude: f32) -> f32 {
    if amplitude <= 0.0 {
        -240.0
    } else {
        amplitude_to_db(amplitude)
    }
}

/// Builds the legacy processing chain for one sound:
/// sound effects, sound volume, then each group's effects and volume from
/// nearest to root, and finally the rolloff gain.
#[must_use]
pub fn legacy_stages(
    groups: &SoundGroups,
    sound_effects: &[LegacyEffect],
    sound_volume: f32,
    start_group: Option<u64>,
    rolloff_gain: f32,
    sample_rate: f32,
    channels: usize,
) -> Vec<VoiceStage> {
    let mut stages = Vec::new();
    push_legacy_effects(&mut stages, sound_effects, sample_rate, channels);
    stages.push(VoiceStage::Gain(sound_volume.clamp(0.0, 10.0)));
    for group in groups.chain(start_group) {
        push_legacy_effects(&mut stages, &group.effects, sample_rate, channels);
        stages.push(VoiceStage::Gain(group.volume()));
    }
    stages.push(VoiceStage::Gain(rolloff_gain.clamp(0.0, 1.0)));
    stages
}

fn push_legacy_effects(
    stages: &mut Vec<VoiceStage>,
    effects: &[LegacyEffect],
    sample_rate: f32,
    channels: usize,
) {
    for &index in &LegacyEffect::processing_order(effects) {
        match effects[index].kind {
            LegacyEffectKind::Compressor {
                attack,
                gain_makeup,
                ratio,
                release,
                threshold,
            } => stages.push(VoiceStage::Compressor(CompressorParams {
                threshold_db: threshold,
                ratio,
                attack_s: attack,
                release_s: release,
                makeup_db: gain_makeup,
            })),
            LegacyEffectKind::Equalizer {
                high_gain,
                low_gain,
                mid_gain,
            } => stages.push(VoiceStage::Equalizer(EqualizerProcessor::new(
                EqualizerParams::legacy(low_gain, mid_gain, high_gain),
                sample_rate,
                channels,
            ))),
            // The remaining legacy effects have implementation-defined
            // transfer functions and pass through in this mixer.
            _ => {}
        }
    }
}

/// Options for building a [`LegacyVoice`] from a `Sound`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LegacyVoiceOptions {
    /// The nearest `SoundGroup` of the sound's chain, if any.
    pub start_group: Option<u64>,
    /// The spatial rolloff gain, or 1 for a global sound.
    pub rolloff_gain: f32,
    /// The Doppler pitch multiplier, or 1 for a global sound.
    pub doppler: f32,
    /// The output sample rate in hertz.
    pub output_sample_rate: f32,
    /// The output interleaved channel count.
    pub output_channels: usize,
}

impl Default for LegacyVoiceOptions {
    fn default() -> Self {
        Self {
            start_group: None,
            rolloff_gain: 1.0,
            doppler: 1.0,
            output_sample_rate: 48_000.0,
            output_channels: 1,
        }
    }
}

/// One playing legacy sound rendered offline.
#[derive(Debug)]
pub struct LegacyVoice<'a> {
    source: &'a dyn SampleSource,
    cursor: f64,
    step: f64,
    sample_rate: f32,
    output_channels: usize,
    finished: bool,
    stages: Vec<VoiceStage>,
}

impl<'a> LegacyVoice<'a> {
    /// Builds a voice reading `source` at `output_sample_rate`.
    ///
    /// `playback_speed` is the asset timeline multiplier and `doppler` the
    /// additional pitch multiplier; the read cursor advances by their product.
    #[must_use]
    pub fn new(
        source: &'a dyn SampleSource,
        output_sample_rate: f32,
        output_channels: usize,
        playback_speed: f64,
        doppler: f32,
    ) -> Self {
        let output_channels = output_channels.max(1);
        let rate_ratio = if output_sample_rate > 0.0 {
            f64::from(source.sample_rate()) / f64::from(output_sample_rate)
        } else {
            1.0
        };
        Self {
            source,
            cursor: 0.0,
            step: playback_speed * f64::from(doppler) * rate_ratio,
            sample_rate: output_sample_rate,
            output_channels,
            finished: false,
            stages: Vec::new(),
        }
    }

    /// Builds a legacy voice from a `Sound`'s volume and speed and the
    /// `SoundGroup` chain.
    ///
    /// The `Sound`'s own playback state is not modified; the caller advances
    /// it separately.
    #[must_use]
    pub fn for_sound(
        source: &'a dyn SampleSource,
        sound: &crate::sound::Sound,
        sound_effects: &[LegacyEffect],
        groups: &SoundGroups,
        options: LegacyVoiceOptions,
    ) -> Self {
        let mut voice = Self::new(
            source,
            options.output_sample_rate,
            options.output_channels,
            sound.playback_speed(),
            options.doppler,
        );
        voice.stages = legacy_stages(
            groups,
            sound_effects,
            sound.volume(),
            options.start_group,
            options.rolloff_gain,
            options.output_sample_rate,
            voice.output_channels,
        );
        voice
    }

    /// Replaces the processing stages.
    pub fn set_stages(&mut self, stages: Vec<VoiceStage>) {
        self.stages = stages;
    }

    /// The processing stages in chain order.
    #[must_use]
    pub fn stages(&self) -> &[VoiceStage] {
        &self.stages
    }

    /// The source frame cursor.
    #[must_use]
    pub const fn cursor(&self) -> f64 {
        self.cursor
    }

    /// Whether the source has been exhausted.
    #[must_use]
    pub const fn is_finished(&self) -> bool {
        self.finished
    }

    /// Adds this voice into an interleaved output buffer.
    ///
    /// The buffer is not cleared; samples are added so several voices mix by
    /// superposition. Source channels map to output channels by index;
    /// unmatched output channels stay silent.
    pub fn mix_into(&mut self, out: &mut [f32]) {
        if self.output_channels == 0 || out.len() < self.output_channels {
            return;
        }
        let mut frame = vec![0.0_f32; self.output_channels];
        for chunk in out.chunks_mut(self.output_channels) {
            if self.finished || self.cursor >= self.source.frames() as f64 {
                self.finished = true;
                break;
            }
            for (channel, sample) in frame.iter_mut().enumerate() {
                *sample = self.source.sample_linear(self.cursor, channel);
            }
            for stage in &mut self.stages {
                stage.process_frame(&mut frame, self.sample_rate);
            }
            for (target, sample) in chunk.iter_mut().zip(frame.iter()) {
                *target += *sample;
            }
            self.cursor += self.step;
        }
    }

    /// Adds this voice into an interleaved stereo output buffer.
    ///
    /// The processing stages run on the left/right pair first; panning is the
    /// final listener-side stage, so `left_gain` and `right_gain` scale the
    /// processed image. A mono source feeds both channels, a stereo source
    /// keeps its first two channels, and output gain values are clamped to
    /// `0..=1`. The buffer is added to, not cleared.
    pub fn mix_into_stereo(&mut self, out: &mut [f32], left_gain: f32, right_gain: f32) {
        let left_gain = if left_gain.is_finite() {
            left_gain.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let right_gain = if right_gain.is_finite() {
            right_gain.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let source_channels = self.source.channels().max(1);
        let (chunks, _) = out.as_chunks_mut::<2>();
        for chunk in chunks {
            if self.finished || self.cursor >= self.source.frames() as f64 {
                self.finished = true;
                break;
            }
            let left = self.source.sample_linear(self.cursor, 0);
            let right = if source_channels > 1 {
                self.source.sample_linear(self.cursor, 1)
            } else {
                left
            };
            let mut frame = [left, right];
            for stage in &mut self.stages {
                stage.process_frame(&mut frame, self.sample_rate);
            }
            chunk[0] += frame[0] * left_gain;
            chunk[1] += frame[1] * right_gain;
            self.cursor += self.step;
        }
    }
}

/// The advanced graph rendered offline to interleaved f32 PCM.
///
/// Building the mixer borrows the graph mutably so player positions and gate
/// states advance while rendering. Sources are supplied by the host and keyed
/// by the producer node id.
#[derive(Debug)]
pub struct GraphMixer<'a> {
    graph: &'a mut Graph,
    sources: BTreeMap<u64, &'a dyn SampleSource>,
    sample_rate: f32,
    channels: usize,
    mixer_time: f64,
    local_player: Option<u64>,
    equalizers: BTreeMap<u64, EqualizerProcessor>,
    filters: BTreeMap<u64, FilterProcessor>,
    memo: BTreeMap<(u64, usize), Vec<f32>>,
    visiting: BTreeSet<(u64, usize)>,
}

impl<'a> GraphMixer<'a> {
    /// Builds a mono mixer at `sample_rate` hertz.
    #[must_use]
    pub fn new(graph: &'a mut Graph, sample_rate: f32) -> Self {
        let sample_rate = if sample_rate.is_finite() && sample_rate > 0.0 {
            sample_rate
        } else {
            48_000.0
        };
        Self {
            graph,
            sources: BTreeMap::new(),
            sample_rate,
            channels: 1,
            mixer_time: 0.0,
            local_player: None,
            equalizers: BTreeMap::new(),
            filters: BTreeMap::new(),
            memo: BTreeMap::new(),
            visiting: BTreeSet::new(),
        }
    }

    /// Sets the output channel count.
    pub fn set_channels(&mut self, channels: usize) {
        self.channels = channels.max(1);
        self.equalizers.clear();
        self.filters.clear();
    }

    /// The output channel count.
    #[must_use]
    pub const fn channels(&self) -> usize {
        self.channels
    }

    /// The mixer clock position in seconds.
    #[must_use]
    pub const fn mixer_time(&self) -> f64 {
        self.mixer_time
    }

    /// Seeds the mixer clock, for hosts that keep their own monotonic clock.
    pub fn set_mixer_time(&mut self, seconds: f64) {
        if seconds.is_finite() {
            self.mixer_time = seconds.max(0.0);
        }
    }

    /// Sets the local player used to gate `AudioDeviceOutput.Player` routing.
    ///
    /// `None` behaves like a server: every output renders.
    pub fn set_local_player(&mut self, player: Option<u64>) {
        self.local_player = player;
    }

    /// Provides the decoded samples for a producer node.
    pub fn add_source(&mut self, node: u64, source: &'a dyn SampleSource) {
        self.sources.insert(node, source);
    }

    /// Renders `frames` output frames, adding each device output and clamping
    /// every sample to `-1..=1`.
    ///
    /// Player playheads advance by `1 / sample_rate` seconds per frame, so a
    /// single render call is one mixer buffer.
    pub fn render(&mut self, frames: usize) -> Vec<f32> {
        let mut output = Vec::with_capacity(frames * self.channels);
        if frames == 0 {
            return output;
        }
        let dt = 1.0 / f64::from(self.sample_rate);
        let devices: Vec<u64> = self
            .graph
            .nodes()
            .filter(|node| node.class == WirableClass::AudioDeviceOutput)
            .map(|node| node.id)
            .collect();
        let players: Vec<u64> = self
            .graph
            .nodes()
            .filter(|node| node.class == WirableClass::AudioPlayer)
            .map(|node| node.id)
            .collect();
        let mut frame = vec![0.0_f32; self.channels];
        for _ in 0..frames {
            self.memo.clear();
            self.visiting.clear();
            frame.iter_mut().for_each(|sample| *sample = 0.0);
            for &device in &devices {
                if self.device_is_silenced(device) {
                    continue;
                }
                let signal = self.eval_input_sum(device, "Input", dt);
                for (target, sample) in frame.iter_mut().zip(signal.iter()) {
                    *target += *sample;
                }
            }
            for sample in &frame {
                let sample = if sample.is_finite() {
                    sample.clamp(-1.0, 1.0)
                } else {
                    0.0
                };
                output.push(sample);
            }
            self.mixer_time += dt;
            for &player_id in &players {
                if let Some(player) = self
                    .graph
                    .node_mut(player_id)
                    .and_then(|node| node.player_mut())
                {
                    player.advance(self.mixer_time, dt);
                }
            }
        }
        output
    }

    /// Renders `frames` interleaved stereo frames, panning spatial emitters.
    ///
    /// This is the stereo variant of [`GraphMixer::render`]. It switches the
    /// mixer to two channels when needed and leaves it there; switching the
    /// channel count rebuilds any equalizer state. A listener pans each
    /// emitter towards its side of the listener's `right` axis with the
    /// constant-power law in [`pan_gains`]; non-spatial streams are centred
    /// and a mono source is duplicated to both channels.
    pub fn render_stereo(&mut self, frames: usize) -> Vec<f32> {
        if self.channels != 2 {
            self.set_channels(2);
        }
        self.render(frames)
    }

    fn device_is_silenced(&self, device: u64) -> bool {
        let selected = match self.graph.node(device).map(|node| &node.data) {
            Some(NodeData::DeviceOutput(output)) => output.player,
            _ => None,
        };
        match (selected, self.local_player) {
            (Some(selected), Some(local)) => selected != local,
            _ => false,
        }
    }

    fn eval_input_sum(&mut self, node: u64, pin: &str, dt: f64) -> Vec<f32> {
        let mut sum = vec![0.0_f32; self.channels];
        let bindings: Vec<(u64, String)> = self
            .graph
            .connected_bindings()
            .values()
            .filter(|binding| binding.target == node && binding.target_name == pin)
            .map(|binding| (binding.source, binding.source_name.clone()))
            .collect();
        for (source, source_pin) in bindings {
            let signal = self.eval_output_pin(source, &source_pin, dt);
            for (target, sample) in sum.iter_mut().zip(signal.iter()) {
                *target += *sample;
            }
        }
        sum
    }

    fn eval_output_pin(&mut self, node: u64, pin: &str, dt: f64) -> Vec<f32> {
        let Some(node_ref) = self.graph.node(node) else {
            return vec![0.0; self.channels];
        };
        let class = node_ref.class;
        if class == WirableClass::AudioChannelSplitter {
            let layout = match &node_ref.data {
                NodeData::ChannelSplitter(layout) => *layout,
                _ => return vec![0.0; self.channels],
            };
            let enabled = pin == "Output" || layout.splitter_pins().contains(&pin);
            let signal = self.eval_node_core(node, dt);
            return if enabled {
                signal
            } else {
                vec![0.0; self.channels]
            };
        }
        self.eval_node_core(node, dt)
    }

    fn eval_node_core(&mut self, node: u64, dt: f64) -> Vec<f32> {
        let key = (node, 0);
        if let Some(signal) = self.memo.get(&key) {
            return signal.clone();
        }
        if !self.visiting.insert(key) {
            return vec![0.0; self.channels];
        }
        let signal = self.compute_node(node, dt);
        self.visiting.remove(&key);
        self.memo.insert(key, signal.clone());
        signal
    }

    fn compute_node(&mut self, node: u64, dt: f64) -> Vec<f32> {
        let Some(node_ref) = self.graph.node(node) else {
            return vec![0.0; self.channels];
        };
        let class = node_ref.class;
        match class {
            WirableClass::AudioPlayer => self.eval_player(node),
            WirableClass::AudioListener => self.eval_listener(node, dt),
            WirableClass::AudioDeviceInput => self.eval_device_input(node),
            WirableClass::AudioFader => {
                let gain = match &node_ref.data {
                    NodeData::Fader(fader) => fader.gain(),
                    _ => 1.0,
                };
                let input = self.eval_input_sum(node, "Input", dt);
                scale(input, gain)
            }
            WirableClass::AudioEqualizer => self.eval_equalizer(node, dt),
            WirableClass::AudioFilter => self.eval_filter(node, dt),
            WirableClass::AudioCompressor => self.eval_compressor(node, dt),
            WirableClass::AudioLimiter => self.eval_limiter(node, dt),
            WirableClass::AudioGate => self.eval_gate(node, dt),
            WirableClass::AudioChannelMixer
            | WirableClass::AudioChannelSplitter
            | WirableClass::AudioDistortion
            | WirableClass::AudioEcho
            | WirableClass::AudioFlanger
            | WirableClass::AudioPitchShifter
            | WirableClass::AudioReverb
            | WirableClass::AudioTremolo
            | WirableClass::AudioChorus => self.eval_input_sum(node, "Input", dt),
            _ => vec![0.0; self.channels],
        }
    }

    fn eval_player(&mut self, node: u64) -> Vec<f32> {
        let Some(player) = self.graph.node(node).and_then(|node| node.player()) else {
            return vec![0.0; self.channels];
        };
        if !player.is_playing() || !player.is_advancing() || !player.is_ready() {
            return vec![0.0; self.channels];
        }
        let time_position = player.time_position();
        let volume = player.volume();
        let Some(source) = self.sources.get(&node).copied() else {
            return vec![0.0; self.channels];
        };
        let position = time_position * f64::from(source.sample_rate());
        let source_channels = source.channels().max(1);
        let mut signal = vec![0.0_f32; self.channels];
        for (channel, sample) in signal.iter_mut().enumerate() {
            let source_channel = if source_channels == 1 { 0 } else { channel };
            *sample = source.sample_linear(position, source_channel) * volume;
        }
        signal
    }

    fn eval_device_input(&mut self, node: u64) -> Vec<f32> {
        let gain = match self.graph.node(node).map(|node| &node.data) {
            Some(NodeData::DeviceInput(input)) => input.gain(),
            _ => 1.0,
        };
        let Some(source) = self.sources.get(&node).copied() else {
            return vec![0.0; self.channels];
        };
        let mut signal = vec![0.0_f32; self.channels];
        let source_channels = source.channels().max(1);
        for (channel, sample) in signal.iter_mut().enumerate() {
            let source_channel = if source_channels == 1 { 0 } else { channel };
            *sample = source.sample(0, source_channel) * gain;
        }
        signal
    }

    fn eval_listener(&mut self, node: u64, dt: f64) -> Vec<f32> {
        let emitters: Vec<u64> = self
            .graph
            .nodes()
            .filter(|candidate| candidate.class == WirableClass::AudioEmitter)
            .map(|candidate| candidate.id)
            .collect();
        let stereo = self.channels == 2;
        let listener_frame = self
            .graph
            .node(node)
            .and_then(|node| node.listener())
            .and_then(|listener| listener.world_cframe);
        let mut signal = vec![0.0_f32; self.channels];
        for emitter in emitters {
            let audibility = self.graph.audibility(emitter, node);
            if audibility <= 0.0 {
                continue;
            }
            let emitted = self.eval_input_sum(emitter, "Input", dt);
            if stereo {
                let emitter_position = self
                    .graph
                    .node(emitter)
                    .and_then(|node| node.emitter())
                    .and_then(|emitter| emitter.world_cframe)
                    .map(CFrame::position);
                let (left, right) = match (listener_frame, emitter_position) {
                    (Some(listener), Some(position)) => {
                        pan_gains(listener.right_vector(), position - listener.position())
                    }
                    _ => (0.0, 0.0),
                };
                // Spatial panning needs a mono contribution; the public
                // reference fixes no down-mix coefficients, so the first
                // channel drives the pan.
                let mono = emitted.first().copied().unwrap_or(0.0);
                signal[0] += mono * audibility * left;
                if let Some(right_channel) = signal.get_mut(1) {
                    *right_channel += mono * audibility * right;
                }
            } else {
                for (target, sample) in signal.iter_mut().zip(emitted.iter()) {
                    *target += *sample * audibility;
                }
            }
        }
        signal
    }

    fn eval_equalizer(&mut self, node: u64, dt: f64) -> Vec<f32> {
        let (params, bypass) = match self.graph.node(node).map(|node| &node.data) {
            Some(NodeData::Equalizer(equalizer)) => (equalizer.params, equalizer.bypass),
            _ => return vec![0.0; self.channels],
        };
        let mut input = self.eval_input_sum(node, "Input", dt);
        if bypass {
            return input;
        }
        let processor = self
            .equalizers
            .entry(node)
            .or_insert_with(|| EqualizerProcessor::new(params, self.sample_rate, self.channels));
        if processor.params() != params {
            *processor = EqualizerProcessor::new(params, self.sample_rate, self.channels);
        }
        for (channel, sample) in input.iter_mut().enumerate() {
            *sample = processor.process_sample(channel, *sample);
        }
        input
    }

    fn eval_filter(&mut self, node: u64, dt: f64) -> Vec<f32> {
        let (params, bypass) = match self.graph.node(node).map(|node| &node.data) {
            Some(NodeData::Filter(filter)) => (filter.params, filter.bypass),
            _ => return vec![0.0; self.channels],
        };
        let mut input = self.eval_input_sum(node, "Input", dt);
        if bypass {
            return input;
        }
        let processor = self
            .filters
            .entry(node)
            .or_insert_with(|| FilterProcessor::new(params, self.sample_rate, self.channels));
        if processor.params() != params {
            processor.set_params(params);
        }
        for (channel, sample) in input.iter_mut().enumerate() {
            *sample = processor.process_sample(channel, *sample);
        }
        input
    }

    fn eval_compressor(&mut self, node: u64, dt: f64) -> Vec<f32> {
        let (params, bypass) = match self.graph.node(node).map(|node| &node.data) {
            Some(NodeData::Compressor(compressor)) => (compressor.params, compressor.bypass),
            _ => return vec![0.0; self.channels],
        };
        let mut input = self.eval_input_sum(node, "Input", dt);
        if bypass {
            return input;
        }
        let has_sidechain = self
            .graph
            .connected_bindings()
            .values()
            .any(|binding| binding.target == node && binding.target_name == "Sidechain");
        let detector = if has_sidechain {
            self.eval_input_sum(node, "Sidechain", dt)
        } else {
            input.clone()
        };
        let gain = params.gain(level_db(peak(&detector)));
        for sample in &mut input {
            *sample *= gain;
        }
        input
    }

    fn eval_limiter(&mut self, node: u64, dt: f64) -> Vec<f32> {
        let (params, bypass) = match self.graph.node(node).map(|node| &node.data) {
            Some(NodeData::Limiter(limiter)) => (limiter.params, limiter.bypass),
            _ => return vec![0.0; self.channels],
        };
        let mut input = self.eval_input_sum(node, "Input", dt);
        if bypass {
            return input;
        }
        let gain = params.gain(level_db(peak(&input)));
        for sample in &mut input {
            *sample *= gain;
        }
        input
    }

    fn eval_gate(&mut self, node: u64, dt: f64) -> Vec<f32> {
        let bypass = match self.graph.node(node).map(|node| &node.data) {
            Some(NodeData::Gate(gate)) => gate.bypass,
            _ => return vec![0.0; self.channels],
        };
        let mut input = self.eval_input_sum(node, "Input", dt);
        if bypass {
            return input;
        }
        let gain = match self.graph.node_mut(node).map(|node| &mut node.data) {
            Some(NodeData::Gate(gate)) => gate.gate.process(level_db(peak(&input)), dt as f32),
            _ => 1.0,
        };
        for sample in &mut input {
            *sample *= gain;
        }
        input
    }
}

fn scale(mut signal: Vec<f32>, gain: f32) -> Vec<f32> {
    for sample in &mut signal {
        *sample *= gain;
    }
    signal
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::{EqualizerBand, LegacyEffectClass};
    use crate::graph::{GraphNode, NodeData, Wire, frame_at};
    use crate::source::SampleBuffer;
    use rbx_math::Vector3;

    fn approx(actual: f32, expected: f32) {
        assert!((actual - expected).abs() < 1e-6, "{actual} != {expected}");
    }

    const RATE: u32 = 48_000;

    fn constant(value: f32) -> SampleBuffer {
        SampleBuffer::mono(RATE, vec![value; 256]).unwrap()
    }

    struct Fixture {
        graph: Graph,
        next: u64,
    }

    impl Fixture {
        fn new() -> Self {
            Self {
                graph: Graph::new(),
                next: 1,
            }
        }

        fn node(&mut self, class: WirableClass) -> u64 {
            let id = self.next;
            self.next += 1;
            let mut node = GraphNode::new(id, class);
            node.attached = true;
            self.graph.insert_node(node);
            id
        }

        fn player(&mut self, volume: f32) -> u64 {
            let id = self.node(WirableClass::AudioPlayer);
            let player = self.graph.node_mut(id).unwrap().player_mut().unwrap();
            player.set_asset("asset");
            player.on_loaded(1_000_000.0);
            player.set_volume(volume).unwrap();
            player.play(None);
            id
        }

        fn fader(&mut self, volume: f32) -> u64 {
            let id = self.node(WirableClass::AudioFader);
            self.graph.set_fader_volume(id, volume).unwrap();
            id
        }

        fn emitter(&mut self, at: Vector3) -> u64 {
            let id = self.node(WirableClass::AudioEmitter);
            self.graph
                .set_emitter_position(id, Some(frame_at(at)))
                .unwrap();
            id
        }

        fn listener(&mut self, at: Vector3) -> u64 {
            let id = self.node(WirableClass::AudioListener);
            self.graph
                .set_listener_position(id, Some(frame_at(at)))
                .unwrap();
            id
        }

        fn device(&mut self) -> u64 {
            self.node(WirableClass::AudioDeviceOutput)
        }

        fn wire(&mut self, source: u64, source_name: &str, target: u64, target_name: &str) {
            let id = self.next;
            self.next += 1;
            self.graph
                .insert_wire(Wire::between(id, source, source_name, target, target_name));
            assert!(
                self.graph.wire_connected(id),
                "wire {source}->{target} disconnected"
            );
        }
    }

    #[test]
    fn t10_graph_gain_and_mixing() {
        // Player 2 -> Fader 0.5 -> Fader 0.25 -> Emitter -> Listener.
        let mut fixture = Fixture::new();
        let source = constant(1.0);
        let player = fixture.player(2.0);
        let first = fixture.fader(0.5);
        let second = fixture.fader(0.25);
        let emitter = fixture.emitter(Vector3::ZERO);
        let listener = fixture.listener(Vector3::new(0.0, 0.0, -5.0));
        let device = fixture.device();
        fixture.wire(player, "Output", first, "Input");
        fixture.wire(first, "Output", second, "Input");
        fixture.wire(second, "Output", emitter, "Input");
        fixture.wire(listener, "Output", device, "Input");
        let mut mixer = GraphMixer::new(&mut fixture.graph, RATE as f32);
        mixer.add_source(player, &source);
        let rendered = mixer.render(1);
        approx(rendered[0], 0.2);
    }

    #[test]
    fn t10_fan_in_and_fan_out() {
        // Players 1 and 0.5 -> one Fader 0.5 -> Emitter 0.5.
        let mut fixture = Fixture::new();
        let low = constant(1.0);
        let player_a = fixture.player(1.0);
        let player_b = fixture.player(0.5);
        let fader = fixture.fader(0.5);
        let emitter = fixture.emitter(Vector3::ZERO);
        let listener = fixture.listener(Vector3::new(0.0, 0.0, -8.0));
        let device = fixture.device();
        fixture.wire(player_a, "Output", fader, "Input");
        fixture.wire(player_b, "Output", fader, "Input");
        fixture.wire(fader, "Output", emitter, "Input");
        fixture.wire(listener, "Output", device, "Input");
        let mut mixer = GraphMixer::new(&mut fixture.graph, RATE as f32);
        mixer.add_source(player_a, &low);
        mixer.add_source(player_b, &low);
        let rendered = mixer.render(1);
        approx(rendered[0], (1.0 + 0.5) * 0.5 * 0.5);
    }

    #[test]
    fn t10_fan_out_does_not_divide() {
        // Player 1 -> two emitters at 0.5 and 0.25 audibility -> one listener.
        let mut fixture = Fixture::new();
        let source = constant(1.0);
        let player = fixture.player(1.0);
        let near = fixture.emitter(Vector3::new(0.0, 0.0, -8.0));
        let far = fixture.emitter(Vector3::new(0.0, 0.0, -16.0));
        let listener = fixture.listener(Vector3::ZERO);
        let device = fixture.device();
        fixture.wire(player, "Output", near, "Input");
        fixture.wire(player, "Output", far, "Input");
        fixture.wire(listener, "Output", device, "Input");
        let mut mixer = GraphMixer::new(&mut fixture.graph, RATE as f32);
        mixer.add_source(player, &source);
        let rendered = mixer.render(1);
        approx(rendered[0], 1.0 * 0.5 + 1.0 * 0.25);
    }

    #[test]
    fn t10_two_emitters_audibility_sum() {
        // Two players, each through its own emitter at 0.5 and 0.25.
        let mut fixture = Fixture::new();
        let low = constant(1.0);
        let loud = constant(1.0);
        let player_low = fixture.player(1.0);
        let player_loud = fixture.player(2.0);
        let near = fixture.emitter(Vector3::new(0.0, 0.0, -8.0));
        let far = fixture.emitter(Vector3::new(0.0, 0.0, -16.0));
        let listener = fixture.listener(Vector3::ZERO);
        let device = fixture.device();
        fixture.wire(player_low, "Output", near, "Input");
        fixture.wire(player_loud, "Output", far, "Input");
        fixture.wire(listener, "Output", device, "Input");
        let mut mixer = GraphMixer::new(&mut fixture.graph, RATE as f32);
        mixer.add_source(player_low, &low);
        mixer.add_source(player_loud, &loud);
        let rendered = mixer.render(1);
        approx(rendered[0], 1.0 * 0.5 + 2.0 * 0.25);
    }

    #[test]
    fn t10_bypass_and_clipping() {
        let mut fixture = Fixture::new();
        let source = constant(1.0);
        let player = fixture.player(1.0);
        let fader = fixture.fader(0.0);
        if let Some(NodeData::Fader(fader_data)) =
            fixture.graph.node_mut(fader).map(|node| &mut node.data)
        {
            fader_data.bypass = true;
        }
        let emitter = fixture.emitter(Vector3::ZERO);
        let listener = fixture.listener(Vector3::new(0.0, 0.0, -8.0));
        let device = fixture.device();
        fixture.wire(player, "Output", fader, "Input");
        fixture.wire(fader, "Output", emitter, "Input");
        fixture.wire(listener, "Output", device, "Input");
        let mut mixer = GraphMixer::new(&mut fixture.graph, RATE as f32);
        mixer.add_source(player, &source);
        approx(mixer.render(1)[0], 0.5);

        // Two unity players directly into the device clip at 1.
        let mut fixture = Fixture::new();
        let source = constant(1.0);
        let a = fixture.player(1.0);
        let b = fixture.player(1.0);
        let device = fixture.device();
        fixture.wire(a, "Output", device, "Input");
        fixture.wire(b, "Output", device, "Input");
        let mut mixer = GraphMixer::new(&mut fixture.graph, RATE as f32);
        mixer.add_source(a, &source);
        mixer.add_source(b, &source);
        approx(mixer.render(1)[0], 1.0);

        // Two half-scale players sum to exactly one.
        let mut fixture = Fixture::new();
        let half = constant(0.5);
        let a = fixture.player(1.0);
        let b = fixture.player(1.0);
        let device = fixture.device();
        fixture.wire(a, "Output", device, "Input");
        fixture.wire(b, "Output", device, "Input");
        let mut mixer = GraphMixer::new(&mut fixture.graph, RATE as f32);
        mixer.add_source(a, &half);
        mixer.add_source(b, &half);
        approx(mixer.render(1)[0], 1.0);
    }

    #[test]
    fn t10_mismatched_groups_are_silent() {
        let mut fixture = Fixture::new();
        let source = constant(1.0);
        let player = fixture.player(1.0);
        let emitter = fixture.emitter(Vector3::ZERO);
        if let Some(emitter_data) = fixture
            .graph
            .node_mut(emitter)
            .and_then(|node| node.emitter_mut())
        {
            emitter_data.interaction_group = "a".into();
        }
        let listener = fixture.listener(Vector3::new(0.0, 0.0, -5.0));
        if let Some(listener_data) = fixture
            .graph
            .node_mut(listener)
            .and_then(|node| node.listener_mut())
        {
            listener_data.interaction_group = "b".into();
        }
        let device = fixture.device();
        fixture.wire(player, "Output", emitter, "Input");
        fixture.wire(listener, "Output", device, "Input");
        let mut mixer = GraphMixer::new(&mut fixture.graph, RATE as f32);
        mixer.add_source(player, &source);
        approx(mixer.render(1)[0], 0.0);
    }

    #[test]
    fn legacy_voice_stereo_panning() {
        let source = SampleBuffer::mono(RATE, vec![1.0; 4]).unwrap();
        let mut voice = LegacyVoice::new(&source, RATE as f32, 1, 1.0, 1.0);
        let mut out = [0.0_f32; 4];
        voice.mix_into_stereo(&mut out, 0.0, 1.0);
        approx(out[0], 0.0);
        approx(out[1], 1.0);
        approx(out[2], 0.0);
        approx(out[3], 1.0);

        let mut voice = LegacyVoice::new(&source, RATE as f32, 1, 1.0, 1.0);
        let mut out = [0.0_f32; 4];
        voice.mix_into_stereo(&mut out, 1.0, 0.0);
        approx(out[0], 1.0);
        approx(out[1], 0.0);
        approx(out[2], 1.0);
        approx(out[3], 0.0);
    }

    #[test]
    fn graph_stereo_panning_follows_the_listener_right_axis() {
        // An emitter on the listener's right favours the right channel.
        let mut fixture = Fixture::new();
        let source = constant(1.0);
        let player = fixture.player(1.0);
        let emitter = fixture.emitter(Vector3::new(8.0, 0.0, 0.0));
        let listener = fixture.listener(Vector3::ZERO);
        let device = fixture.device();
        fixture.wire(player, "Output", emitter, "Input");
        fixture.wire(listener, "Output", device, "Input");
        let mut mixer = GraphMixer::new(&mut fixture.graph, RATE as f32);
        mixer.add_source(player, &source);
        let rendered = mixer.render_stereo(1);
        assert_eq!(rendered.len(), 2);
        approx(rendered[0], 0.0);
        approx(rendered[1], 0.5);

        // The converse: an emitter on the left favours the left channel.
        let mut fixture = Fixture::new();
        let source = constant(1.0);
        let player = fixture.player(1.0);
        let emitter = fixture.emitter(Vector3::new(-8.0, 0.0, 0.0));
        let listener = fixture.listener(Vector3::ZERO);
        let device = fixture.device();
        fixture.wire(player, "Output", emitter, "Input");
        fixture.wire(listener, "Output", device, "Input");
        let mut mixer = GraphMixer::new(&mut fixture.graph, RATE as f32);
        mixer.add_source(player, &source);
        let rendered = mixer.render_stereo(1);
        approx(rendered[0], 0.5);
        approx(rendered[1], 0.0);
    }

    #[test]
    fn graph_stereo_direct_streams_are_centred() {
        // A non-spatial mono stream reaches both channels unchanged.
        let mut fixture = Fixture::new();
        let source = constant(1.0);
        let player = fixture.player(1.0);
        let device = fixture.device();
        fixture.wire(player, "Output", device, "Input");
        let mut mixer = GraphMixer::new(&mut fixture.graph, RATE as f32);
        mixer.add_source(player, &source);
        let rendered = mixer.render_stereo(1);
        assert_eq!(rendered.len(), 2);
        approx(rendered[0], 1.0);
        approx(rendered[1], 1.0);

        // A genuinely stereo source keeps its two channels.
        let mut fixture = Fixture::new();
        let stereo = SampleBuffer::new(RATE, 2, vec![0.25, 0.75, 0.25, 0.75]).unwrap();
        let player = fixture.player(1.0);
        let device = fixture.device();
        fixture.wire(player, "Output", device, "Input");
        let mut mixer = GraphMixer::new(&mut fixture.graph, RATE as f32);
        mixer.add_source(player, &stereo);
        let rendered = mixer.render_stereo(1);
        approx(rendered[0], 0.25);
        approx(rendered[1], 0.75);
    }

    #[test]
    fn legacy_stage_gain_composition() {
        let mut groups = SoundGroups::new();
        let mut outer = crate::group::SoundGroup::new(1);
        outer.set_volume(0.5).unwrap();
        groups.insert(outer);
        let mut inner = crate::group::SoundGroup::new(2);
        inner.set_volume(0.5).unwrap();
        inner.parent = Some(1);
        groups.insert(inner);

        let mut sound = crate::sound::Sound::new(1);
        sound.set_volume(0.5).unwrap();
        let source = SampleBuffer::mono(RATE, vec![1.0; 16]).unwrap();
        let mut voice = LegacyVoice::for_sound(
            &source,
            &sound,
            &[],
            &groups,
            LegacyVoiceOptions {
                start_group: Some(2),
                output_sample_rate: RATE as f32,
                ..LegacyVoiceOptions::default()
            },
        );
        let mut out = vec![0.0; 4];
        voice.mix_into(&mut out);
        for sample in out {
            approx(sample, 0.5 * 0.5 * 0.5);
        }
    }

    #[test]
    fn legacy_equalizer_stage_low_band() {
        let effect = LegacyEffect::new(LegacyEffectKind::Equalizer {
            high_gain: 0.0,
            low_gain: -6.0,
            mid_gain: 0.0,
        });
        let stages = legacy_stages(
            &SoundGroups::new(),
            &[effect],
            1.0,
            None,
            1.0,
            RATE as f32,
            1,
        );
        // A constant signal is entirely in the low band after the filters
        // settle, but the first sample sees only part of the low band.
        let source = SampleBuffer::mono(RATE, vec![1.0; 4096]).unwrap();
        let mut voice = LegacyVoice::new(&source, RATE as f32, 1, 1.0, 1.0);
        voice.set_stages(stages);
        let mut out = vec![0.0; 4096];
        voice.mix_into(&mut out);
        // The one-pole low band settles close to the -6 dB gain.
        approx(
            out[4095],
            EqualizerParams::legacy(-6.0, 0.0, 0.0).band_gain(EqualizerBand::Low),
        );
    }

    #[test]
    fn legacy_compressor_stage_equation() {
        let effect = LegacyEffect::new(LegacyEffectKind::Compressor {
            attack: 0.1,
            gain_makeup: 0.0,
            ratio: 4.0,
            release: 0.1,
            threshold: -20.0,
        });
        let stages = legacy_stages(
            &SoundGroups::new(),
            &[effect],
            1.0,
            None,
            1.0,
            RATE as f32,
            1,
        );
        let input_amplitude = crate::math::db_to_amplitude(-4.0);
        let source = SampleBuffer::mono(RATE, vec![input_amplitude; 4]).unwrap();
        let mut voice = LegacyVoice::new(&source, RATE as f32, 1, 1.0, 1.0);
        voice.set_stages(stages);
        let mut out = vec![0.0; 4];
        voice.mix_into(&mut out);
        approx(
            out[0],
            input_amplitude * crate::math::db_to_amplitude(-12.0),
        );
    }

    #[test]
    fn legacy_effects_are_ordered_by_priority() {
        let mut first = LegacyEffect::with_defaults(LegacyEffectClass::Compressor);
        first.priority = 2;
        if let LegacyEffectKind::Compressor { threshold, .. } = &mut first.kind {
            *threshold = -20.0;
        }
        let mut second = LegacyEffect::new(LegacyEffectKind::Equalizer {
            high_gain: 0.0,
            low_gain: 0.0,
            mid_gain: 0.0,
        });
        second.priority = 1;
        let stages = legacy_stages(
            &SoundGroups::new(),
            &[first, second],
            1.0,
            None,
            1.0,
            RATE as f32,
            1,
        );
        // Gain(volume), Gain(rolloff), Compressor, Equalizer in some order.
        let kinds: Vec<&'static str> = stages
            .iter()
            .map(|stage| match stage {
                VoiceStage::Gain(_) => "gain",
                VoiceStage::Compressor(_) => "compressor",
                VoiceStage::Limiter(_) => "limiter",
                VoiceStage::Gate(_) => "gate",
                VoiceStage::Equalizer(_) => "equalizer",
            })
            .collect();
        let equalizer = kinds.iter().position(|kind| *kind == "equalizer").unwrap();
        let compressor = kinds.iter().position(|kind| *kind == "compressor").unwrap();
        assert!(compressor < equalizer);
        assert_eq!(kinds.len(), 4);
    }
}
