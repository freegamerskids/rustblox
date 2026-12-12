//! The advanced audio graph: wirable classes, pins, `Wire` connectivity,
//! cycle detection and emitter/listener audibility.

use std::collections::{BTreeMap, BTreeSet};

use rbx_math::{CFrame, Vector3};

use crate::curve::{AttenuationCurve, DistanceAttenuationMode};
use crate::effects::{
    CompressorParams, EqualizerParams, FilterParams, Gate, GateParams, LimiterParams,
};
use crate::error::{AudioError, AudioResult, clamp_checked};
use crate::math::{angle_degrees, distance};
use crate::player::AudioPlayer;

const MIXER_INPUTS: [&str; 13] = [
    "Input",
    "Left",
    "Right",
    "Center",
    "SurroundLeft",
    "SurroundRight",
    "BackLeft",
    "BackRight",
    "Sub",
    "TopLeft",
    "TopRight",
    "TopBackLeft",
    "TopBackRight",
];

const SPLITTER_OUTPUTS: [&str; 13] = [
    "Output",
    "Left",
    "Right",
    "Center",
    "SurroundLeft",
    "SurroundRight",
    "BackLeft",
    "BackRight",
    "Sub",
    "TopLeft",
    "TopRight",
    "TopBackLeft",
    "TopBackRight",
];

const INPUT_OUTPUT: [&str; 1] = ["Input"];
const OUTPUT_ONLY: [&str; 1] = ["Output"];
const NO_PINS: [&str; 0] = [];
const COMPRESSOR_INPUTS: [&str; 2] = ["Input", "Sidechain"];

/// A class that can take part in stream wiring.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WirableClass {
    /// Produces a stream from a loaded asset.
    AudioPlayer,
    /// Broadcasts its input stream into the world.
    AudioEmitter,
    /// Records the world into a stream.
    AudioListener,
    /// Renders the final mix.
    AudioDeviceOutput,
    /// Produces a microphone stream.
    AudioDeviceInput,
    /// Produces synthesized speech.
    AudioTextToSpeech,
    /// Consumes speech for recognition.
    AudioSpeechToText,
    /// Records its input stream.
    AudioRecorder,
    /// Meters its input stream.
    AudioAnalyzer,
    /// Scales its input stream.
    AudioFader,
    /// Three-band equalizer.
    AudioEqualizer,
    /// Compressor with a side-chain input.
    AudioCompressor,
    /// Distortion.
    AudioDistortion,
    /// Echo.
    AudioEcho,
    /// Flanger.
    AudioFlanger,
    /// Pitch shifter.
    AudioPitchShifter,
    /// Reverb.
    AudioReverb,
    /// Tremolo.
    AudioTremolo,
    /// Chorus.
    AudioChorus,
    /// Limiter.
    AudioLimiter,
    /// Resonant filter.
    AudioFilter,
    /// Noise gate.
    AudioGate,
    /// Channel mixer.
    AudioChannelMixer,
    /// Channel splitter.
    AudioChannelSplitter,
    /// Video producer.
    VideoPlayer,
    /// Video consumer.
    VideoDisplay,
    /// Reads script-authored samples from its input stream.
    AudioStreamReader,
    /// Produces the samples a script writes into it.
    AudioStreamWriter,
    /// Produces a procedural wind sound.
    AudioWindSynthesizer,
    /// Streams local audio input over a realtime connection.
    RealtimeMedia,
}

impl WirableClass {
    /// The input pins, in `GetInputPins` order.
    #[must_use]
    pub const fn input_pins(self) -> &'static [&'static str] {
        match self {
            Self::AudioPlayer
            | Self::AudioListener
            | Self::AudioDeviceInput
            | Self::AudioTextToSpeech
            | Self::VideoPlayer
            | Self::AudioStreamWriter
            | Self::AudioWindSynthesizer => &NO_PINS,
            Self::AudioEmitter
            | Self::AudioDeviceOutput
            | Self::AudioSpeechToText
            | Self::AudioRecorder
            | Self::AudioAnalyzer
            | Self::AudioFader
            | Self::AudioEqualizer
            | Self::AudioDistortion
            | Self::AudioEcho
            | Self::AudioFlanger
            | Self::AudioPitchShifter
            | Self::AudioReverb
            | Self::AudioTremolo
            | Self::AudioChorus
            | Self::AudioLimiter
            | Self::AudioFilter
            | Self::AudioGate
            | Self::AudioChannelSplitter
            | Self::AudioStreamReader
            | Self::RealtimeMedia
            | Self::VideoDisplay => &INPUT_OUTPUT,
            Self::AudioCompressor => &COMPRESSOR_INPUTS,
            Self::AudioChannelMixer => &MIXER_INPUTS,
        }
    }

    /// The output pins, in `GetOutputPins` order.
    #[must_use]
    pub const fn output_pins(self) -> &'static [&'static str] {
        match self {
            Self::AudioPlayer
            | Self::AudioListener
            | Self::AudioDeviceInput
            | Self::AudioTextToSpeech
            | Self::VideoPlayer
            | Self::AudioStreamWriter
            | Self::AudioWindSynthesizer
            | Self::AudioFader
            | Self::AudioEqualizer
            | Self::AudioCompressor
            | Self::AudioDistortion
            | Self::AudioEcho
            | Self::AudioFlanger
            | Self::AudioPitchShifter
            | Self::AudioReverb
            | Self::AudioTremolo
            | Self::AudioChorus
            | Self::AudioLimiter
            | Self::AudioFilter
            | Self::AudioGate
            | Self::AudioChannelMixer => &OUTPUT_ONLY,
            Self::AudioChannelSplitter => &SPLITTER_OUTPUTS,
            Self::AudioEmitter
            | Self::AudioDeviceOutput
            | Self::AudioSpeechToText
            | Self::AudioRecorder
            | Self::AudioAnalyzer
            | Self::AudioStreamReader
            | Self::RealtimeMedia
            | Self::VideoDisplay => &NO_PINS,
        }
    }

    /// Whether `name` is one of this class's input pins.
    #[must_use]
    pub fn has_input_pin(self, name: &str) -> bool {
        self.input_pins().contains(&name)
    }

    /// Whether `name` is one of this class's output pins.
    #[must_use]
    pub fn has_output_pin(self, name: &str) -> bool {
        self.output_pins().contains(&name)
    }

    /// Whether the class supports stream wiring at all.
    #[must_use]
    pub const fn is_wirable(self) -> bool {
        !self.input_pins().is_empty() || !self.output_pins().is_empty()
    }
}

/// The `AudioChannelLayout` values used by the channel nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChannelLayout {
    /// One channel.
    Mono,
    /// Two channels.
    #[default]
    Stereo,
    /// Four channels.
    Quad,
    /// Five channels.
    Surround5,
    /// Six channels.
    Surround51,
    /// Eight channels.
    Surround71,
    /// Twelve channels.
    Surround714,
}

impl ChannelLayout {
    /// The number of channels the layout carries.
    #[must_use]
    pub const fn channel_count(self) -> usize {
        match self {
            Self::Mono => 1,
            Self::Stereo => 2,
            Self::Quad => 4,
            Self::Surround5 => 5,
            Self::Surround51 => 6,
            Self::Surround71 => 8,
            Self::Surround714 => 12,
        }
    }

    /// The channel input pins the layout consumes on an
    /// `AudioChannelMixer`.
    ///
    /// The exact routing coefficients are not public, so the layout only
    /// selects which named pins carry streams: `Mono` uses `Center`,
    /// `Stereo` the two front pins, `Quad` adds the back pair, `Surround5`
    /// uses the centre and surround pair, `Surround51` adds `Sub`,
    /// `Surround71` adds the back pair and `Surround714` adds the four top
    /// pins.
    #[must_use]
    pub const fn mixer_pins(self) -> &'static [&'static str] {
        self.channel_pins()
    }

    /// The channel output pins the layout produces on an
    /// `AudioChannelSplitter`.
    #[must_use]
    pub const fn splitter_pins(self) -> &'static [&'static str] {
        self.channel_pins()
    }

    const fn channel_pins(self) -> &'static [&'static str] {
        match self {
            Self::Mono => &["Center"],
            Self::Stereo => &["Left", "Right"],
            Self::Quad => &["Left", "Right", "BackLeft", "BackRight"],
            Self::Surround5 => &["Left", "Right", "Center", "SurroundLeft", "SurroundRight"],
            Self::Surround51 => &[
                "Left",
                "Right",
                "Center",
                "SurroundLeft",
                "SurroundRight",
                "Sub",
            ],
            Self::Surround71 => &[
                "Left",
                "Right",
                "Center",
                "SurroundLeft",
                "SurroundRight",
                "BackLeft",
                "BackRight",
                "Sub",
            ],
            Self::Surround714 => &[
                "Left",
                "Right",
                "Center",
                "SurroundLeft",
                "SurroundRight",
                "BackLeft",
                "BackRight",
                "Sub",
                "TopLeft",
                "TopRight",
                "TopBackLeft",
                "TopBackRight",
            ],
        }
    }
}

/// An `AudioEmitter` node's data.
#[derive(Debug, Clone, Default)]
pub struct EmitterNode {
    /// Streaming group; listeners must match it exactly.
    pub interaction_group: String,
    /// Distance and angle attenuation configuration.
    pub attenuation: AttenuationCurve,
    /// The emitter's world frame, resolved by the host from its parent or
    /// `PositionInstance`. `None` makes the emitter silent.
    pub world_cframe: Option<CFrame>,
}

impl EmitterNode {
    /// The audibility of this emitter for `listener`, in `0..=1`.
    ///
    /// The product of the emitter distance and angle curves and the listener
    /// distance and angle curves. Returns 0 for mismatched interaction groups
    /// or a missing position.
    #[must_use]
    pub fn audibility_for(&self, listener: &ListenerNode) -> f32 {
        let groups_match = self.interaction_group == listener.interaction_group;
        let (Some(emitter), Some(mic)) = (self.world_cframe, listener.world_cframe) else {
            return 0.0;
        };
        let d = distance(emitter.position(), mic.position());
        let emitter_angle =
            angle_degrees(emitter.look_vector(), mic.position() - emitter.position());
        let listener_angle = angle_degrees(mic.look_vector(), emitter.position() - mic.position());
        combined_audibility(
            self.attenuation.emitter_distance_gain(d),
            self.attenuation.angle_gain(emitter_angle),
            listener.attenuation.listener_distance_gain(d),
            listener.attenuation.angle_gain(listener_angle),
            groups_match,
        )
    }
}

/// An `AudioListener` node's data.
#[derive(Debug, Clone, Default)]
pub struct ListenerNode {
    /// Streaming group; emitters must match it exactly.
    pub interaction_group: String,
    /// Distance and angle attenuation configuration.
    pub attenuation: AttenuationCurve,
    /// The listener's world frame, resolved by the host. `None` makes it
    /// hear nothing.
    pub world_cframe: Option<CFrame>,
}

/// Multiplies the four audibility factors, zeroing the product when the
/// interaction groups differ.
#[must_use]
pub fn combined_audibility(
    emitter_distance: f32,
    emitter_angle: f32,
    listener_distance: f32,
    listener_angle: f32,
    groups_match: bool,
) -> f32 {
    if !groups_match {
        return 0.0;
    }
    (emitter_distance * emitter_angle * listener_distance * listener_angle).clamp(0.0, 1.0)
}

/// An `AudioDeviceOutput` node's data.
#[derive(Debug, Clone, Default)]
pub struct DeviceOutputNode {
    /// The intended listener, or `None` for everyone.
    pub player: Option<u64>,
}

/// An `AudioDeviceInput` node's data.
#[derive(Debug, Clone)]
pub struct DeviceInputNode {
    /// The player whose microphone is captured.
    pub player: Option<u64>,
    /// `Muted` silences the stream.
    pub muted: bool,
    /// The 0..3 volume multiplier.
    volume: f32,
    /// Core-script active flag.
    pub active: bool,
    /// Whether the device and network paths are ready.
    pub is_ready: bool,
}

impl Default for DeviceInputNode {
    fn default() -> Self {
        Self {
            player: None,
            muted: false,
            volume: 1.0,
            active: false,
            is_ready: false,
        }
    }
}

impl DeviceInputNode {
    /// The clamped volume in `0..=3`.
    #[must_use]
    pub const fn volume(&self) -> f32 {
        self.volume
    }

    /// Writes `Volume`; clamps to `0..=3` and rejects NaN.
    pub fn set_volume(&mut self, volume: f32) -> AudioResult<()> {
        self.volume = clamp_checked(volume, 0.0, 3.0)?;
        Ok(())
    }

    /// The gain the node applies to its microphone stream.
    #[must_use]
    pub fn gain(&self) -> f32 {
        if self.muted { 0.0 } else { self.volume }
    }
}

/// An `AudioFader` node's data.
#[derive(Debug, Clone)]
pub struct FaderNode {
    /// The 0..10 volume multiplier.
    volume: f32,
    /// `Bypass` passes the input through unchanged.
    pub bypass: bool,
}

impl Default for FaderNode {
    fn default() -> Self {
        Self {
            volume: 1.0,
            bypass: false,
        }
    }
}

impl FaderNode {
    /// The clamped volume in `0..=10`.
    #[must_use]
    pub const fn volume(&self) -> f32 {
        self.volume
    }

    /// Writes `Volume`; clamps to `0..=10` and rejects NaN.
    pub fn set_volume(&mut self, volume: f32) -> AudioResult<()> {
        self.volume = clamp_checked(volume, 0.0, 10.0)?;
        Ok(())
    }

    /// The gain applied to the stream.
    #[must_use]
    pub fn gain(&self) -> f32 {
        if self.bypass { 1.0 } else { self.volume }
    }
}

/// An `AudioEqualizer` node's data.
#[derive(Debug, Clone, Default)]
pub struct EqualizerNode {
    /// Band gains and crossovers.
    pub params: EqualizerParams,
    /// `Bypass` passes the input through unchanged.
    pub bypass: bool,
}

/// An `AudioCompressor` node's data.
#[derive(Debug, Clone, Default)]
pub struct CompressorNode {
    /// Steady-state compressor parameters.
    pub params: CompressorParams,
    /// `Bypass` passes the input through unchanged.
    pub bypass: bool,
}

/// An `AudioLimiter` node's data.
#[derive(Debug, Clone, Default)]
pub struct LimiterNode {
    /// Limiter parameters.
    pub params: LimiterParams,
    /// `Bypass` passes the input through unchanged.
    pub bypass: bool,
}

/// An `AudioFilter` node's data.
#[derive(Debug, Clone, Default)]
pub struct FilterNode {
    /// The resonant filter parameters.
    pub params: FilterParams,
    /// `Bypass` passes the input through unchanged.
    pub bypass: bool,
}

/// An `AudioGate` node's data, including the stateful hysteresis.
#[derive(Debug, Clone)]
pub struct GateNode {
    /// The gate's hysteresis and ramps.
    pub gate: Gate,
    /// `Bypass` passes the input through unchanged.
    pub bypass: bool,
}

impl Default for GateNode {
    fn default() -> Self {
        Self {
            gate: Gate::new(GateParams::default()),
            bypass: false,
        }
    }
}

/// Per-class node data used by the offline graph mixer.
#[derive(Debug, Clone, Default)]
pub enum NodeData {
    /// A class with no closed-form processing or no data yet.
    #[default]
    None,
    /// An `AudioPlayer`.
    Player(AudioPlayer),
    /// An `AudioEmitter`.
    Emitter(EmitterNode),
    /// An `AudioListener`.
    Listener(ListenerNode),
    /// An `AudioDeviceOutput`.
    DeviceOutput(DeviceOutputNode),
    /// An `AudioDeviceInput`.
    DeviceInput(DeviceInputNode),
    /// An `AudioFader`.
    Fader(FaderNode),
    /// An `AudioEqualizer`.
    Equalizer(EqualizerNode),
    /// An `AudioCompressor`.
    Compressor(CompressorNode),
    /// An `AudioLimiter`.
    Limiter(LimiterNode),
    /// An `AudioGate`.
    Gate(GateNode),
    /// An `AudioFilter`.
    Filter(FilterNode),
    /// An `AudioChannelMixer` with its layout.
    ChannelMixer(ChannelLayout),
    /// An `AudioChannelSplitter` with its layout.
    ChannelSplitter(ChannelLayout),
}

/// One instance in the advanced graph.
#[derive(Debug, Clone)]
pub struct GraphNode {
    /// The instance's implementation id.
    pub id: u64,
    /// The wirable class.
    pub class: WirableClass,
    /// The DOM parent, when it is another modelled node.
    pub parent: Option<u64>,
    /// Whether this node is a root instance in the `DataModel`.
    pub attached: bool,
    /// Class-specific data.
    pub data: NodeData,
}

impl GraphNode {
    /// Builds a node of `class` with every property at its default and no
    /// position.
    #[must_use]
    pub fn new(id: u64, class: WirableClass) -> Self {
        let data = match class {
            // `AudioTextToSpeech` shares the player state machine's surface
            // (`Play`/`Pause`/`TimePosition`/`TimeLength`); only its audio
            // comes from speech generation instead of an asset.
            WirableClass::AudioPlayer | WirableClass::AudioTextToSpeech => {
                NodeData::Player(AudioPlayer::new())
            }
            WirableClass::AudioEmitter => NodeData::Emitter(EmitterNode::default()),
            WirableClass::AudioListener => NodeData::Listener(ListenerNode::default()),
            WirableClass::AudioDeviceOutput => NodeData::DeviceOutput(DeviceOutputNode::default()),
            WirableClass::AudioDeviceInput => NodeData::DeviceInput(DeviceInputNode::default()),
            WirableClass::AudioFader => NodeData::Fader(FaderNode::default()),
            WirableClass::AudioEqualizer => NodeData::Equalizer(EqualizerNode::default()),
            WirableClass::AudioCompressor => NodeData::Compressor(CompressorNode::default()),
            WirableClass::AudioLimiter => NodeData::Limiter(LimiterNode::default()),
            WirableClass::AudioGate => NodeData::Gate(GateNode::default()),
            WirableClass::AudioFilter => NodeData::Filter(FilterNode::default()),
            WirableClass::AudioChannelMixer => NodeData::ChannelMixer(ChannelLayout::default()),
            WirableClass::AudioChannelSplitter => {
                NodeData::ChannelSplitter(ChannelLayout::default())
            }
            _ => NodeData::None,
        };
        Self {
            id,
            class,
            parent: None,
            attached: false,
            data,
        }
    }

    /// The player data, when this is an `AudioPlayer`.
    #[must_use]
    pub fn player(&self) -> Option<&AudioPlayer> {
        match &self.data {
            NodeData::Player(player) => Some(player),
            _ => None,
        }
    }

    /// Mutable player data, when this is an `AudioPlayer`.
    pub fn player_mut(&mut self) -> Option<&mut AudioPlayer> {
        match &mut self.data {
            NodeData::Player(player) => Some(player),
            _ => None,
        }
    }

    /// The emitter data, when this is an `AudioEmitter`.
    #[must_use]
    pub fn emitter(&self) -> Option<&EmitterNode> {
        match &self.data {
            NodeData::Emitter(emitter) => Some(emitter),
            _ => None,
        }
    }

    /// Mutable emitter data.
    pub fn emitter_mut(&mut self) -> Option<&mut EmitterNode> {
        match &mut self.data {
            NodeData::Emitter(emitter) => Some(emitter),
            _ => None,
        }
    }

    /// The listener data, when this is an `AudioListener`.
    #[must_use]
    pub fn listener(&self) -> Option<&ListenerNode> {
        match &self.data {
            NodeData::Listener(listener) => Some(listener),
            _ => None,
        }
    }

    /// Mutable listener data.
    pub fn listener_mut(&mut self) -> Option<&mut ListenerNode> {
        match &mut self.data {
            NodeData::Listener(listener) => Some(listener),
            _ => None,
        }
    }
}

/// One `Wire` instance.
#[derive(Debug, Clone, PartialEq)]
pub struct Wire {
    /// The wire's implementation id, also its creation order.
    pub id: u64,
    /// The producing instance.
    pub source: Option<u64>,
    /// The source pin name.
    pub source_name: String,
    /// The receiving instance.
    pub target: Option<u64>,
    /// The target pin name.
    pub target_name: String,
    /// The DOM parent, when it is a modelled node.
    pub parent: Option<u64>,
    /// Whether the wire itself is a descendant of the `DataModel`.
    pub in_data_model: bool,
}

impl Wire {
    /// Builds a detached wire with the default pin names `Output` and `Input`.
    #[must_use]
    pub fn new(id: u64) -> Self {
        Self {
            id,
            source: None,
            source_name: "Output".into(),
            target: None,
            target_name: "Input".into(),
            parent: None,
            in_data_model: false,
        }
    }

    /// Builds a wire between two instances and pins.
    #[must_use]
    pub fn between(
        id: u64,
        source: u64,
        source_name: impl Into<String>,
        target: u64,
        target_name: impl Into<String>,
    ) -> Self {
        Self {
            id,
            source: Some(source),
            source_name: source_name.into(),
            target: Some(target),
            target_name: target_name.into(),
            parent: None,
            in_data_model: true,
        }
    }
}

/// A `WiringChanged` notification for one endpoint of one wire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WiringChange {
    /// True on connection, false on disconnection.
    pub connected: bool,
    /// The pin name on the endpoint that receives the event.
    pub pin: String,
    /// The wire whose binding changed.
    pub wire: u64,
    /// The endpoint that receives this notification.
    ///
    /// This is the instance the event is dispatched to; [`Self::instance`] is
    /// the instance at the other end of the wire. An endpoint that has been
    /// destroyed or removed receives no notification, so a produced event
    /// always names an existing receiver.
    pub receiver: u64,
    /// The instance at the other end.
    pub instance: u64,
}

/// The resolved endpoint binding of one connected wire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    /// The producing node.
    pub source: u64,
    /// The source pin name.
    pub source_name: String,
    /// The receiving node.
    pub target: u64,
    /// The target pin name.
    pub target_name: String,
}

/// The advanced graph: nodes, wires and derived connectivity.
#[derive(Debug, Clone, Default)]
pub struct Graph {
    nodes: BTreeMap<u64, GraphNode>,
    wires: BTreeMap<u64, Wire>,
    connected: BTreeMap<u64, Binding>,
    changes: Vec<WiringChange>,
}

impl Graph {
    /// Builds an empty graph.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts a node and refreshes connectivity.
    pub fn insert_node(&mut self, node: GraphNode) {
        self.nodes.insert(node.id, node);
        self.refresh();
    }

    /// Returns a node by id.
    #[must_use]
    pub fn node(&self, id: u64) -> Option<&GraphNode> {
        self.nodes.get(&id)
    }

    /// Returns a mutable node by id.
    pub fn node_mut(&mut self, id: u64) -> Option<&mut GraphNode> {
        self.nodes.get_mut(&id)
    }

    /// Every node id in ascending order.
    pub fn node_ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.nodes.keys().copied()
    }

    /// Every node in ascending id order.
    pub fn nodes(&self) -> impl Iterator<Item = &GraphNode> + '_ {
        self.nodes.values()
    }

    /// Inserts a wire and refreshes connectivity.
    pub fn insert_wire(&mut self, wire: Wire) {
        self.wires.insert(wire.id, wire);
        self.refresh();
    }

    /// Returns a wire by id.
    #[must_use]
    pub fn wire(&self, id: u64) -> Option<&Wire> {
        self.wires.get(&id)
    }

    /// Returns a mutable wire by id, without refreshing connectivity.
    ///
    /// Call [`Graph::refresh`] after mutating through this accessor.
    pub fn wire_mut(&mut self, id: u64) -> Option<&mut Wire> {
        self.wires.get_mut(&id)
    }

    /// Every wire id in ascending order.
    pub fn wire_ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.wires.keys().copied()
    }

    /// Removes a wire and refreshes connectivity.
    pub fn remove_wire(&mut self, id: u64) {
        self.wires.remove(&id);
        self.refresh();
    }

    /// Sets a node's parent after rejecting a parent cycle, then refreshes.
    pub fn set_parent(&mut self, id: u64, parent: Option<u64>) -> AudioResult<()> {
        if let Some(parent_id) = parent {
            if parent_id == id || self.is_ancestor(id, parent_id) {
                return Err(AudioError::ParentCycle);
            }
            if !self.nodes.contains_key(&parent_id) {
                return Err(AudioError::ParameterOutOfRange);
            }
        }
        let Some(node) = self.nodes.get_mut(&id) else {
            return Err(AudioError::ParameterOutOfRange);
        };
        node.parent = parent;
        if parent.is_none() {
            node.attached = false;
        }
        self.refresh();
        Ok(())
    }

    /// Whether `candidate` is a descendant of `id`.
    #[must_use]
    pub fn is_ancestor(&self, id: u64, candidate: u64) -> bool {
        let mut cursor = Some(candidate);
        let mut seen = BTreeSet::new();
        while let Some(current) = cursor {
            if current == id {
                return true;
            }
            if !seen.insert(current) {
                return false;
            }
            cursor = self.nodes.get(&current).and_then(|node| node.parent);
        }
        false
    }

    /// Marks a root node as attached to or detached from the `DataModel`.
    pub fn set_attached(&mut self, id: u64, attached: bool) {
        if let Some(node) = self.nodes.get_mut(&id) {
            node.attached = attached;
        }
        self.refresh();
    }

    /// Whether `id` is a descendant of the `DataModel`.
    #[must_use]
    pub fn is_in_model(&self, id: u64) -> bool {
        let mut cursor = Some(id);
        let mut seen = BTreeSet::new();
        while let Some(current) = cursor {
            if !seen.insert(current) {
                return false;
            }
            let Some(node) = self.nodes.get(&current) else {
                return false;
            };
            match node.parent {
                Some(parent) => cursor = Some(parent),
                None => return node.attached,
            }
        }
        false
    }

    /// Sets a wire's endpoints and pin names in one operation.
    pub fn set_wire_endpoints(
        &mut self,
        id: u64,
        source: Option<u64>,
        source_name: &str,
        target: Option<u64>,
        target_name: &str,
    ) {
        if let Some(wire) = self.wires.get_mut(&id) {
            wire.source = source;
            wire.source_name = source_name.into();
            wire.target = target;
            wire.target_name = target_name.into();
        }
        self.refresh();
    }

    /// Sets a wire's parent. A wire parented to `None` is not in the
    /// `DataModel`; otherwise its attachment is inherited from the parent.
    pub fn set_wire_parent(&mut self, id: u64, parent: Option<u64>) {
        let in_model = parent.is_some_and(|parent_id| self.is_in_model(parent_id));
        if let Some(wire) = self.wires.get_mut(&id) {
            wire.parent = parent;
            wire.in_data_model = in_model;
        }
        self.refresh();
    }

    /// Directly sets whether a wire is inside the `DataModel`.
    pub fn set_wire_in_data_model(&mut self, id: u64, in_data_model: bool) {
        if let Some(wire) = self.wires.get_mut(&id) {
            wire.in_data_model = in_data_model;
        }
        self.refresh();
    }

    /// `Wire.RenameToDefault()`: resets both pin names, keeping the endpoints.
    pub fn rename_wire_to_default(&mut self, id: u64) {
        if let Some(wire) = self.wires.get_mut(&id) {
            wire.source_name = "Output".into();
            wire.target_name = "Input".into();
        }
        self.refresh();
    }

    /// Destroys a node and its descendants, plus every wire parented inside
    /// the destroyed subtree. Wires elsewhere that named the node become
    /// disconnected.
    pub fn destroy_node(&mut self, id: u64) {
        let mut doomed = BTreeSet::new();
        let mut stack = vec![id];
        while let Some(current) = stack.pop() {
            if doomed.insert(current) {
                for node in self.nodes.values() {
                    if node.parent == Some(current) {
                        stack.push(node.id);
                    }
                }
            }
        }
        self.wires
            .retain(|_, wire| !wire.parent.is_some_and(|parent| doomed.contains(&parent)));
        for doomed_id in doomed {
            self.nodes.remove(&doomed_id);
        }
        self.refresh();
    }

    /// Recomputes connectivity and queues the resulting `WiringChanged`
    /// notifications, then returns them.
    ///
    /// Connectivity is a pure function of the wire properties and node tree:
    /// wires are considered in ascending id (creation) order, so a cycle is
    /// broken deterministically in favour of the earlier wire.
    pub fn refresh(&mut self) -> &[WiringChange] {
        let bindings = self.compute_connected();
        let old = std::mem::take(&mut self.connected);
        let mut changes = Vec::new();
        let ids: BTreeSet<u64> = old.keys().chain(bindings.keys()).copied().collect();
        for id in ids {
            let previous = old.get(&id);
            let next = bindings.get(&id);
            if previous == next {
                continue;
            }
            if let Some(previous) = previous {
                self.push_binding_changes(&mut changes, false, id, previous);
            }
            if let Some(next) = next {
                self.push_binding_changes(&mut changes, true, id, next);
            }
        }
        self.connected = bindings;
        self.changes.extend(changes);
        &self.changes
    }

    /// Removes and returns every queued `WiringChanged` notification.
    pub fn take_wiring_changes(&mut self) -> Vec<WiringChange> {
        std::mem::take(&mut self.changes)
    }

    /// The queued `WiringChanged` notifications.
    #[must_use]
    pub fn wiring_changes(&self) -> &[WiringChange] {
        &self.changes
    }

    /// The derived connected bindings, without recomputing invalid edges.
    #[must_use]
    pub fn connected_bindings(&self) -> &BTreeMap<u64, Binding> {
        &self.connected
    }

    /// Whether a wire is currently connected.
    #[must_use]
    pub fn wire_connected(&self, id: u64) -> bool {
        self.connected.contains_key(&id)
    }

    /// The connected wire ids in ascending order.
    #[must_use]
    pub fn connected_wires(&self) -> Vec<u64> {
        self.connected.keys().copied().collect()
    }

    /// Computes the connected wire set from scratch.
    fn compute_connected(&self) -> BTreeMap<u64, Binding> {
        let mut edges: Vec<(u64, u64)> = Vec::new();
        let mut connected = BTreeMap::new();
        for (&id, wire) in &self.wires {
            if !self.wire_basics_hold(wire) {
                continue;
            }
            let (Some(source), Some(target)) = (wire.source, wire.target) else {
                continue;
            };
            if source == target || reaches(&edges, target, source) {
                continue;
            }
            edges.push((source, target));
            connected.insert(
                id,
                Binding {
                    source,
                    source_name: wire.source_name.clone(),
                    target,
                    target_name: wire.target_name.clone(),
                },
            );
        }
        connected
    }

    /// The rules that do not depend on other wires.
    fn wire_basics_hold(&self, wire: &Wire) -> bool {
        let (Some(source_id), Some(target_id)) = (wire.source, wire.target) else {
            return false;
        };
        if !wire.in_data_model {
            return false;
        }
        let (Some(source), Some(target)) = (self.nodes.get(&source_id), self.nodes.get(&target_id))
        else {
            return false;
        };
        if !self.is_in_model(source_id) || !self.is_in_model(target_id) {
            return false;
        }
        source.class.has_output_pin(&wire.source_name)
            && target.class.has_input_pin(&wire.target_name)
    }

    /// The connected wires that use `pin` on `node`, in ascending wire order.
    ///
    /// An unknown pin name, a pin of the wrong direction or a missing node
    /// returns an empty list.
    #[must_use]
    pub fn connected_wires_for_pin(&self, node: u64, pin: &str) -> Vec<u64> {
        let Some(node_data) = self.nodes.get(&node) else {
            return Vec::new();
        };
        let is_output = node_data.class.has_output_pin(pin);
        let is_input = node_data.class.has_input_pin(pin);
        if !is_output && !is_input {
            return Vec::new();
        }
        self.connected
            .iter()
            .filter(|(_, binding)| {
                (is_output && binding.source == node && binding.source_name == pin)
                    || (is_input && binding.target == node && binding.target_name == pin)
            })
            .map(|(&wire_id, _)| wire_id)
            .collect()
    }

    /// The input pins of `node` in `GetInputPins` order.
    #[must_use]
    pub fn input_pins(&self, node: u64) -> &'static [&'static str] {
        self.nodes
            .get(&node)
            .map_or(&NO_PINS, |node| node.class.input_pins())
    }

    /// The output pins of `node` in `GetOutputPins` order.
    #[must_use]
    pub fn output_pins(&self, node: u64) -> &'static [&'static str] {
        self.nodes
            .get(&node)
            .map_or(&NO_PINS, |node| node.class.output_pins())
    }

    /// The connected source nodes feeding one input pin of `node`, with the
    /// wire ids, in ascending order.
    #[must_use]
    pub fn input_sources(&self, node: u64, pin: &str) -> Vec<(u64, u64)> {
        self.connected
            .iter()
            .filter(|(_, binding)| binding.target == node && binding.target_name == pin)
            .map(|(&wire_id, binding)| (wire_id, binding.source))
            .collect()
    }

    /// The connected target nodes fed by one output pin of `node`, with the
    /// wire ids, in ascending order.
    #[must_use]
    pub fn output_targets(&self, node: u64, pin: &str) -> Vec<(u64, u64)> {
        self.connected
            .iter()
            .filter(|(_, binding)| binding.source == node && binding.source_name == pin)
            .map(|(&wire_id, binding)| (wire_id, binding.target))
            .collect()
    }

    /// The audibility of `emitter` for `listener`.
    #[must_use]
    pub fn audibility(&self, emitter: u64, listener: u64) -> f32 {
        let (Some(emitter), Some(listener)) = (
            self.nodes.get(&emitter).and_then(GraphNode::emitter),
            self.nodes.get(&listener).and_then(GraphNode::listener),
        ) else {
            return 0.0;
        };
        emitter.audibility_for(listener)
    }
}

impl Graph {
    /// Queues the `WiringChanged` notifications for one binding change,
    /// skipping an endpoint that no longer exists.
    fn push_binding_changes(
        &self,
        changes: &mut Vec<WiringChange>,
        connected: bool,
        id: u64,
        binding: &Binding,
    ) {
        if self.nodes.contains_key(&binding.source) {
            changes.push(WiringChange {
                connected,
                pin: binding.source_name.clone(),
                wire: id,
                receiver: binding.source,
                instance: binding.target,
            });
        }
        if self.nodes.contains_key(&binding.target) {
            changes.push(WiringChange {
                connected,
                pin: binding.target_name.clone(),
                wire: id,
                receiver: binding.target,
                instance: binding.source,
            });
        }
    }
}

fn reaches(edges: &[(u64, u64)], from: u64, to: u64) -> bool {
    if from == to {
        return true;
    }
    let mut seen = BTreeSet::new();
    let mut stack = vec![from];
    while let Some(current) = stack.pop() {
        if !seen.insert(current) {
            continue;
        }
        for &(source, target) in edges {
            if source == current {
                if target == to {
                    return true;
                }
                stack.push(target);
            }
        }
    }
    false
}

/// Setters for the advanced effect nodes, kept together so the graph module
/// does not grow a method per property.
impl Graph {
    /// Sets `AudioFader.Volume`, clamped to `0..=10`.
    pub fn set_fader_volume(&mut self, node: u64, volume: f32) -> AudioResult<()> {
        match self.nodes.get_mut(&node).map(|node| &mut node.data) {
            Some(NodeData::Fader(fader)) => fader.set_volume(volume),
            _ => Err(AudioError::ParameterOutOfRange),
        }
    }

    /// Sets `AudioDeviceInput.Volume`, clamped to `0..=3`.
    pub fn set_device_input_volume(&mut self, node: u64, volume: f32) -> AudioResult<()> {
        match self.nodes.get_mut(&node).map(|node| &mut node.data) {
            Some(NodeData::DeviceInput(input)) => input.set_volume(volume),
            _ => Err(AudioError::ParameterOutOfRange),
        }
    }

    /// Sets the distance-attenuation mode of an emitter.
    pub fn set_emitter_mode(
        &mut self,
        node: u64,
        mode: DistanceAttenuationMode,
    ) -> AudioResult<()> {
        match self.nodes.get_mut(&node).map(|node| &mut node.data) {
            Some(NodeData::Emitter(emitter)) => {
                emitter.attenuation.set_mode(mode);
                Ok(())
            }
            _ => Err(AudioError::ParameterOutOfRange),
        }
    }

    /// Sets an emitter's world frame.
    pub fn set_emitter_position(&mut self, node: u64, frame: Option<CFrame>) -> AudioResult<()> {
        match self.nodes.get_mut(&node).map(|node| &mut node.data) {
            Some(NodeData::Emitter(emitter)) => {
                emitter.world_cframe = frame;
                Ok(())
            }
            _ => Err(AudioError::ParameterOutOfRange),
        }
    }

    /// Sets a listener's world frame.
    pub fn set_listener_position(&mut self, node: u64, frame: Option<CFrame>) -> AudioResult<()> {
        match self.nodes.get_mut(&node).map(|node| &mut node.data) {
            Some(NodeData::Listener(listener)) => {
                listener.world_cframe = frame;
                Ok(())
            }
            _ => Err(AudioError::ParameterOutOfRange),
        }
    }
}

/// A helper for constructing a frame at a world position with identity
/// rotation.
#[must_use]
pub fn frame_at(position: Vector3) -> CFrame {
    CFrame::from_position(position)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(actual: f32, expected: f32) {
        assert!((actual - expected).abs() < 1e-6, "{actual} != {expected}");
    }

    fn graph_with(nodes: &[(u64, WirableClass)]) -> Graph {
        let mut graph = Graph::new();
        for &(id, class) in nodes {
            graph.insert_node(GraphNode::new(id, class));
            graph.set_attached(id, true);
        }
        graph
    }

    fn wire(graph: &mut Graph, id: u64, source: u64, target: u64) {
        let mut wire = Wire::between(id, source, "Output", target, "Input");
        wire.in_data_model = true;
        graph.insert_wire(wire);
    }

    #[test]
    fn t11_wire_connectivity_table() {
        let mut graph = graph_with(&[
            (1, WirableClass::AudioPlayer),
            (2, WirableClass::AudioDeviceOutput),
            (3, WirableClass::AudioEmitter),
            (4, WirableClass::AudioListener),
            (5, WirableClass::AudioFader),
            (6, WirableClass::AudioCompressor),
        ]);
        wire(&mut graph, 10, 1, 2);
        wire(&mut graph, 11, 1, 3);
        wire(&mut graph, 12, 4, 2);
        assert!(graph.wire_connected(10));
        assert!(graph.wire_connected(11));
        assert!(graph.wire_connected(12));

        // A sidechain pin does not exist on a device output.
        graph.insert_wire(Wire::between(13, 1, "Output", 2, "Sidechain"));
        assert!(!graph.wire_connected(13));
        // Players have no input pin.
        graph.insert_wire(Wire::between(14, 1, "Output", 1, "Input"));
        assert!(!graph.wire_connected(14));
        // Pin names are case-sensitive.
        graph.insert_wire(Wire::between(15, 1, "output", 2, "Input"));
        assert!(!graph.wire_connected(15));
        // Missing endpoints.
        let mut missing_source = Wire::new(16);
        missing_source.target = Some(2);
        missing_source.in_data_model = true;
        graph.insert_wire(missing_source);
        assert!(!graph.wire_connected(16));
        let mut missing_target = Wire::new(17);
        missing_target.source = Some(1);
        missing_target.in_data_model = true;
        graph.insert_wire(missing_target);
        assert!(!graph.wire_connected(17));

        // Fader A -> B is allowed; B -> A would be a cycle.
        wire(&mut graph, 18, 5, 5);
        assert!(!graph.wire_connected(18), "self wire is a cycle");
        let mut fader_b = GraphNode::new(7, WirableClass::AudioFader);
        fader_b.attached = true;
        graph.insert_node(fader_b);
        wire(&mut graph, 19, 5, 7);
        wire(&mut graph, 20, 7, 5);
        assert!(graph.wire_connected(19));
        assert!(!graph.wire_connected(20));

        // A compressor sidechain is a valid input pin.
        let mut compressor_b = GraphNode::new(8, WirableClass::AudioCompressor);
        compressor_b.attached = true;
        graph.insert_node(compressor_b);
        graph.insert_wire(Wire::between(21, 6, "Output", 8, "Sidechain"));
        assert!(graph.wire_connected(21));
    }

    #[test]
    fn t11_detached_wire_and_endpoints() {
        let mut graph = graph_with(&[
            (1, WirableClass::AudioPlayer),
            (2, WirableClass::AudioDeviceOutput),
        ]);
        graph.insert_wire(Wire::between(10, 1, "Output", 2, "Input"));
        assert!(graph.wire_connected(10));
        assert!(
            graph
                .take_wiring_changes()
                .iter()
                .any(|change| change.connected)
        );

        // Unparenting the wire disconnects it.
        graph.set_wire_parent(10, None);
        assert!(!graph.wire_connected(10));
        let changes = graph.take_wiring_changes();
        assert_eq!(changes.len(), 2);
        assert!(!changes[0].connected);
        assert_eq!(changes[0].receiver, 1);
        assert_eq!(changes[0].instance, 2);
        assert_eq!(changes[1].receiver, 2);
        assert_eq!(changes[1].instance, 1);

        // Reattach, then unparent the target endpoint.
        graph.set_wire_in_data_model(10, true);
        assert!(graph.wire_connected(10));
        let _ = graph.take_wiring_changes();
        let _ = graph.set_parent(2, None);
        assert!(!graph.wire_connected(10));
        let changes = graph.take_wiring_changes();
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0].receiver, 1);
        assert_eq!(changes[0].instance, 2);
        assert_eq!(changes[1].receiver, 2);
        assert_eq!(changes[1].instance, 1);

        // Destroying the surviving endpoint also disconnects.
        graph.set_attached(2, true);
        graph.set_wire_in_data_model(10, true);
        assert!(graph.wire_connected(10));
        let _ = graph.take_wiring_changes();
        graph.destroy_node(1);
        assert!(!graph.wire_connected(10));
        let changes = graph.take_wiring_changes();
        assert_eq!(changes.len(), 1, "only the surviving endpoint is notified");
        assert_eq!(changes[0].receiver, 2, "the surviving device receives it");
        assert_eq!(changes[0].instance, 1);
        assert!(!changes[0].connected);
    }

    #[test]
    fn t11_retarget_attributes_old_and_new_receivers() {
        let mut graph = graph_with(&[
            (1, WirableClass::AudioPlayer),
            (2, WirableClass::AudioDeviceOutput),
            (3, WirableClass::AudioDeviceOutput),
        ]);
        wire(&mut graph, 10, 1, 2);
        let _ = graph.take_wiring_changes();
        graph.set_wire_endpoints(10, Some(1), "Output", Some(3), "Input");
        let changes = graph.take_wiring_changes();
        assert_eq!(changes.len(), 4);
        assert!(!changes[0].connected && changes[0].receiver == 1);
        assert!(!changes[1].connected && changes[1].receiver == 2);
        assert!(changes[2].connected && changes[2].receiver == 1);
        assert!(changes[3].connected && changes[3].receiver == 3);
        assert_eq!(changes[0].instance, 2);
        assert_eq!(changes[1].instance, 1);
        assert_eq!(changes[2].instance, 3);
        assert_eq!(changes[3].instance, 1);
    }

    #[test]
    fn t11_connected_wires_for_pin_and_pin_lists() {
        let mut graph = graph_with(&[
            (1, WirableClass::AudioPlayer),
            (2, WirableClass::AudioDeviceOutput),
            (3, WirableClass::AudioEmitter),
            (4, WirableClass::AudioChannelSplitter),
            (5, WirableClass::AudioChannelMixer),
            (6, WirableClass::AudioCompressor),
        ]);
        wire(&mut graph, 10, 1, 2);
        wire(&mut graph, 11, 1, 3);
        assert_eq!(graph.connected_wires_for_pin(1, "Output"), [10, 11]);
        assert_eq!(graph.connected_wires_for_pin(2, "Input"), [10]);
        assert!(graph.connected_wires_for_pin(1, "Nope").is_empty());
        assert_eq!(graph.input_pins(5), MIXER_INPUTS);
        assert_eq!(graph.output_pins(4), SPLITTER_OUTPUTS);
        assert_eq!(graph.input_pins(6), ["Input", "Sidechain"]);
        assert!(graph.output_pins(3).is_empty());
        assert_eq!(ChannelLayout::Surround51.mixer_pins().len(), 6);
        assert_eq!(ChannelLayout::Surround714.splitter_pins().len(), 12);
    }

    #[test]
    fn t11_rename_to_default() {
        let mut graph = graph_with(&[
            (1, WirableClass::AudioPlayer),
            (2, WirableClass::AudioDeviceOutput),
        ]);
        let mut wire = Wire::between(10, 1, "output", 2, "Input");
        wire.source_name = "output".into();
        graph.insert_wire(wire);
        assert!(!graph.wire_connected(10));
        graph.rename_wire_to_default(10);
        assert!(graph.wire_connected(10));
        assert_eq!(graph.wire(10).unwrap().source, Some(1));
        assert_eq!(graph.wire(10).unwrap().target, Some(2));
    }

    #[test]
    fn t7_t9_audibility() {
        let mut emitter = EmitterNode::default();
        let mut listener = ListenerNode::default();
        emitter.world_cframe = Some(frame_at(Vector3::ZERO));
        listener.world_cframe = Some(frame_at(Vector3::new(0.0, 0.0, -5.0)));
        // Default curves: 4/5 = 0.8, no angle attenuation.
        approx(emitter.audibility_for(&listener), 0.8);

        listener
            .attenuation
            .set_distance_curve(Some(&[(0.0, 1.0), (20.0, 0.5)]))
            .unwrap();
        listener.world_cframe = Some(frame_at(Vector3::new(0.0, 0.0, -10.0)));
        // Emitter default at 10 studs is 0.4; listener curve at 10 is 0.75.
        approx(emitter.audibility_for(&listener), 0.3);

        // Interaction groups must match exactly.
        listener.interaction_group = "other".into();
        approx(emitter.audibility_for(&listener), 0.0);
        listener.interaction_group.clear();
        // Missing positions make the pair inaudible.
        listener.world_cframe = None;
        approx(emitter.audibility_for(&listener), 0.0);
    }

    #[test]
    fn t9_combined_audibility() {
        approx(combined_audibility(0.8, 0.75, 0.9, 0.5, true), 0.27);
        approx(combined_audibility(0.8, 0.75, 0.9, 0.5, false), 0.0);
    }

    #[test]
    fn t13_fader_gain() {
        let fader = FaderNode {
            volume: 0.25,
            bypass: false,
        };
        approx(fader.gain(), 0.25);
        let bypassed = FaderNode {
            volume: 0.25,
            bypass: true,
        };
        approx(bypassed.gain(), 1.0);
    }

    #[test]
    fn t14_device_input_and_fader_volume() {
        let mut graph = graph_with(&[
            (1, WirableClass::AudioDeviceInput),
            (2, WirableClass::AudioFader),
        ]);
        graph.set_device_input_volume(1, 5.0).unwrap();
        let input = match &graph.node(1).unwrap().data {
            NodeData::DeviceInput(input) => input,
            _ => panic!("wrong data"),
        };
        approx(input.volume(), 3.0);

        graph.set_fader_volume(2, 12.0).unwrap();
        let fader = match &graph.node(2).unwrap().data {
            NodeData::Fader(fader) => fader,
            _ => panic!("wrong data"),
        };
        approx(fader.volume(), 10.0);
    }
}
