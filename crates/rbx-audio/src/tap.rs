//! A read-only signal tap over the advanced graph.
//!
//! The host needs the signal arriving at one node's input pin without running
//! the audible mixer: metering an `AudioAnalyzer`, filling an
//! `AudioStreamReader` and recording an `AudioRecorder` all observe a stream
//! rather than render it. [`GraphTap`] evaluates the graph upstream of a node
//! for a fixed number of frames, starting at each player's current
//! playhead, and never changes graph state.
//!
//! The tap is deliberately stateless. Stateful processors upstream (the
//! equalizer, compressor, limiter, gate, `AudioFilter` and the legacy effects)
//! pass the signal through unchanged, and a `WiringChanged` cycle is broken
//! the same way the mixer's memoisation breaks it. `docs/spec/audio.md` §8.14
//! records that limitation: an analyzer on a filtered stream sees the signal
//! before the filter, while the audible mix runs the filter.

use std::collections::{BTreeMap, BTreeSet};

use rbx_math::CFrame;

use crate::graph::{Graph, NodeData, WirableClass};
use crate::math::pan_gains;
use crate::source::SampleSource;

/// A read-only probe of one input pin of the advanced graph.
#[derive(Debug)]
pub struct GraphTap<'a> {
    graph: &'a Graph,
    sources: BTreeMap<u64, &'a dyn SampleSource>,
    sample_rate: f32,
    channels: usize,
    /// Per-frame memoisation of the recursive evaluation.
    memo: BTreeMap<u64, Vec<f32>>,
    /// Nodes on the current recursion path, so a wire cycle reads silence.
    visiting: BTreeSet<u64>,
}

impl<'a> GraphTap<'a> {
    /// Builds a tap over `graph` at `sample_rate` hertz with one channel.
    #[must_use]
    pub fn new(graph: &'a Graph, sample_rate: f32) -> Self {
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
            memo: BTreeMap::new(),
            visiting: BTreeSet::new(),
        }
    }

    /// Sets the probe's interleaved channel count.
    pub fn set_channels(&mut self, channels: usize) {
        self.channels = channels.max(1);
    }

    /// Supplies decoded samples for a producer node.
    pub fn add_source(&mut self, node: u64, source: &'a dyn SampleSource) {
        self.sources.insert(node, source);
    }

    /// Probes one input pin for `frames` frames of interleaved samples.
    ///
    /// The signal is what the mixer would sum at that pin for the next
    /// `frames` frames from the current playheads, with the stateless
    /// limitations in the module docs. No playhead moves.
    pub fn probe_input(&mut self, node: u64, pin: &str, frames: usize) -> Vec<f32> {
        let mut output = vec![0.0f32; frames * self.channels];
        let dt = 1.0 / self.sample_rate;
        for frame in 0..frames {
            self.memo.clear();
            self.visiting.clear();
            let signal = self.eval_input_sum(node, pin, frame, dt);
            let start = frame * self.channels;
            output[start..start + self.channels].copy_from_slice(&signal);
        }
        output
    }

    /// Probes one input pin and down-mixes the result to mono.
    ///
    /// Mono is the arithmetic mean of the evaluated channels, the same
    /// down-mix the analyzer and recorder use.
    pub fn probe_input_mono(&mut self, node: u64, pin: &str, frames: usize) -> Vec<f32> {
        let signal = self.probe_input(node, pin, frames);
        if self.channels == 1 {
            return signal;
        }
        let channels = self.channels;
        signal
            .chunks_exact(channels)
            .map(|frame| frame.iter().sum::<f32>() / channels as f32)
            .collect()
    }

    fn eval_input_sum(&mut self, node: u64, pin: &str, frame: usize, dt: f32) -> Vec<f32> {
        let bindings: Vec<(u64, String)> = self
            .graph
            .connected_bindings()
            .values()
            .filter(|binding| binding.target == node && binding.target_name == pin)
            .map(|binding| (binding.source, binding.source_name.clone()))
            .collect();
        let mut sum = vec![0.0f32; self.channels];
        for (source, source_pin) in bindings {
            let signal = self.eval_output(source, &source_pin, frame, dt);
            for (target, sample) in sum.iter_mut().zip(signal.iter()) {
                *target += *sample;
            }
        }
        sum
    }

    fn eval_output(&mut self, node: u64, pin: &str, frame: usize, dt: f32) -> Vec<f32> {
        let Some(node_ref) = self.graph.node(node) else {
            return vec![0.0; self.channels];
        };
        if node_ref.class == WirableClass::AudioChannelSplitter {
            let enabled = match &node_ref.data {
                NodeData::ChannelSplitter(layout) => {
                    pin == "Output" || layout.splitter_pins().contains(&pin)
                }
                _ => true,
            };
            if !enabled {
                return vec![0.0; self.channels];
            }
        }
        self.eval_node(node, frame, dt)
    }

    fn eval_node(&mut self, node: u64, frame: usize, dt: f32) -> Vec<f32> {
        if let Some(signal) = self.memo.get(&node) {
            return signal.clone();
        }
        if !self.visiting.insert(node) {
            return vec![0.0; self.channels];
        }
        let signal = self.compute(node, frame, dt);
        self.visiting.remove(&node);
        self.memo.insert(node, signal.clone());
        signal
    }

    fn compute(&mut self, node: u64, frame: usize, dt: f32) -> Vec<f32> {
        let Some(node_ref) = self.graph.node(node) else {
            return vec![0.0; self.channels];
        };
        let class = node_ref.class;
        match class {
            WirableClass::AudioPlayer | WirableClass::AudioTextToSpeech => {
                self.eval_player(node, frame, dt)
            }
            WirableClass::AudioStreamWriter => self.eval_written_stream(node, frame),
            WirableClass::AudioDeviceInput => self.eval_device_input(node, frame),
            WirableClass::AudioListener => self.eval_listener(node, frame, dt),
            WirableClass::AudioEmitter | WirableClass::AudioDeviceOutput => {
                self.eval_input_sum(node, "Input", frame, dt)
            }
            WirableClass::AudioFader => {
                let gain = match &node_ref.data {
                    NodeData::Fader(fader) => fader.gain(),
                    _ => 1.0,
                };
                let mut input = self.eval_input_sum(node, "Input", frame, dt);
                for sample in &mut input {
                    *sample *= gain;
                }
                input
            }
            WirableClass::AudioChannelMixer => {
                // The layout's enabled pins are summed; the reference does not
                // publish the routing matrix.
                let pins = match &node_ref.data {
                    NodeData::ChannelMixer(layout) => layout.mixer_pins(),
                    _ => &[],
                };
                let mut sum = vec![0.0f32; self.channels];
                for pin in pins {
                    let signal = self.eval_input_sum(node, pin, frame, dt);
                    for (target, sample) in sum.iter_mut().zip(signal.iter()) {
                        *target += *sample;
                    }
                }
                sum
            }
            _ if class.input_pins().contains(&"Input") => {
                self.eval_input_sum(node, "Input", frame, dt)
            }
            _ => vec![0.0; self.channels],
        }
    }

    fn eval_player(&mut self, node: u64, frame: usize, dt: f32) -> Vec<f32> {
        let Some(player) = self.graph.node(node).and_then(|node| node.player()) else {
            return vec![0.0; self.channels];
        };
        if !player.is_playing() || !player.is_advancing() || !player.is_ready() {
            return vec![0.0; self.channels];
        }
        let Some(source) = self.sources.get(&node).copied() else {
            return vec![0.0; self.channels];
        };
        let time = player.time_position() + f64::from(frame as f32 * dt) * player.playback_speed();
        let position = time * f64::from(source.sample_rate());
        let source_channels = source.channels().max(1);
        let volume = player.volume();
        let mut signal = vec![0.0f32; self.channels];
        for (channel, sample) in signal.iter_mut().enumerate() {
            let source_channel = if source_channels == 1 { 0 } else { channel };
            *sample = source.sample_linear(position, source_channel) * volume;
        }
        signal
    }

    /// Reads a script-written stream without consuming it.
    ///
    /// The tap is a probe; the writer's ring is drained by the host's device
    /// path, so a reader tapping it always sees the frames buffered at the
    /// probe's start.
    fn eval_written_stream(&mut self, node: u64, frame: usize) -> Vec<f32> {
        let Some(source) = self.sources.get(&node).copied() else {
            return vec![0.0; self.channels];
        };
        let source_channels = source.channels().max(1);
        let mut signal = vec![0.0f32; self.channels];
        for (channel, sample) in signal.iter_mut().enumerate() {
            let source_channel = if source_channels == 1 { 0 } else { channel };
            *sample = source.sample(frame as u64, source_channel);
        }
        signal
    }

    fn eval_device_input(&mut self, node: u64, frame: usize) -> Vec<f32> {
        let gain = match self.graph.node(node).map(|node| &node.data) {
            Some(NodeData::DeviceInput(input)) => input.gain(),
            _ => 1.0,
        };
        let Some(source) = self.sources.get(&node).copied() else {
            return vec![0.0; self.channels];
        };
        let source_channels = source.channels().max(1);
        let mut signal = vec![0.0f32; self.channels];
        for (channel, sample) in signal.iter_mut().enumerate() {
            let source_channel = if source_channels == 1 { 0 } else { channel };
            *sample = source.sample(frame as u64, source_channel) * gain;
        }
        signal
    }

    fn eval_listener(&mut self, node: u64, frame: usize, dt: f32) -> Vec<f32> {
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
        let mut signal = vec![0.0f32; self.channels];
        for emitter in emitters {
            let audibility = self.graph.audibility(emitter, node);
            if audibility <= 0.0 {
                continue;
            }
            let emitted = self.eval_input_sum(emitter, "Input", frame, dt);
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{GraphNode, Wire, frame_at};
    use crate::source::SampleBuffer;
    use crate::stream::StreamRing;
    use rbx_math::Vector3;

    const RATE: u32 = 48_000;

    fn constant(value: f32) -> SampleBuffer {
        SampleBuffer::mono(RATE, vec![value; RATE as usize]).unwrap()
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

        fn wire(&mut self, source: u64, source_name: &str, target: u64, target_name: &str) {
            let id = self.next;
            self.next += 1;
            self.graph
                .insert_wire(Wire::between(id, source, source_name, target, target_name));
            assert!(self.graph.wire_connected(id));
        }
    }

    #[test]
    fn tap_reads_the_same_gain_chain_as_the_mixer() {
        let mut fixture = Fixture::new();
        let source = constant(1.0);
        let player = fixture.player(2.0);
        let fader = fixture.node(WirableClass::AudioFader);
        fixture.graph.set_fader_volume(fader, 0.5).unwrap();
        let reader = fixture.node(WirableClass::AudioStreamReader);
        fixture.wire(player, "Output", fader, "Input");
        fixture.wire(fader, "Output", reader, "Input");
        let mut tap = GraphTap::new(&fixture.graph, RATE as f32);
        tap.add_source(player, &source);
        let signal = tap.probe_input(reader, "Input", 4);
        assert_eq!(signal, vec![1.0; 4]);
    }

    #[test]
    fn tap_does_not_advance_the_playhead() {
        let mut fixture = Fixture::new();
        let source = SampleBuffer::mono(RATE, (0..8).map(|n| n as f32).collect()).unwrap();
        let player = fixture.player(1.0);
        let reader = fixture.node(WirableClass::AudioStreamReader);
        fixture.wire(player, "Output", reader, "Input");
        let mut tap = GraphTap::new(&fixture.graph, RATE as f32);
        tap.add_source(player, &source);
        let first = tap.probe_input(reader, "Input", 4);
        let second = tap.probe_input(reader, "Input", 4);
        assert_eq!(first, second);
        assert_eq!(
            fixture
                .graph
                .node(player)
                .unwrap()
                .player()
                .unwrap()
                .time_position(),
            0.0
        );
    }

    #[test]
    fn tap_applies_listener_audibility() {
        let mut fixture = Fixture::new();
        let source = constant(1.0);
        let player = fixture.player(1.0);
        let emitter = fixture.node(WirableClass::AudioEmitter);
        fixture
            .graph
            .set_emitter_position(emitter, Some(frame_at(Vector3::ZERO)))
            .unwrap();
        let listener = fixture.node(WirableClass::AudioListener);
        fixture
            .graph
            .set_listener_position(listener, Some(frame_at(Vector3::new(0.0, 0.0, -5.0))))
            .unwrap();
        let reader = fixture.node(WirableClass::AudioStreamReader);
        fixture.wire(player, "Output", emitter, "Input");
        fixture.wire(listener, "Output", reader, "Input");
        let mut tap = GraphTap::new(&fixture.graph, RATE as f32);
        tap.add_source(player, &source);
        let signal = tap.probe_input(reader, "Input", 1);
        // The default distance curve at 5 studs of a 4..10,000 range.
        let expected = fixture.graph.audibility(emitter, listener);
        assert!(expected > 0.0);
        assert!((signal[0] - expected).abs() < 1e-6, "{}", signal[0]);
    }

    #[test]
    fn tap_reads_a_script_written_stream() {
        let mut fixture = Fixture::new();
        let writer = fixture.node(WirableClass::AudioStreamWriter);
        let reader = fixture.node(WirableClass::AudioStreamReader);
        fixture.wire(writer, "Output", reader, "Input");
        let mut ring = StreamRing::new(1, 8);
        assert_eq!(ring.write(&[0.25, -0.5, 1.0]), 3);
        let mut tap = GraphTap::new(&fixture.graph, RATE as f32);
        tap.add_source(writer, &ring);
        let signal = tap.probe_input(reader, "Input", 4);
        assert_eq!(signal, vec![0.25, -0.5, 1.0, 0.0]);
        // Probing did not consume the writer's buffer.
        assert_eq!(ring.len(), 3);
    }

    #[test]
    fn tap_is_mono_when_asked() {
        let mut fixture = Fixture::new();
        let source = constant(0.5);
        let player = fixture.player(1.0);
        let reader = fixture.node(WirableClass::AudioStreamReader);
        fixture.wire(player, "Output", reader, "Input");
        let mut tap = GraphTap::new(&fixture.graph, RATE as f32);
        tap.add_source(player, &source);
        let signal = tap.probe_input_mono(reader, "Input", 3);
        assert_eq!(signal, vec![0.5; 3]);
        tap.set_channels(2);
        let stereo = tap.probe_input_mono(reader, "Input", 3);
        assert_eq!(stereo, vec![0.5; 3]);
    }
}
