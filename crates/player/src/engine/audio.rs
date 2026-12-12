//! Wiring `rbx-audio` to the instance tree and the script host.
//!
//! [`AudioHost`] implements [`rbx_script::AudioService`]. It mirrors the
//! instance types of `docs/spec/audio.md` into `rbx-audio`'s plain state:
//!
//! - every `Sound`, `SoundGroup`, legacy effect and the whole advanced graph
//!   (`AudioPlayer`, `AudioEmitter`, `AudioListener`, `Wire`, effects, devices
//!   and channel nodes) is discovered from the tree each frame;
//! - emitter and listener world frames come from the parent `Attachment`,
//!   `BasePart` or `Camera`, or from `PositionInstance`;
//! - the legacy listener follows `SoundService.ListenerType`, including
//!   `Workspace.CurrentCamera` and the object-based modes;
//! - playback advances once per scheduler frame, and `Ended`/`DidLoop`/
//!   `Looped` are evaluated at that boundary, never on a property read.
//!
//! Asset loading is delegated to a [`SoundAssetResolver`]. Decoding is out of
//! scope, so the resolver returns already decoded interleaved PCM; tests use
//! synthetic buffers and require no device, network or files.
//!
//! [`AudioHost::render_mix`] is the device-output hook: it renders the current
//! mixer state to interleaved `f32` PCM without changing script-observable
//! playback, so a later audio-device host can pull buffers from it.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt;
use std::rc::Rc;

use rbx_audio::graph::{CompressorNode, FilterNode, LimiterNode};
use rbx_audio::{
    AudioPlayer as EnginePlayer, AudioWindowSize, ChannelLayout, CompressorParams,
    DistanceAttenuationMode, EqualizerParams, FilterKind, FilterParams, Gate, GateParams, Graph,
    GraphNode, GraphTap, LegacyEffect, LegacyEffectClass, LegacyEffectKind, LegacyVoice,
    LegacyVoiceOptions, LimiterParams, NodeData, PlayerEvent as EnginePlayerEvent, SampleBuffer,
    SampleSource, Sound as EngineSound, SoundEvent as EngineSoundEvent, SoundGroup, SoundGroups,
    SpectrumAnalyzer, StreamRing, WirableClass, Wire,
};
use rbx_dom::{Dom, Instance};
use rbx_math::{CFrame, NumberRange, Vector3};
use rbx_script::{
    AudioArgument, AudioEnumValue, AudioEvent, AudioResultValue, AudioService, AudioServiceError,
    AudioValue, PlayerEvent as HostPlayerEvent, ScriptMetadata, SoundAsset, SoundAssetResolver,
    SoundEvent as HostSoundEvent, WiringEvent,
};
use rbx_variant::{EnumValue, Ref, Variant};

/// The mixer's output sample rate.
pub const SAMPLE_RATE: u32 = 48_000;
/// The mixer's interleaved channel count.
pub const CHANNELS: usize = 1;
/// The stereo mixer's interleaved channel count.
pub const STEREO_CHANNELS: usize = 2;

/// A mirrored legacy `Sound` and its per-frame spatial state.
struct SoundState {
    sound: EngineSound,
    /// The nearest `SoundGroup`, as a tree reference.
    group: Option<Ref>,
    /// Effects parented directly to the sound, in child order.
    effects: Vec<LegacyEffect>,
    /// The rolloff gain computed from the current emitter and listener.
    rolloff_gain: f32,
    /// The constant-power left gain for this sound's stereo image.
    left_gain: f32,
    /// The constant-power right gain for this sound's stereo image.
    right_gain: f32,
    /// The Doppler pitch multiplier for the current emitter and listener
    /// velocities.
    doppler: f32,
    /// The emitter position on the previous mixer step, for Doppler.
    emitter_previous: Option<Vector3>,
    /// The emitter's estimated world velocity in studs per second.
    emitter_velocity: Vector3,
    /// Whether the direct parent makes the sound positional.
    positional: bool,
    /// The last seen `SoundId` value, to detect asset writes.
    last_sound_id: String,
    /// The last seen `AudioContent` URI, to detect the alias view.
    last_audio_content: String,
    /// The asset whose load was last attempted.
    attempted: String,
}

impl SoundState {
    fn new(id: u64) -> Self {
        Self {
            sound: EngineSound::new(id),
            group: None,
            effects: Vec::new(),
            rolloff_gain: 1.0,
            left_gain: 1.0,
            right_gain: 1.0,
            doppler: 1.0,
            emitter_previous: None,
            emitter_velocity: Vector3::ZERO,
            positional: false,
            last_sound_id: String::new(),
            last_audio_content: String::new(),
            attempted: String::new(),
        }
    }
}

/// One ephemeral `PlayLocalSound` copy.
struct LocalSound {
    sound: EngineSound,
    source: Option<Rc<SampleBuffer>>,
    group: Option<Ref>,
    effects: Vec<LegacyEffect>,
    rolloff_gain: f32,
    doppler: f32,
}

/// Reports audio that has already decoded, without starting a request.
///
/// Detached `Sound` and `AudioPlayer` instances named by `PreloadAsync` use
/// this to observe an already-`Success` key. The ordinary
/// [`SoundAssetResolver`] requests a missing key, which an unparented instance
/// must not do on its own.
pub trait SoundAssetProbe {
    /// The decoded samples when `asset` has already loaded.
    fn loaded(&self, asset: &str) -> Option<SoundAsset>;
}

/// The player asset whose load was last attempted, keyed by instance.
type PlayerAttempts = BTreeMap<Ref, String>;

/// The integration owner of every audio instance in one `DataModel`.
pub struct AudioHost {
    dom: Rc<Dom>,
    metadata: Rc<dyn ScriptMetadata>,
    resolver: Option<Rc<dyn SoundAssetResolver>>,
    probe: Option<Rc<dyn SoundAssetProbe>>,
    sounds: BTreeMap<Ref, SoundState>,
    local_sounds: Vec<LocalSound>,
    assets: BTreeMap<Ref, Rc<SampleBuffer>>,
    groups: SoundGroups,
    graph: Graph,
    player_attempts: PlayerAttempts,
    auto_played: HashSet<Ref>,
    /// Detached `Sound`/`AudioPlayer` instances whose asset property was
    /// written. They stay outside [`Self::sync`]'s descendant walk, but
    /// `PreloadAsync` can still load them; the state is retained while they
    /// remain detached.
    detached_audio: BTreeSet<Ref>,
    local_serial: u64,
    mixer_time: f64,
    /// The user's `UserGameSettings.MasterVolume`, applied to the final mix.
    master_volume: f32,
    /// The legacy listener position on the previous mixer step.
    listener_previous: Option<Vector3>,
    /// The listener's estimated world velocity in studs per second.
    listener_velocity: Vector3,
    events: Vec<AudioEvent>,
    /// Tree revision the mirror was last reconciled with.
    synced_revision: Option<u64>,
    /// Whether this host runs a server context, where metering is zero.
    server: bool,
    /// One buffer per `AudioStreamReader` and `AudioStreamWriter`.
    streams: BTreeMap<Ref, StreamInstance>,
    /// One rolling spectrum and meter per `AudioAnalyzer`.
    analyzers: BTreeMap<Ref, AnalyzerState>,
    /// One recording per `AudioRecorder`.
    recorders: BTreeMap<Ref, RecorderState>,
    /// The user ids allowed or denied by each `AudioDeviceInput`.
    access_lists: BTreeMap<Ref, Vec<i64>>,
}

/// One script stream node's buffer and decoded configuration.
struct StreamInstance {
    ring: StreamRing,
    layout: ChannelLayout,
    window: AudioWindowSize,
}

/// One `AudioAnalyzer`'s window and metering state.
struct AnalyzerState {
    spectrum: SpectrumAnalyzer,
    window: AudioWindowSize,
    enabled: bool,
}

/// One `AudioRecorder`'s in-progress recording.
struct RecorderState {
    layout: ChannelLayout,
    /// Interleaved samples recorded so far.
    samples: Vec<f32>,
    recording: bool,
}

/// The documented `AudioRecorder` recording limit in seconds.
const RECORDER_LIMIT_SECONDS: f64 = 60.0;

/// The content prefix of a recorder's in-session recording.
const RECORDER_CONTENT_PREFIX: &str = "rbxtemp://recorder/";

/// One block of samples the frame tap produced for a script stream object.
enum TapUpdate {
    Analyzer(Ref, Vec<f32>),
    Reader(Ref, Vec<f32>),
    Recorder(Ref, Vec<f32>),
}

impl fmt::Debug for AudioHost {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AudioHost")
            .field("mixer_time", &self.mixer_time)
            .field("sounds", &self.sounds.len())
            .field("local_sounds", &self.local_sounds.len())
            .field("graph_nodes", &self.graph.node_ids().count())
            .field("graph_wires", &self.graph.wire_ids().count())
            .field("streams", &self.streams.len())
            .field("analyzers", &self.analyzers.len())
            .field("recorders", &self.recorders.len())
            .finish_non_exhaustive()
    }
}

impl AudioHost {
    /// Builds an audio host over `dom`.
    ///
    /// Without a [`SoundAssetResolver`] assets stay unloaded; every other
    /// behaviour (state machines, positions, wiring) still works.
    pub fn new(dom: Rc<Dom>, metadata: Rc<dyn ScriptMetadata>) -> Self {
        Self {
            dom,
            metadata,
            resolver: None,
            probe: None,
            sounds: BTreeMap::new(),
            local_sounds: Vec::new(),
            assets: BTreeMap::new(),
            groups: SoundGroups::new(),
            graph: Graph::new(),
            player_attempts: BTreeMap::new(),
            auto_played: HashSet::new(),
            detached_audio: BTreeSet::new(),
            local_serial: 1,
            mixer_time: 0.0,
            master_volume: 1.0,
            listener_previous: None,
            listener_velocity: Vector3::ZERO,
            events: Vec::new(),
            synced_revision: None,
            server: false,
            streams: BTreeMap::new(),
            analyzers: BTreeMap::new(),
            recorders: BTreeMap::new(),
            access_lists: BTreeMap::new(),
        }
    }

    /// Marks this host as running a server context.
    ///
    /// Server contexts still model the graph, but `AudioAnalyzer` metering is
    /// zero and spectrum reads are empty, as `docs/spec/audio.md` §8.10
    /// records.
    pub fn set_server(&mut self, server: bool) {
        self.server = server;
    }

    /// Installs or replaces the content provider used for new asset
    /// references.
    pub fn set_resolver(&mut self, resolver: Rc<dyn SoundAssetResolver>) {
        self.resolver = Some(resolver);
    }

    /// Installs the status-only probe used for detached preload consumers.
    pub fn set_probe(&mut self, probe: Rc<dyn SoundAssetProbe>) {
        self.probe = Some(probe);
    }

    /// Removes the content provider.
    pub fn clear_resolver(&mut self) {
        self.resolver = None;
        self.probe = None;
    }

    /// Applies the user's master volume to the final device mix.
    ///
    /// The value is clamped to `0..=1`; `0` silences the output without
    /// changing any `Sound.Volume`, so script-visible playback state is
    /// unchanged.
    pub fn set_master_volume(&mut self, volume: f32) {
        self.master_volume = if volume.is_finite() {
            volume.clamp(0.0, 1.0)
        } else {
            1.0
        };
    }

    /// The master volume currently applied to the final mix.
    pub fn master_volume(&self) -> f32 {
        self.master_volume
    }

    /// Retries sounds and players whose key just became `Success`.
    ///
    /// The content phase runs before the scheduler frame, so a sound that was
    /// loading in the previous frame resolves and fires `Loaded` in this one.
    pub fn on_assets_ready(&mut self, keys: &[String]) {
        let mut retry_sounds = Vec::new();
        for (referent, state) in &self.sounds {
            let asset = state.sound.sound_id();
            if asset_matches(keys, asset) && state.attempted == asset && !state.sound.is_loaded() {
                retry_sounds.push(*referent);
            }
        }
        for referent in retry_sounds {
            let asset = self.sounds[&referent].sound.sound_id().to_owned();
            self.try_load_sound(referent, &asset);
        }
        let retry_players: Vec<(Ref, String)> = self
            .player_attempts
            .iter()
            .filter(|(referent, asset)| {
                asset_matches(keys, asset)
                    && self
                        .graph
                        .node(referent.get())
                        .and_then(GraphNode::player)
                        .is_none_or(|player| !player.is_ready())
            })
            .map(|(referent, asset)| (*referent, asset.clone()))
            .collect();
        for (referent, asset) in retry_players {
            self.try_load_player(referent, referent.get(), &asset);
        }
    }

    /// Loads detached `Sound` and `AudioPlayer` consumers once their key is
    /// already decoded.
    ///
    /// [`Self::sync`] walks only `DataModel` descendants, but `PreloadAsync`
    /// may name an unparented instance. The asset-property write hook records
    /// it; this sweep applies the decoded samples without ever starting a
    /// request, so the instance loads only because a consumer asked for it.
    fn sync_detached_preloads(&mut self) {
        if self.detached_audio.is_empty() {
            return;
        }
        let Some(probe) = self.probe.clone() else {
            return;
        };
        let referents: Vec<Ref> = self.detached_audio.iter().copied().collect();
        for referent in referents {
            let Some(instance) = self.dom.instance(referent) else {
                self.detached_audio.remove(&referent);
                continue;
            };
            match instance.class_name() {
                "Sound" => self.sync_detached_sound(&instance, probe.as_ref()),
                "AudioPlayer" | "AudioTextToSpeech" => {
                    self.sync_detached_player(&instance, probe.as_ref());
                }
                _ => {
                    self.detached_audio.remove(&referent);
                }
            }
        }
    }

    fn sync_detached_sound(&mut self, instance: &Instance, probe: &dyn SoundAssetProbe) {
        let referent = instance.referent();
        self.sync_sound_with(instance, false);
        let Some(state) = self.sounds.get(&referent) else {
            return;
        };
        if state.sound.is_loaded() && self.assets.contains_key(&referent) {
            return;
        }
        let asset = state.sound.sound_id().to_owned();
        if asset.is_empty() {
            return;
        }
        if let Some(buffer) = probe.loaded(&asset).and_then(sound_buffer) {
            self.apply_sound_buffer(referent, buffer);
        }
    }

    fn sync_detached_player(&mut self, instance: &Instance, probe: &dyn SoundAssetProbe) {
        let referent = instance.referent();
        let Some(id) = self.ensure_node(instance) else {
            return;
        };
        self.sync_player_with(instance, id, false);
        let ready = self
            .graph
            .node(id)
            .and_then(GraphNode::player)
            .is_some_and(EnginePlayer::is_ready);
        if ready && self.assets.contains_key(&referent) {
            return;
        }
        let asset = self.player_asset(instance);
        if asset.is_empty() {
            return;
        }
        if let Some(buffer) = probe.loaded(&asset).and_then(sound_buffer) {
            let duration = buffer.duration();
            self.assets.insert(referent, Rc::new(buffer));
            if let Some(player) = self.graph.node_mut(id).and_then(GraphNode::player_mut) {
                player.on_loaded(duration);
            }
        }
    }

    fn apply_sound_buffer(&mut self, referent: Ref, buffer: SampleBuffer) {
        let duration = buffer.duration();
        self.assets.insert(referent, Rc::new(buffer));
        if let Some(state) = self.sounds.get_mut(&referent) {
            state.sound.on_loaded(duration);
        }
    }

    /// The mixer clock: seconds of processed output since the host was built.
    #[must_use]
    pub const fn mixer_time(&self) -> f64 {
        self.mixer_time
    }

    /// Renders `frames` interleaved output frames from the current state.
    ///
    /// Rendering is a pure read of the playback state: it does not advance
    /// playheads or produce events. The scheduler's audio row is what moves
    /// the mixer clock, so tests can drive frames and then inspect the mix.
    /// The result is clamped to `[-1, 1]` per sample, the same device rule as
    /// `docs/spec/audio.md` section 8.12.
    pub fn render_mix(&mut self, frames: usize) -> Vec<f32> {
        let mut output = vec![0.0_f32; frames * CHANNELS];
        if frames == 0 {
            return output;
        }
        for (referent, state) in &self.sounds {
            if state.sound.is_playing()
                && let Some(buffer) = self.assets.get(referent)
            {
                mix_legacy_sound(
                    &mut output,
                    &state.sound,
                    buffer,
                    &state.effects,
                    &self.groups,
                    state.group,
                    VoiceMix {
                        rolloff: state.rolloff_gain,
                        doppler: state.doppler,
                    },
                );
            }
        }
        for local in &self.local_sounds {
            if local.sound.is_playing()
                && let Some(buffer) = &local.source
            {
                mix_legacy_sound(
                    &mut output,
                    &local.sound,
                    buffer,
                    &local.effects,
                    &self.groups,
                    local.group,
                    VoiceMix {
                        rolloff: local.rolloff_gain,
                        doppler: local.doppler,
                    },
                );
            }
        }
        self.mix_graph(&mut output, frames);
        self.mix_writer_streams(&mut output, frames, CHANNELS);
        apply_output_volume(&mut output, self.master_volume);
        output
    }

    /// Renders `frames` interleaved stereo output frames from the current
    /// state.
    ///
    /// This is the stereo variant of [`AudioHost::render_mix`]. Legacy voices
    /// are panned with the constant-power gains computed from the current
    /// listener and emitter; a global sound is duplicated to both channels.
    /// The advanced graph renders through
    /// [`rbx_audio::GraphMixer::render_stereo`]. Rendering is a pure read of
    /// the playback state, exactly like the mono hook, and every sample is
    /// clamped to `[-1, 1]`.
    pub fn render_mix_stereo(&mut self, frames: usize) -> Vec<f32> {
        let mut output = vec![0.0_f32; frames * STEREO_CHANNELS];
        if frames == 0 {
            return output;
        }
        for (referent, state) in &self.sounds {
            if state.sound.is_playing()
                && let Some(buffer) = self.assets.get(referent)
            {
                mix_legacy_sound_stereo(
                    &mut output,
                    &state.sound,
                    buffer,
                    &state.effects,
                    &self.groups,
                    state.group,
                    VoiceGains {
                        rolloff: state.rolloff_gain,
                        left: state.left_gain,
                        right: state.right_gain,
                        doppler: state.doppler,
                    },
                );
            }
        }
        for local in &self.local_sounds {
            if local.sound.is_playing()
                && let Some(buffer) = &local.source
            {
                mix_legacy_sound_stereo(
                    &mut output,
                    &local.sound,
                    buffer,
                    &local.effects,
                    &self.groups,
                    local.group,
                    VoiceGains {
                        rolloff: local.rolloff_gain,
                        left: 1.0,
                        right: 1.0,
                        doppler: local.doppler,
                    },
                );
            }
        }
        self.mix_graph_channels(&mut output, frames, STEREO_CHANNELS);
        self.mix_writer_streams(&mut output, frames, STEREO_CHANNELS);
        apply_output_volume(&mut output, self.master_volume);
        output
    }

    /// Drains every in-model `AudioStreamWriter` at the device rate.
    ///
    /// A writer whose `Output` reaches an `AudioDeviceOutput` is mixed into
    /// the device output; an unrouted writer's frames are still consumed, so
    /// `Space()` and the write return values keep the same cadence as the
    /// reference. Intermediate processors between a writer and a device are
    /// not applied (the stream path is drained, not rendered through the
    /// graph); `docs/spec/audio.md` §8.14 records that limitation.
    fn mix_writer_streams(&mut self, output: &mut [f32], frames: usize, out_channels: usize) {
        if frames == 0 {
            return;
        }
        let writers: Vec<(Ref, bool)> = self
            .streams
            .keys()
            .filter_map(|referent| {
                let instance = self.dom.instance(*referent)?;
                (instance.class_name() == "AudioStreamWriter"
                    && instance.is_descendant_of(&self.dom.root()))
                .then(|| (*referent, self.reaches_device_output(referent.get())))
            })
            .collect();
        for (referent, routed) in writers {
            let Some(state) = self.streams.get_mut(&referent) else {
                continue;
            };
            let channels = state.ring.channels();
            let mut buffer = vec![0.0f32; frames * channels];
            let read = state.ring.read(&mut buffer);
            if !routed || read == 0 {
                continue;
            }
            for frame in 0..read {
                for channel in 0..out_channels {
                    let source = if channels == 1 {
                        buffer[frame]
                    } else {
                        buffer[frame * channels + channel % channels]
                    };
                    if let Some(target) = output.get_mut(frame * out_channels + channel) {
                        *target += source;
                    }
                }
            }
        }
    }

    /// Whether `node` reaches an `AudioDeviceOutput` through connected wires.
    fn reaches_device_output(&self, node: u64) -> bool {
        self.graph_reaches(node, WirableClass::AudioDeviceOutput, false)
    }

    /// Whether any upstream connected source of `node` is of `class`.
    fn upstream_reaches(&self, node: u64, class: WirableClass) -> bool {
        self.graph_reaches(node, class, true)
    }

    /// Walks the connected bindings from `node`, upstream or downstream.
    fn graph_reaches(&self, node: u64, class: WirableClass, upstream: bool) -> bool {
        let mut seen = BTreeSet::new();
        let mut stack = vec![node];
        while let Some(current) = stack.pop() {
            if !seen.insert(current) {
                continue;
            }
            if current != node
                && self
                    .graph
                    .node(current)
                    .is_some_and(|candidate| candidate.class == class)
            {
                return true;
            }
            let bindings = self.graph.connected_bindings();
            if upstream {
                for binding in bindings.values() {
                    if binding.target == current {
                        stack.push(binding.source);
                    }
                }
            } else {
                for binding in bindings.values() {
                    if binding.source == current {
                        stack.push(binding.target);
                    }
                }
            }
        }
        false
    }

    fn mix_graph(&self, output: &mut [f32], frames: usize) {
        self.mix_graph_channels(output, frames, CHANNELS);
    }

    fn mix_graph_channels(&self, output: &mut [f32], frames: usize, channels: usize) {
        let mut graph = self.graph.clone();
        let player_ids: Vec<u64> = graph
            .nodes()
            .filter(|node| node.class == WirableClass::AudioPlayer)
            .map(|node| node.id)
            .collect();
        let mut sources: Vec<(u64, Rc<SampleBuffer>)> = Vec::new();
        for id in player_ids {
            if let Some(referent) = Ref::new(id)
                && let Some(buffer) = self.assets.get(&referent)
            {
                sources.push((id, Rc::clone(buffer)));
            }
        }
        let mut mixer = rbx_audio::GraphMixer::new(&mut graph, SAMPLE_RATE as f32);
        mixer.set_channels(channels);
        mixer.set_mixer_time(self.mixer_time);
        for (id, buffer) in &sources {
            mixer.add_source(*id, buffer.as_ref());
        }
        let rendered = if channels == STEREO_CHANNELS {
            mixer.render_stereo(frames)
        } else {
            mixer.render(frames)
        };
        for (target, sample) in output.iter_mut().zip(rendered) {
            *target += sample;
        }
    }

    // -- Tree discovery and synchronisation ---------------------------------

    fn read(&self, instance: &Instance, name: &str) -> Option<Variant> {
        instance
            .get_property(name)
            .or_else(|| self.metadata.default_property(instance.class_name(), name))
    }

    fn read_f32(&self, instance: &Instance, name: &str, fallback: f32) -> f32 {
        match self.read(instance, name) {
            Some(Variant::Float32(value)) => value,
            Some(Variant::Float64(value)) => value as f32,
            Some(Variant::Int32(value)) => value as f32,
            Some(Variant::Int64(value)) => value as f32,
            _ => fallback,
        }
    }

    fn read_f64(&self, instance: &Instance, name: &str, fallback: f64) -> f64 {
        match self.read(instance, name) {
            Some(Variant::Float32(value)) => f64::from(value),
            Some(Variant::Float64(value)) => value,
            Some(Variant::Int32(value)) => f64::from(value),
            Some(Variant::Int64(value)) => value as f64,
            _ => fallback,
        }
    }

    fn read_bool(&self, instance: &Instance, name: &str, fallback: bool) -> bool {
        match self.read(instance, name) {
            Some(Variant::Bool(value)) => value,
            _ => fallback,
        }
    }

    fn read_i32(&self, instance: &Instance, name: &str, fallback: i32) -> i32 {
        match self.read(instance, name) {
            Some(Variant::Int32(value)) => value,
            Some(Variant::Int64(value)) => value as i32,
            Some(Variant::Float64(value)) => value as i32,
            _ => fallback,
        }
    }

    fn read_enum(&self, instance: &Instance, name: &str) -> Option<u32> {
        match self.read(instance, name) {
            Some(Variant::Enum(EnumValue(value))) => Some(value),
            Some(Variant::Int32(value)) => u32::try_from(value).ok(),
            _ => None,
        }
    }

    fn read_ref(&self, instance: &Instance, name: &str) -> Option<Ref> {
        match self.read(instance, name) {
            Some(Variant::Ref(referent)) => referent,
            _ => None,
        }
    }

    fn read_string(&self, instance: &Instance, name: &str) -> Option<String> {
        match self.read(instance, name) {
            Some(Variant::String(value)) => Some(value),
            Some(Variant::ContentId(value)) => Some(value.0),
            Some(Variant::Content(rbx_variant::Content::Uri(uri))) => Some(uri),
            Some(Variant::Content(_)) => None,
            _ => None,
        }
    }

    fn read_cframe(&self, instance: &Instance, name: &str) -> Option<CFrame> {
        match self.read(instance, name) {
            Some(Variant::CFrame(frame)) => Some(frame),
            Some(Variant::OptionalCFrame(frame)) => frame,
            _ => None,
        }
    }

    fn read_range(&self, instance: &Instance, name: &str) -> Option<(f32, f32)> {
        match self.read(instance, name) {
            Some(Variant::NumberRange(range)) => Some((range.min(), range.max())),
            _ => None,
        }
    }

    fn enum_item_name(&self, enumeration: &str, value: u32) -> Option<String> {
        self.metadata
            .enum_items(enumeration)?
            .into_iter()
            .find(|(_, item)| *item == value)
            .map(|(name, _)| name)
    }

    /// The world frame of a positionable instance.
    ///
    /// `Attachment` combines its local `CFrame` with the owning part;
    /// `Camera` and `BasePart` expose `CFrame` directly. Anything else has no
    /// position and makes an endpoint silent.
    fn world_frame(&self, instance: &Instance) -> Option<CFrame> {
        let class = instance.class_name();
        if self.metadata.inherits(class, "Attachment") {
            let local = self
                .read_cframe(instance, "CFrame")
                .unwrap_or(CFrame::IDENTITY);
            if let Some(parent) = instance.parent()
                && self.metadata.inherits(parent.class_name(), "BasePart")
            {
                return self
                    .read_cframe(&parent, "CFrame")
                    .map(|frame| frame * local);
            }
            return Some(local);
        }
        self.read_cframe(instance, "CFrame")
    }

    /// The frame selected by an emitter's or listener's position properties.
    fn endpoint_frame(&self, instance: &Instance, enumeration: &str) -> Option<CFrame> {
        let raw = self.read_enum(instance, "PositionType").unwrap_or(0);
        let kind = self
            .enum_item_name(enumeration, raw)
            .unwrap_or_else(|| "Parent".to_owned());
        let target = if kind == "Instance" {
            self.read_ref(instance, "PositionInstance")
                .and_then(|referent| self.dom.instance(referent))
        } else {
            instance.parent()
        }?;
        self.world_frame(&target)
    }

    /// The legacy listener CFrame from `SoundService.ListenerType`.
    fn legacy_listener(&self) -> Option<CFrame> {
        let Some(service) = self.dom.root().find_service("SoundService").ok().flatten() else {
            // A tree without the service has every service property at its
            // default, including `ListenerType = Camera`.
            return self.current_camera();
        };
        let raw = self.read_enum(&service, "ListenerType").unwrap_or(0);
        match self
            .enum_item_name("ListenerType", raw)
            .as_deref()
            .unwrap_or("Camera")
        {
            "CFrame" => self.read_cframe(&service, "ListenerCFrame"),
            "ObjectPosition" => {
                let object = self
                    .read_ref(&service, "ListenerObject")
                    .and_then(|referent| self.dom.instance(referent))?;
                let position = self.world_frame(&object)?.position();
                let rotation = self.current_camera().map(|frame| frame.rotation());
                Some(CFrame::from_position(position) * rotation.unwrap_or(CFrame::IDENTITY))
            }
            "ObjectCFrame" => {
                let object = self
                    .read_ref(&service, "ListenerObject")
                    .and_then(|referent| self.dom.instance(referent))?;
                self.world_frame(&object)
            }
            _ => self.current_camera(),
        }
    }

    fn current_camera(&self) -> Option<CFrame> {
        let workspace = self.dom.root().find_service("Workspace").ok().flatten()?;
        let referent = self.read_ref(&workspace, "CurrentCamera")?;
        let camera = self.dom.instance(referent)?;
        (camera.class_name() == "Camera")
            .then(|| self.read_cframe(&camera, "CFrame"))
            .flatten()
    }

    /// The rolloff scale from `SoundService`.
    fn rolloff_scale(&self) -> f32 {
        self.dom
            .root()
            .find_service("SoundService")
            .ok()
            .flatten()
            .map_or(1.0, |service| self.read_f32(&service, "RolloffScale", 1.0))
    }

    /// Rebuilds mirror state from the tree.
    ///
    /// The tree's audio revision short-circuits the walk when nothing the
    /// audio mirror reads changed: the previous mirror is still exact, so the
    /// result is identical to walking.
    fn sync(&mut self) {
        let revision = self.audio_revision();
        if self.synced_revision == Some(revision) {
            return;
        }
        self.sync_tree_walk();
        self.synced_revision = Some(self.audio_revision());
    }

    /// A tag combining every tree change the audio mirror consumes.
    ///
    /// Parenting changes move whole subtrees, so they always count; property
    /// changes count only for the classes whose fields the mirror reads.
    fn audio_revision(&self) -> u64 {
        let mut revision = self.dom.structure_epoch();
        for class in AUDIO_CLASSES {
            revision = revision.max(self.dom.class_change_epoch(class));
        }
        revision.max(self.dom.class_change_epoch("Workspace"))
    }

    /// Forces the next `sync` to walk the tree.
    ///
    /// The engine calls this when asynchronous content may have changed the
    /// data the mirror reads (resolved sound assets).
    pub fn invalidate_sync(&mut self) {
        self.synced_revision = None;
    }

    /// Walks the tree and reconciles every audio mirror.
    fn sync_tree_walk(&mut self) {
        let root = self.dom.root();
        let instances = root.descendants();
        let present: HashSet<Ref> = instances.iter().map(Instance::referent).collect();
        // A watched consumer that entered the tree is covered by the walk.
        self.detached_audio
            .retain(|referent| !present.contains(referent));

        // Wires first: a removed wire disconnects its endpoints without the
        // endpoint being destroyed.
        let wire_ids: HashSet<u64> = instances
            .iter()
            .filter(|instance| instance.class_name() == "Wire")
            .map(|instance| instance.referent().get())
            .collect();
        let stale_wires: Vec<u64> = self
            .graph
            .wire_ids()
            .filter(|id| !wire_ids.contains(id))
            .collect();
        for id in stale_wires {
            self.graph.remove_wire(id);
        }

        // Groups first, in preorder so a nested group's parent exists.
        for instance in &instances {
            if instance.class_name() == "SoundGroup" {
                self.sync_group_node(instance);
            }
        }

        for instance in &instances {
            if instance.class_name() == "Sound" {
                self.sync_sound(instance);
            }
        }

        // The advanced graph is built in two passes: every node exists before
        // any parent edge or wire is resolved.
        for instance in &instances {
            if wirable_class(instance.class_name()).is_some() {
                let _ = self.ensure_node(instance);
            }
        }
        for instance in &instances {
            if wirable_class(instance.class_name()).is_some() {
                self.sync_node(instance);
            }
        }
        for instance in &instances {
            if instance.class_name() == "Wire" {
                self.sync_wire(instance);
            }
        }
        self.drain_wiring_changes();

        // Destroyed or detached nodes lose their graph data. Their outgoing
        // disconnections were already queued by the refresh calls above.
        let mut node_ids: HashSet<u64> = instances
            .iter()
            .filter(|instance| wirable_class(instance.class_name()).is_some())
            .map(|instance| instance.referent().get())
            .collect();
        node_ids.extend(self.detached_audio.iter().map(|referent| referent.get()));
        let stale_nodes: Vec<u64> = self
            .graph
            .node_ids()
            .filter(|id| !node_ids.contains(id))
            .collect();
        for id in stale_nodes {
            self.graph.destroy_node(id);
        }
        self.drain_wiring_changes();

        // Script stream state follows the instance, not the tree: a detached
        // recorder keeps its recording until the instance is destroyed.
        self.streams
            .retain(|referent, _| self.dom.instance(*referent).is_some());
        self.analyzers
            .retain(|referent, _| self.dom.instance(*referent).is_some());
        self.recorders
            .retain(|referent, _| self.dom.instance(*referent).is_some());
        self.access_lists
            .retain(|referent, _| self.dom.instance(*referent).is_some());

        self.sounds.retain(|referent, _| {
            present.contains(referent) || self.detached_audio.contains(referent)
        });
        self.assets.retain(|referent, _| {
            present.contains(referent) || self.detached_audio.contains(referent)
        });
        let mut reachable: HashSet<u64> = HashSet::new();
        for state in self.sounds.values() {
            let mut cursor = state.group.map(Ref::get);
            while let Some(id) = cursor {
                if !reachable.insert(id) {
                    break;
                }
                cursor = self.groups.get(id).and_then(|group| group.parent);
            }
        }
        let group_ids: HashSet<u64> = self.groups.ids().collect();
        for id in group_ids {
            let present_id = Ref::new(id).expect("group ids are non-zero refs");
            if !present.contains(&present_id) && !reachable.contains(&id) {
                self.groups.remove(id);
            }
        }
        self.player_attempts.retain(|referent, _| {
            present.contains(referent) || self.detached_audio.contains(referent)
        });
        self.auto_played.retain(|referent| {
            present.contains(referent) || self.detached_audio.contains(referent)
        });
    }

    /// Mirrors one `SoundGroup`: volume, direct effects and its parent group.
    fn sync_group_node(&mut self, instance: &Instance) {
        let id = instance.referent().get();
        if self.groups.get(id).is_none() {
            self.groups.insert(SoundGroup::new(id));
        }
        let volume = self.read_f32(instance, "Volume", 0.5);
        let effects = self.legacy_effects(instance);
        let parent = instance
            .parent()
            .and_then(|parent| self.nearest_group(&parent))
            .map(Ref::get);
        if let Some(group) = self.groups.get_mut(id) {
            let _ = group.set_volume(volume);
            group.effects = effects;
        }
        let _ = self.groups.set_parent(id, parent);
    }

    /// Mirrors a group chain even when part of it lives outside the tree.
    ///
    /// `SoundGroup` membership is a property relation, so a group need not be
    /// a descendant of the `DataModel` to contribute its volume and effects.
    fn ensure_group_chain(&mut self, start: Ref) {
        let mut chain = Vec::new();
        let mut current = self.dom.instance(start);
        while let Some(instance) = current {
            if instance.class_name() == "SoundGroup" {
                chain.push(instance.clone());
            }
            current = instance.parent();
        }
        for instance in chain.into_iter().rev() {
            self.sync_group_node(&instance);
        }
    }

    /// Syncs every present node of one wirable class.
    fn sync_nodes_of_class(&mut self, class: &str) {
        let instances = self.dom.root().descendants();
        for instance in instances {
            if instance.class_name() == class {
                self.sync_node(&instance);
            }
        }
    }

    fn nearest_group(&self, start: &Instance) -> Option<Ref> {
        let mut current = Some(start.clone());
        while let Some(instance) = current {
            if instance.class_name() == "SoundGroup" {
                return Some(instance.referent());
            }
            current = instance.parent();
        }
        None
    }

    fn legacy_effects(&self, parent: &Instance) -> Vec<LegacyEffect> {
        parent
            .children()
            .into_iter()
            .filter_map(|child| self.legacy_effect(&child))
            .collect()
    }

    fn legacy_effect(&self, instance: &Instance) -> Option<LegacyEffect> {
        let class = legacy_effect_class(instance.class_name())?;
        let mut kind = LegacyEffectKind::default_for_class(class);
        match &mut kind {
            LegacyEffectKind::Chorus { depth, mix, rate } => {
                *depth = self.read_f32(instance, "Depth", *depth);
                *mix = self.read_f32(instance, "Mix", *mix);
                *rate = self.read_f32(instance, "Rate", *rate);
            }
            LegacyEffectKind::Compressor {
                attack,
                gain_makeup,
                ratio,
                release,
                threshold,
            } => {
                *attack = self.read_f32(instance, "Attack", *attack);
                *gain_makeup = self.read_f32(instance, "GainMakeup", *gain_makeup);
                *ratio = self.read_f32(instance, "Ratio", *ratio);
                *release = self.read_f32(instance, "Release", *release);
                *threshold = self.read_f32(instance, "Threshold", *threshold);
            }
            LegacyEffectKind::Distortion { level } => {
                *level = self.read_f32(instance, "Level", *level);
            }
            LegacyEffectKind::Echo {
                delay,
                dry_level,
                feedback,
                wet_level,
            } => {
                *delay = self.read_f32(instance, "Delay", *delay);
                *dry_level = self.read_f32(instance, "DryLevel", *dry_level);
                *feedback = self.read_f32(instance, "Feedback", *feedback);
                *wet_level = self.read_f32(instance, "WetLevel", *wet_level);
            }
            LegacyEffectKind::Equalizer {
                high_gain,
                low_gain,
                mid_gain,
            } => {
                *high_gain = self.read_f32(instance, "HighGain", *high_gain);
                *low_gain = self.read_f32(instance, "LowGain", *low_gain);
                *mid_gain = self.read_f32(instance, "MidGain", *mid_gain);
            }
            LegacyEffectKind::Flange { depth, mix, rate } => {
                *depth = self.read_f32(instance, "Depth", *depth);
                *mix = self.read_f32(instance, "Mix", *mix);
                *rate = self.read_f32(instance, "Rate", *rate);
            }
            LegacyEffectKind::PitchShift { octave } => {
                *octave = self.read_f32(instance, "Octave", *octave);
            }
            LegacyEffectKind::Reverb {
                decay_time,
                density,
                diffusion,
                dry_level,
                wet_level,
            } => {
                *decay_time = self.read_f32(instance, "DecayTime", *decay_time);
                *density = self.read_f32(instance, "Density", *density);
                *diffusion = self.read_f32(instance, "Diffusion", *diffusion);
                *dry_level = self.read_f32(instance, "DryLevel", *dry_level);
                *wet_level = self.read_f32(instance, "WetLevel", *wet_level);
            }
            LegacyEffectKind::Tremolo {
                depth,
                duty,
                frequency,
            } => {
                *depth = self.read_f32(instance, "Depth", *depth);
                *duty = self.read_f32(instance, "Duty", *duty);
                *frequency = self.read_f32(instance, "Frequency", *frequency);
            }
        }
        let mut effect = LegacyEffect::new(kind);
        effect.enabled = self.read_bool(instance, "Enabled", true);
        effect.priority = self.read_i32(instance, "Priority", 0);
        Some(effect)
    }

    fn sync_sound(&mut self, instance: &Instance) {
        self.sync_sound_with(instance, true);
    }

    /// Mirrors one `Sound`; `allow_load` is false for a detached consumer
    /// whose samples the preload sweep applies itself.
    fn sync_sound_with(&mut self, instance: &Instance, allow_load: bool) {
        let referent = instance.referent();
        self.sounds
            .entry(referent)
            .or_insert_with(|| SoundState::new(referent.get()));
        if let Some(group) = self.read_ref(instance, "SoundGroup") {
            self.ensure_group_chain(group);
        }
        let sound_id = self.read_string(instance, "SoundId").unwrap_or_default();
        let audio_content = self
            .read_string(instance, "AudioContent")
            .unwrap_or_default();
        let volume = self.read_f32(instance, "Volume", 0.5);
        let playback_speed = self.read_f64(instance, "PlaybackSpeed", 1.0);
        let looped = self.read_bool(instance, "Looped", false);
        let regions_enabled = self.read_bool(instance, "PlaybackRegionsEnabled", false);
        let playback_region = self.read_range(instance, "PlaybackRegion");
        let loop_region = self.read_range(instance, "LoopRegion");
        let roll_mode = self.roll_off_mode(instance);
        let min_distance = self.read_f32(instance, "RollOffMinDistance", 10.0);
        let max_distance = self.read_f32(instance, "RollOffMaxDistance", 10_000.0);
        let group = self.read_ref(instance, "SoundGroup");
        let effects = self.legacy_effects(instance);
        let scale = self.rolloff_scale();
        let listener = self.legacy_listener();
        let spatial = self.sound_spatial(instance, &listener, scale);
        let asset_changed = {
            let state = self.sounds.get_mut(&referent).expect("state was inserted");
            let asset = if sound_id != state.last_sound_id {
                sound_id.clone()
            } else if audio_content != state.last_audio_content && !audio_content.is_empty() {
                audio_content.clone()
            } else {
                state.sound.sound_id().to_owned()
            };
            state.last_sound_id = sound_id;
            state.last_audio_content = audio_content;
            let asset_changed = state.sound.sound_id() != asset;
            if asset_changed {
                state.sound.set_sound_id(asset.clone());
                state.attempted.clear();
            }
            let _ = state.sound.set_volume(volume);
            let _ = state.sound.set_playback_speed(playback_speed);
            state.sound.set_looped(looped);
            state.sound.set_playback_regions_enabled(regions_enabled);
            if let Some((min, max)) = playback_region {
                let _ = state
                    .sound
                    .set_playback_region(f64::from(min), f64::from(max));
            }
            if let Some((min, max)) = loop_region {
                let _ = state.sound.set_loop_region(f64::from(min), f64::from(max));
            }
            state.sound.set_roll_off_mode(roll_mode);
            let _ = state.sound.set_roll_off_min_distance(min_distance);
            let _ = state.sound.set_roll_off_max_distance(max_distance);
            state.group = group;
            state.effects = effects;
            state.positional = spatial.positional;
            state.rolloff_gain = spatial.rolloff_gain(&state.sound);
            state.left_gain = spatial.left;
            state.right_gain = spatial.right;
            asset_changed
        };
        if asset_changed {
            let asset = self.sounds[&referent].sound.sound_id().to_owned();
            self.assets.remove(&referent);
            if allow_load {
                self.try_load_sound(referent, &asset);
            }
            return;
        }
        let asset = self.sounds[&referent].sound.sound_id().to_owned();
        if allow_load
            && !asset.is_empty()
            && !self.assets.contains_key(&referent)
            && self.sounds[&referent].attempted != asset
        {
            self.try_load_sound(referent, &asset);
        }
    }

    /// The positional state and gains of one sound for the current listener.
    ///
    /// Positions change without any audio-class property write (a `Part` or
    /// `Attachment` moves every frame), so this is recomputed for every sound
    /// each frame rather than only when the mirror walks.
    fn sound_spatial(
        &self,
        instance: &Instance,
        listener: &Option<CFrame>,
        scale: f32,
    ) -> SoundSpatial {
        let emitter = self.sound_emitter(instance);
        let Some(emitter) = emitter else {
            return SoundSpatial {
                positional: false,
                emitter: None,
                distance: None,
                left: 1.0,
                right: 1.0,
                scale,
            };
        };
        let Some(listener) = listener else {
            return SoundSpatial {
                positional: true,
                emitter: Some(emitter),
                distance: None,
                left: 0.0,
                right: 0.0,
                scale,
            };
        };
        let offset = emitter - listener.position();
        let (left, right) = rbx_audio::pan_gains(listener.right_vector(), offset);
        SoundSpatial {
            positional: true,
            emitter: Some(emitter),
            distance: Some(offset.magnitude()),
            left,
            right,
            scale,
        }
    }

    /// `SoundService.DistanceFactor` and `DopplerScale`.
    fn doppler_settings(&self) -> (f32, f32) {
        let Some(service) = self.dom.root().find_service("SoundService").ok().flatten() else {
            return (3.33, 1.0);
        };
        (
            self.read_f32(&service, "DistanceFactor", 3.33),
            self.read_f32(&service, "DopplerScale", 1.0),
        )
    }

    /// Recomputes every live sound's spatial gain for the current listener.
    ///
    /// Called once per frame after the tree mirror settles, so moving parts
    /// and a moving camera update rolloff and panning without a property
    /// change on any audio instance.
    pub fn refresh_spatial(&mut self, delta: f64) {
        let dt = if delta.is_finite() && delta > 0.0 {
            delta as f32
        } else {
            0.0
        };
        let listener = self.legacy_listener();
        if let Some(listener) = &listener {
            let position = listener.position();
            if let (Some(previous), true) = (self.listener_previous, dt > 0.0) {
                self.listener_velocity = (position - previous) * (1.0 / dt);
            }
            self.listener_previous = Some(position);
        } else {
            self.listener_previous = None;
            self.listener_velocity = Vector3::ZERO;
        }
        if self.sounds.is_empty() {
            return;
        }
        let scale = self.rolloff_scale();
        let (distance_factor, doppler_scale) = self.doppler_settings();
        let updates: Vec<(Ref, SoundSpatial)> = self
            .sounds
            .keys()
            .filter_map(|referent| {
                let instance = self.dom.instance(*referent)?;
                Some((*referent, self.sound_spatial(&instance, &listener, scale)))
            })
            .collect();
        for (referent, spatial) in updates {
            let Some(state) = self.sounds.get_mut(&referent) else {
                continue;
            };
            if let Some(emitter) = spatial.emitter {
                if let (Some(previous), true) = (state.emitter_previous, dt > 0.0) {
                    state.emitter_velocity = (emitter - previous) * (1.0 / dt);
                }
                state.emitter_previous = Some(emitter);
            } else {
                state.emitter_previous = None;
                state.emitter_velocity = Vector3::ZERO;
            }
            state.doppler = match (&listener, spatial.emitter) {
                (Some(listener), Some(emitter)) if spatial.positional => {
                    rbx_audio::doppler_from_motion(
                        listener.position(),
                        self.listener_velocity,
                        emitter,
                        state.emitter_velocity,
                        distance_factor,
                        doppler_scale,
                    )
                }
                _ => 1.0,
            };
            state.positional = spatial.positional;
            state.rolloff_gain = spatial.rolloff_gain(&state.sound);
            state.left_gain = spatial.left;
            state.right_gain = spatial.right;
        }
    }

    fn roll_off_mode(&self, instance: &Instance) -> rbx_audio::RollOffMode {
        let raw = self.read_enum(instance, "RollOffMode").unwrap_or(0);
        match self
            .enum_item_name("RollOffMode", raw)
            .as_deref()
            .unwrap_or("Inverse")
        {
            "Linear" => rbx_audio::RollOffMode::Linear,
            "LinearSquare" => rbx_audio::RollOffMode::LinearSquare,
            "InverseTapered" => rbx_audio::RollOffMode::InverseTapered,
            _ => rbx_audio::RollOffMode::Inverse,
        }
    }

    fn sound_emitter(&self, instance: &Instance) -> Option<Vector3> {
        let parent = instance.parent()?;
        let class = parent.class_name();
        if self.metadata.inherits(class, "Attachment") {
            return self.world_frame(&parent).map(|frame| frame.position());
        }
        if self.metadata.inherits(class, "BasePart") {
            return self
                .read_cframe(&parent, "CFrame")
                .map(|frame| frame.position());
        }
        None
    }

    fn try_load_sound(&mut self, referent: Ref, asset: &str) {
        if asset.is_empty() {
            self.assets.remove(&referent);
            return;
        }
        let Some(resolver) = self.resolver.clone() else {
            return;
        };
        if let Some(state) = self.sounds.get_mut(&referent) {
            state.attempted = asset.to_owned();
        }
        let Some(buffer) = resolve_buffer(resolver.as_ref(), asset) else {
            if let Some(state) = self.sounds.get_mut(&referent) {
                state.sound.on_load_failed();
            }
            return;
        };
        self.apply_sound_buffer(referent, buffer);
    }

    fn ensure_sound(&mut self, instance: &Instance) {
        self.sync_sound(instance);
    }

    // -- Advanced graph -----------------------------------------------------

    fn ensure_node(&mut self, instance: &Instance) -> Option<u64> {
        let class = wirable_class(instance.class_name())?;
        let id = instance.referent().get();
        if self.graph.node(id).is_none() {
            self.graph.insert_node(GraphNode::new(id, class));
        }
        Some(id)
    }

    /// Ensures one node exists with its attachment and parent edge resolved.
    ///
    /// This is the lazy form used by property and method reads that happen
    /// before the next frame synchronisation.
    fn ensure_node_ref(&mut self, referent: Ref) -> Option<u64> {
        let instance = self.dom.instance(referent)?;
        let id = self.ensure_node(&instance)?;
        let in_model = instance.is_descendant_of(&self.dom.root());
        let parent = instance.parent();
        let parent_id = parent
            .as_ref()
            .filter(|parent| wirable_class(parent.class_name()).is_some())
            .map(Instance::referent);
        if let Some(parent_id) = parent_id {
            self.ensure_node_ref(parent_id);
        }
        let parent_raw = parent_id.map(Ref::get);
        if self.graph.set_parent(id, parent_raw).is_err() {
            let _ = self.graph.set_parent(id, None);
        }
        self.graph.set_attached(id, in_model);
        Some(id)
    }

    fn sync_node(&mut self, instance: &Instance) {
        let Some(id) = self.ensure_node(instance) else {
            return;
        };
        let in_model = instance.is_descendant_of(&self.dom.root());
        let parent_id = instance
            .parent()
            .filter(|parent| wirable_class(parent.class_name()).is_some())
            .map(|parent| parent.referent().get());
        if self.graph.set_parent(id, parent_id).is_err() {
            let _ = self.graph.set_parent(id, None);
        }
        self.graph.set_attached(id, in_model);

        let class = wirable_class(instance.class_name()).expect("checked by the caller");
        match class {
            WirableClass::AudioPlayer | WirableClass::AudioTextToSpeech => {
                self.sync_player(instance, id);
            }
            WirableClass::AudioEmitter => self.sync_emitter(instance, id),
            WirableClass::AudioListener => self.sync_listener(instance, id),
            WirableClass::AudioDeviceOutput => {
                let player = self.read_ref(instance, "Player").map(Ref::get);
                if let Some(NodeData::DeviceOutput(output)) =
                    self.graph.node_mut(id).map(|node| &mut node.data)
                {
                    output.player = player;
                }
            }
            WirableClass::AudioDeviceInput => {
                let player = self.read_ref(instance, "Player").map(Ref::get);
                let muted = self.read_bool(instance, "Muted", false);
                let volume = self.read_f32(instance, "Volume", 1.0);
                let active = self.read_bool(instance, "Active", false);
                let is_ready = self.read_bool(instance, "IsReady", false);
                if self
                    .graph
                    .node_mut(id)
                    .is_some_and(|node| matches!(node.data, NodeData::DeviceInput(_)))
                {
                    let _ = self.graph.set_device_input_volume(id, volume);
                    if let Some(NodeData::DeviceInput(input)) =
                        self.graph.node_mut(id).map(|node| &mut node.data)
                    {
                        input.player = player;
                        input.muted = muted;
                        input.active = active;
                        input.is_ready = is_ready;
                    }
                }
            }
            WirableClass::AudioFader => {
                let volume = self.read_f32(instance, "Volume", 1.0);
                let bypass = self.read_bool(instance, "Bypass", false);
                let _ = self.graph.set_fader_volume(id, volume);
                if let Some(NodeData::Fader(fader)) =
                    self.graph.node_mut(id).map(|node| &mut node.data)
                {
                    fader.bypass = bypass;
                }
            }
            WirableClass::AudioEqualizer => {
                let low = self.read_f32(instance, "LowGain", 0.0);
                let mid = self.read_f32(instance, "MidGain", 0.0);
                let high = self.read_f32(instance, "HighGain", 0.0);
                let mid_range = self
                    .read_range(instance, "MidRange")
                    .and_then(|(min, max)| NumberRange::try_new(min, max).ok())
                    .unwrap_or_else(|| NumberRange::try_new(400.0, 4000.0).unwrap_or_default());
                let bypass = self.read_bool(instance, "Bypass", false);
                if let Some(NodeData::Equalizer(equalizer)) =
                    self.graph.node_mut(id).map(|node| &mut node.data)
                {
                    if let Ok(params) = EqualizerParams::new(low, mid, high, mid_range) {
                        equalizer.params = params;
                    }
                    equalizer.bypass = bypass;
                }
            }
            WirableClass::AudioCompressor => {
                let threshold = self.read_f32(instance, "Threshold", -40.0);
                let ratio = self.read_f32(instance, "Ratio", 40.0);
                let attack = self.read_f32(instance, "Attack", 0.1);
                let release = self.read_f32(instance, "Release", 0.1);
                let makeup = self.read_f32(instance, "MakeupGain", 0.0);
                let bypass = self.read_bool(instance, "Bypass", false);
                if let Some(node) = self.graph.node_mut(id) {
                    if !matches!(node.data, NodeData::Compressor(_)) {
                        node.data = NodeData::Compressor(CompressorNode::default());
                    }
                    if let NodeData::Compressor(compressor) = &mut node.data {
                        if let Ok(params) =
                            CompressorParams::new(threshold, ratio, attack, release, makeup)
                        {
                            compressor.params = params;
                        }
                        compressor.bypass = bypass;
                    }
                }
            }
            WirableClass::AudioLimiter => {
                let max_level = self.read_f32(instance, "MaxLevel", 0.0);
                let release = self.read_f32(instance, "Release", 0.01);
                let bypass = self.read_bool(instance, "Bypass", false);
                if let Some(node) = self.graph.node_mut(id) {
                    if !matches!(node.data, NodeData::Limiter(_)) {
                        node.data = NodeData::Limiter(LimiterNode::default());
                    }
                    if let NodeData::Limiter(limiter) = &mut node.data {
                        if let Ok(params) = LimiterParams::new(max_level, release) {
                            limiter.params = params;
                        }
                        limiter.bypass = bypass;
                    }
                }
            }
            WirableClass::AudioGate => {
                let threshold = self
                    .read_range(instance, "Threshold")
                    .and_then(|(min, max)| NumberRange::try_new(min, max).ok())
                    .unwrap_or_else(|| NumberRange::try_new(-36.0, -24.0).unwrap_or_default());
                let attack = self.read_f32(instance, "Attack", 0.01);
                let release = self.read_f32(instance, "Release", 0.1);
                let bypass = self.read_bool(instance, "Bypass", false);
                if let Some(node) = self.graph.node_mut(id) {
                    let fresh = !matches!(node.data, NodeData::Gate(_));
                    if fresh {
                        node.data = NodeData::Gate(rbx_audio::GateNode::default());
                    }
                    if let NodeData::Gate(gate) = &mut node.data {
                        if let Ok(params) = GateParams::new(threshold, attack, release)
                            && gate.gate.params() != params
                        {
                            gate.gate = Gate::new(params);
                        }
                        gate.bypass = bypass;
                    }
                }
            }
            WirableClass::AudioChannelMixer | WirableClass::AudioChannelSplitter => {
                let layout = self.channel_layout(instance);
                if let Some(node) = self.graph.node_mut(id) {
                    if class == WirableClass::AudioChannelMixer {
                        node.data = NodeData::ChannelMixer(layout);
                    } else {
                        node.data = NodeData::ChannelSplitter(layout);
                    }
                }
            }
            WirableClass::AudioFilter => {
                let params = self.filter_params(instance);
                let bypass = self.read_bool(instance, "Bypass", false);
                if let Some(node) = self.graph.node_mut(id) {
                    if !matches!(node.data, NodeData::Filter(_)) {
                        node.data = NodeData::Filter(FilterNode::default());
                    }
                    if let NodeData::Filter(filter) = &mut node.data {
                        filter.params = params;
                        filter.bypass = bypass;
                    }
                }
            }
            WirableClass::AudioStreamReader | WirableClass::AudioStreamWriter => {
                self.sync_stream(instance);
            }
            WirableClass::AudioAnalyzer => self.sync_analyzer(instance),
            WirableClass::AudioRecorder => self.sync_recorder(instance),
            _ => {}
        }
    }

    /// Mirrors one stream node's layout and window into its ring buffer.
    fn sync_stream(&mut self, instance: &Instance) {
        let referent = instance.referent();
        let layout = self.channel_layout(instance);
        let window = self.window_size(instance);
        let channels = layout.channel_count();
        let frames = window.frames();
        match self.streams.get_mut(&referent) {
            Some(state) => {
                if state.layout != layout || state.window != window {
                    state.ring.reconfigure(channels, frames);
                    state.layout = layout;
                    state.window = window;
                }
            }
            None => {
                self.streams.insert(
                    referent,
                    StreamInstance {
                        ring: StreamRing::new(channels, frames),
                        layout,
                        window,
                    },
                );
            }
        }
    }

    /// Mirrors one analyzer's window and `SpectrumEnabled` flag.
    fn sync_analyzer(&mut self, instance: &Instance) {
        let referent = instance.referent();
        let window = self.window_size(instance);
        let enabled = self.read_bool(instance, "SpectrumEnabled", true);
        match self.analyzers.get_mut(&referent) {
            Some(state) => {
                if state.window != window {
                    state.window = window;
                    state.spectrum.set_window_size(window);
                }
                if state.enabled != enabled {
                    state.enabled = enabled;
                    state.spectrum.set_enabled(enabled);
                }
            }
            None => {
                let mut spectrum = SpectrumAnalyzer::new(window);
                spectrum.set_enabled(enabled);
                self.analyzers.insert(
                    referent,
                    AnalyzerState {
                        spectrum,
                        window,
                        enabled,
                    },
                );
            }
        }
    }

    /// Mirrors one recorder's layout; a layout change clears the recording.
    fn sync_recorder(&mut self, instance: &Instance) {
        let referent = instance.referent();
        let layout = self.channel_layout(instance);
        match self.recorders.get_mut(&referent) {
            Some(state) => {
                if state.layout != layout {
                    state.layout = layout;
                    state.samples.clear();
                    state.recording = false;
                }
            }
            None => {
                self.recorders.insert(
                    referent,
                    RecorderState {
                        layout,
                        samples: Vec::new(),
                        recording: false,
                    },
                );
            }
        }
    }

    /// The `Enum.AudioWindowSize` of one stream or analyzer node.
    fn window_size(&self, instance: &Instance) -> AudioWindowSize {
        let raw = self.read_enum(instance, "WindowSize").unwrap_or(1);
        match self
            .enum_item_name("AudioWindowSize", raw)
            .as_deref()
            .unwrap_or("Medium")
        {
            "Small" => AudioWindowSize::Small,
            "Large" => AudioWindowSize::Large,
            _ => AudioWindowSize::Medium,
        }
    }

    /// The `Enum.AudioFilterType` of one `AudioFilter`.
    fn filter_kind(&self, instance: &Instance) -> FilterKind {
        let raw = self.read_enum(instance, "FilterType").unwrap_or(0);
        match self
            .enum_item_name("AudioFilterType", raw)
            .as_deref()
            .unwrap_or("Peak")
        {
            "LowShelf" => FilterKind::LowShelf,
            "HighShelf" => FilterKind::HighShelf,
            "Lowpass6dB" => FilterKind::Lowpass6,
            "Lowpass12dB" => FilterKind::Lowpass12,
            "Lowpass24dB" => FilterKind::Lowpass24,
            "Lowpass48dB" => FilterKind::Lowpass48,
            "Highpass12dB" => FilterKind::Highpass12,
            "Highpass24dB" => FilterKind::Highpass24,
            "Highpass48dB" => FilterKind::Highpass48,
            "Bandpass" => FilterKind::Bandpass,
            "Notch" => FilterKind::Notch,
            _ => FilterKind::Peak,
        }
    }

    /// One `AudioFilter`'s parameters with the reference defaults.
    fn filter_params(&self, instance: &Instance) -> FilterParams {
        let kind = self.filter_kind(instance);
        let frequency = self.read_f32(instance, "Frequency", 1_000.0);
        let q = self.read_f32(instance, "Q", std::f32::consts::FRAC_1_SQRT_2);
        let gain = self.read_f32(instance, "Gain", 0.0);
        FilterParams::new(kind, frequency, q, gain).unwrap_or(FilterParams {
            kind,
            ..FilterParams::default()
        })
    }

    fn channel_layout(&self, instance: &Instance) -> ChannelLayout {
        let raw = self.read_enum(instance, "Layout").unwrap_or(0);
        match self
            .enum_item_name("AudioChannelLayout", raw)
            .as_deref()
            .unwrap_or("Stereo")
        {
            "Mono" => ChannelLayout::Mono,
            "Quad" => ChannelLayout::Quad,
            "Surround_5" => ChannelLayout::Surround5,
            "Surround_5_1" => ChannelLayout::Surround51,
            "Surround_7_1" => ChannelLayout::Surround71,
            "Surround_7_1_4" => ChannelLayout::Surround714,
            _ => ChannelLayout::Stereo,
        }
    }

    fn sync_player(&mut self, instance: &Instance, id: u64) {
        self.sync_player_with(instance, id, true);
    }

    /// Mirrors one `AudioPlayer`; `allow_load` is false for a detached
    /// consumer whose samples the preload sweep applies itself.
    fn sync_player_with(&mut self, instance: &Instance, id: u64, allow_load: bool) {
        let referent = instance.referent();
        let asset = self.player_asset(instance);
        let auto_load = self.read_bool(instance, "AutoLoad", true);
        let auto_play = self.read_bool(instance, "AutoPlay", false);
        let looping = self.read_bool(instance, "Looping", false);
        let volume = self.read_f32(instance, "Volume", 1.0);
        let playback_speed = self.read_f64(instance, "PlaybackSpeed", 1.0);
        let playback_region = self.read_range(instance, "PlaybackRegion");
        let loop_region = self.read_range(instance, "LoopRegion");
        let in_model = instance.is_descendant_of(&self.dom.root());
        let mut asset_changed = false;
        {
            let Some(player) = self.graph.node_mut(id).and_then(|node| node.player_mut()) else {
                return;
            };
            if player.asset() != asset {
                player.set_asset(asset.clone());
                asset_changed = true;
            }
            player.set_auto_load(auto_load);
            player.set_auto_play(auto_play);
            player.set_looping(looping);
            let _ = player.set_volume(volume);
            let _ = player.set_playback_speed(playback_speed);
            if let Some((min, max)) = playback_region {
                let _ = player.set_playback_region(f64::from(min), f64::from(max));
            }
            if let Some((min, max)) = loop_region {
                let _ = player.set_loop_region(f64::from(min), f64::from(max));
            }
        }
        if asset_changed {
            self.assets.remove(&referent);
            self.player_attempts.remove(&referent);
        }
        let ready = self
            .graph
            .node(id)
            .and_then(GraphNode::player)
            .is_some_and(EnginePlayer::is_ready);
        let should_load = allow_load
            && auto_load
            && !ready
            && !asset.is_empty()
            && self.player_attempts.get(&referent) != Some(&asset);
        if should_load {
            self.try_load_player(referent, id, &asset);
        }
        if auto_play && in_model && !self.auto_played.contains(&referent) {
            if let Some(player) = self.graph.node_mut(id).and_then(GraphNode::player_mut) {
                player.play(None);
            }
            self.auto_played.insert(referent);
        }
    }

    fn player_asset(&self, instance: &Instance) -> String {
        self.read_string(instance, "Asset")
            .filter(|asset| !asset.is_empty())
            .or_else(|| self.read_string(instance, "AudioContent"))
            .unwrap_or_default()
    }

    fn try_load_player(&mut self, referent: Ref, id: u64, asset: &str) {
        // `AudioRecorder:GetTemporaryContent` names a recording held in this
        // session. The buffer is already decoded, so no resolver is involved.
        if let Some(raw) = asset.strip_prefix(RECORDER_CONTENT_PREFIX) {
            self.player_attempts.insert(referent, asset.to_owned());
            let recorder = raw.parse::<u64>().ok().and_then(Ref::new);
            let Some(recorder) = recorder else {
                return;
            };
            let Some(state) = self.recorders.get(&recorder) else {
                return;
            };
            let channels = state.layout.channel_count();
            if state.samples.is_empty() {
                return;
            }
            let Ok(buffer) = SampleBuffer::new(SAMPLE_RATE, channels, state.samples.clone()) else {
                return;
            };
            let duration = buffer.duration();
            self.assets.insert(referent, Rc::new(buffer));
            if let Some(player) = self.graph.node_mut(id).and_then(GraphNode::player_mut) {
                player.on_loaded(duration);
            }
            return;
        }
        let Some(resolver) = self.resolver.clone() else {
            return;
        };
        self.player_attempts.insert(referent, asset.to_owned());
        let Some(buffer) = resolve_buffer(resolver.as_ref(), asset) else {
            return;
        };
        let duration = buffer.duration();
        self.assets.insert(referent, Rc::new(buffer));
        if let Some(player) = self.graph.node_mut(id).and_then(GraphNode::player_mut) {
            player.on_loaded(duration);
        }
    }

    fn sync_emitter(&mut self, instance: &Instance, id: u64) {
        let group = self
            .read_string(instance, "AudioInteractionGroup")
            .unwrap_or_default();
        let frame = self.endpoint_frame(instance, "EmitterPositionType");
        let mode = self.distance_mode(instance);
        let bounds = self
            .read_range(instance, "DistanceAttenuationBounds")
            .and_then(|(min, max)| NumberRange::try_new(min, max).ok())
            .unwrap_or_else(|| NumberRange::try_new(4.0, 10_000.0).unwrap_or_default());
        if let Some(emitter) = self.graph.node_mut(id).and_then(GraphNode::emitter_mut) {
            emitter.interaction_group = group;
            emitter.attenuation.set_mode(mode);
            emitter.attenuation.set_bounds(bounds);
            emitter.world_cframe = frame;
        }
    }

    fn sync_listener(&mut self, instance: &Instance, id: u64) {
        let group = self
            .read_string(instance, "AudioInteractionGroup")
            .unwrap_or_default();
        let frame = self.endpoint_frame(instance, "ListenerPositionType");
        if let Some(listener) = self.graph.node_mut(id).and_then(GraphNode::listener_mut) {
            listener.interaction_group = group;
            listener.world_cframe = frame;
        }
    }

    fn distance_mode(&self, instance: &Instance) -> DistanceAttenuationMode {
        let raw = self
            .read_enum(instance, "DistanceAttenuationMode")
            .unwrap_or(0);
        match self
            .enum_item_name("DistanceAttenuationMode", raw)
            .as_deref()
            .unwrap_or("Custom")
        {
            "Linear" => DistanceAttenuationMode::Linear,
            "LinearSquared" => DistanceAttenuationMode::LinearSquared,
            "Inverse" => DistanceAttenuationMode::Inverse,
            "InverseTapered" => DistanceAttenuationMode::InverseTapered,
            _ => DistanceAttenuationMode::Custom,
        }
    }

    fn sync_wire(&mut self, instance: &Instance) {
        let referent = instance.referent();
        let id = referent.get();
        if self.graph.wire(id).is_none() {
            self.graph.insert_wire(Wire::new(id));
        }
        let source = self.read_ref(instance, "SourceInstance");
        let target = self.read_ref(instance, "TargetInstance");
        if let Some(source) = source {
            self.ensure_node_ref(source);
        }
        if let Some(target) = target {
            self.ensure_node_ref(target);
        }
        let source_name = self
            .read_string(instance, "SourceName")
            .unwrap_or_else(|| "Output".to_owned());
        let target_name = self
            .read_string(instance, "TargetName")
            .unwrap_or_else(|| "Input".to_owned());
        let in_model = instance.is_descendant_of(&self.dom.root());
        let (endpoints_changed, model_changed) = match self.graph.wire(id) {
            Some(wire) => (
                wire.source != source.map(Ref::get)
                    || wire.target != target.map(Ref::get)
                    || wire.source_name != source_name
                    || wire.target_name != target_name,
                wire.in_data_model != in_model,
            ),
            None => (true, true),
        };
        if endpoints_changed {
            self.graph.set_wire_endpoints(
                id,
                source.map(Ref::get),
                &source_name,
                target.map(Ref::get),
                &target_name,
            );
        }
        if model_changed {
            self.graph.set_wire_in_data_model(id, in_model);
        }
        self.drain_wiring_changes();
    }

    fn ensure_wire(&mut self, instance: &Instance) {
        self.sync_wire(instance);
    }

    fn drain_wiring_changes(&mut self) {
        let changes = self.graph.take_wiring_changes();
        for change in changes {
            let (Some(wire), Some(other), Some(endpoint)) = (
                Ref::new(change.wire),
                Ref::new(change.instance),
                Ref::new(change.receiver),
            ) else {
                continue;
            };
            self.events.push(AudioEvent::Wiring(WiringEvent {
                instance: endpoint,
                connected: change.connected,
                pin: change.pin,
                wire,
                other,
            }));
        }
    }

    // -- Script-facing property access --------------------------------------

    fn sound_property(&mut self, instance: &Instance, property: &str) -> Option<Variant> {
        self.ensure_sound(instance);
        let state = self.sounds.get(&instance.referent())?;
        Some(match property {
            "Playing" | "IsPlaying" => Variant::Bool(state.sound.is_playing()),
            "IsPaused" => Variant::Bool(state.sound.is_paused()),
            "TimePosition" => Variant::Float64(state.sound.time_position()),
            "TimeLength" => Variant::Float64(state.sound.time_length()),
            "IsLoaded" => Variant::Bool(state.sound.is_loaded()),
            "PlaybackLoudness" => Variant::Float64(0.0),
            "RollOffGain" => Variant::Float32(state.rolloff_gain),
            "IsSpatial" => Variant::Bool(state.positional),
            "ChannelCount" => Variant::Int32(
                self.assets
                    .get(&instance.referent())
                    .map_or(0, |buffer| buffer.channels() as i32),
            ),
            _ => return None,
        })
    }

    fn player_property(&mut self, instance: &Instance, property: &str) -> Option<Variant> {
        self.sync_node(instance);
        let node = self.graph.node(instance.referent().get())?;
        let player = node.player()?;
        Some(match property {
            "IsPlaying" => Variant::Bool(player.is_playing()),
            "IsReady" => Variant::Bool(player.is_ready()),
            "TimeLength" => Variant::Float64(player.time_length()),
            "TimePosition" => Variant::Float64(player.time_position()),
            _ => return None,
        })
    }

    fn store(
        &self,
        instance: &Instance,
        property: &str,
        value: Variant,
    ) -> Result<(), AudioServiceError> {
        instance
            .set_property(property, value)
            .map_err(|error| AudioServiceError::InvalidArgument(error.to_string()))
    }

    // -- Method dispatch ----------------------------------------------------

    fn sound_method(&mut self, instance: &Instance, method: &str) -> Option<AudioResultValue> {
        self.ensure_sound(instance);
        let state = self.sounds.get_mut(&instance.referent())?;
        match method {
            "Play" => state.sound.play(),
            "Stop" => state.sound.stop(),
            "Pause" => state.sound.pause(),
            "Resume" => state.sound.resume(),
            _ => return None,
        }
        Some(nil_result())
    }

    fn play_local_sound(&mut self, source: Ref) -> Result<AudioResultValue, AudioServiceError> {
        let instance = self
            .dom
            .instance(source)
            .ok_or(AudioServiceError::MissingInstance)?;
        if instance.class_name() != "Sound" {
            return Err(AudioServiceError::InvalidArgument(
                "PlayLocalSound expects a Sound".to_owned(),
            ));
        }
        self.ensure_sound(&instance);
        let snapshot = {
            let state = self
                .sounds
                .get(&source)
                .ok_or(AudioServiceError::MissingInstance)?;
            (
                state.sound.sound_id().to_owned(),
                state.sound.volume(),
                state.sound.playback_speed(),
                state.sound.roll_off_mode(),
                state.sound.roll_off_min_distance(),
                state.sound.roll_off_max_distance(),
                state.sound.time_position(),
                state.group,
                state.effects.clone(),
                state.rolloff_gain,
                state.doppler,
            )
        };
        let buffer = self.assets.get(&source).cloned();
        self.local_serial += 1;
        let mut copy = EngineSound::new(self.local_serial);
        copy.set_sound_id(snapshot.0);
        if let Some(buffer) = &buffer {
            copy.on_loaded(buffer.duration());
        }
        let _ = copy.set_volume(snapshot.1);
        let _ = copy.set_playback_speed(snapshot.2);
        copy.set_roll_off_mode(snapshot.3);
        let _ = copy.set_roll_off_min_distance(snapshot.4);
        let _ = copy.set_roll_off_max_distance(snapshot.5);
        let _ = copy.set_time_position(snapshot.6);
        copy.set_looped(false);
        copy.play();
        copy.take_events();
        self.local_sounds.push(LocalSound {
            sound: copy,
            source: buffer,
            group: snapshot.7,
            effects: snapshot.8,
            rolloff_gain: snapshot.9,
            doppler: snapshot.10,
        });
        Ok(nil_result())
    }

    fn player_method(
        &mut self,
        instance: &Instance,
        method: &str,
        args: &[AudioArgument],
    ) -> Result<Option<AudioResultValue>, AudioServiceError> {
        let referent = instance.referent();
        self.sync_node(instance);
        if method == "Play" {
            // `AutoLoad = false` defers loading until the first `Play`.
            let asset = self.player_asset(instance);
            let ready = self
                .graph
                .node(referent.get())
                .and_then(GraphNode::player)
                .is_some_and(EnginePlayer::is_ready);
            if !ready && !asset.is_empty() && self.player_attempts.get(&referent) != Some(&asset) {
                self.try_load_player(referent, referent.get(), &asset);
            }
        }
        match method {
            "Play" => {
                let at = optional_number(args, 0)?;
                let action = self
                    .graph
                    .node_mut(referent.get())
                    .and_then(GraphNode::player_mut)
                    .and_then(|player| player.play(at));
                Ok(Some(action_result(action)))
            }
            "Stop" => {
                let at = optional_number(args, 0)?;
                let action = self
                    .graph
                    .node_mut(referent.get())
                    .and_then(GraphNode::player_mut)
                    .and_then(|player| player.stop(at));
                Ok(Some(action_result(action)))
            }
            "Cancel" => {
                let action = match args.first() {
                    None => None,
                    Some(AudioArgument::Value(Variant::Ref(None))) => None,
                    Some(_) => Some(number(args, 0)? as i64),
                };
                let cancelled = self
                    .graph
                    .node_mut(referent.get())
                    .and_then(GraphNode::player_mut)
                    .is_some_and(|player| player.cancel(action));
                Ok(Some(values(vec![AudioValue::Variant(Variant::Bool(
                    cancelled,
                ))])))
            }
            "GetPlaybackState" => {
                let state = self
                    .graph
                    .node(referent.get())
                    .and_then(GraphNode::player)
                    .map_or("Stopped", EnginePlayer::playback_state);
                Ok(Some(values(vec![AudioValue::Variant(Variant::String(
                    state.to_owned(),
                ))])))
            }
            "GetConnectedWires" => {
                let pin = string(args, 0)?;
                Ok(Some(self.connected_wires(referent, &pin)))
            }
            "GetInputPins" => Ok(Some(self.pins(referent, true))),
            "GetOutputPins" => Ok(Some(self.pins(referent, false))),
            _ => Ok(None),
        }
    }

    fn connected_wires(&mut self, referent: Ref, pin: &str) -> AudioResultValue {
        let id = self.ensure_node_ref(referent).unwrap_or(referent.get());
        let wires = self
            .graph
            .connected_wires_for_pin(id, pin)
            .into_iter()
            .filter_map(Ref::new)
            .map(|wire| AudioValue::Variant(Variant::Ref(Some(wire))))
            .collect();
        AudioResultValue::Array(wires)
    }

    fn pins(&mut self, referent: Ref, input: bool) -> AudioResultValue {
        let id = self.ensure_node_ref(referent).unwrap_or(referent.get());
        let pins = if input {
            self.graph.input_pins(id)
        } else {
            self.graph.output_pins(id)
        };
        AudioResultValue::Array(
            pins.iter()
                .map(|pin| AudioValue::Variant(Variant::String((*pin).to_owned())))
                .collect(),
        )
    }

    fn endpoint_method(
        &mut self,
        instance: &Instance,
        method: &str,
        args: &[AudioArgument],
    ) -> Result<Option<AudioResultValue>, AudioServiceError> {
        let referent = instance.referent();
        self.sync_node(instance);
        let id = referent.get();
        match method {
            "GetConnectedWires" => {
                let pin = string(args, 0)?;
                Ok(Some(self.connected_wires(referent, &pin)))
            }
            "GetInputPins" => Ok(Some(self.pins(referent, true))),
            "GetOutputPins" => Ok(Some(self.pins(referent, false))),
            "GetWorldCFrame" => {
                let frame = self.graph.node(id).and_then(|node| {
                    node.emitter()
                        .and_then(|e| e.world_cframe)
                        .or_else(|| node.listener().and_then(|l| l.world_cframe))
                });
                Ok(Some(match frame {
                    Some(frame) => values(vec![AudioValue::Variant(Variant::CFrame(frame))]),
                    None => values(Vec::new()),
                }))
            }
            "GetDistanceAttenuation" => {
                let points = self
                    .graph
                    .node(id)
                    .and_then(|node| {
                        node.emitter()
                            .map(|emitter| emitter.attenuation.distance_curve())
                            .or_else(|| {
                                node.listener()
                                    .map(|listener| listener.attenuation.distance_curve())
                            })
                    })
                    .flatten()
                    .map(|curve| curve.points().to_vec())
                    .unwrap_or_default();
                Ok(Some(values(vec![AudioValue::Curve(points)])))
            }
            "SetDistanceAttenuation" => {
                let pairs = curve(args, 0)?;
                self.set_curve(id, pairs, true)?;
                Ok(Some(nil_result()))
            }
            "GetAngleAttenuation" => {
                let points = self
                    .graph
                    .node(id)
                    .and_then(|node| {
                        node.emitter()
                            .map(|emitter| emitter.attenuation.angle_curve())
                            .or_else(|| {
                                node.listener()
                                    .map(|listener| listener.attenuation.angle_curve())
                            })
                    })
                    .flatten()
                    .map(|curve| curve.points().to_vec())
                    .unwrap_or_default();
                Ok(Some(values(vec![AudioValue::Curve(points)])))
            }
            "SetAngleAttenuation" => {
                let pairs = curve(args, 0)?;
                self.set_curve(id, pairs, false)?;
                Ok(Some(nil_result()))
            }
            "GetAudibilityFor" => {
                let Some(AudioArgument::Value(Variant::Ref(Some(listener)))) = args.first() else {
                    return Err(AudioServiceError::InvalidArgument(
                        "GetAudibilityFor expects an AudioListener".to_owned(),
                    ));
                };
                if let Some(listener_instance) = self.dom.instance(*listener) {
                    self.sync_node(&listener_instance);
                }
                let audibility = self.graph.audibility(id, listener.get());
                Ok(Some(values(vec![AudioValue::Variant(Variant::Float64(
                    f64::from(audibility),
                ))])))
            }
            "GetInteractingListeners" => {
                self.sync_nodes_of_class("AudioListener");
                let group = self
                    .graph
                    .node(id)
                    .and_then(GraphNode::emitter)
                    .map(|emitter| emitter.interaction_group.clone())
                    .unwrap_or_default();
                let listeners: Vec<AudioValue> = self
                    .graph
                    .nodes()
                    .filter(|node| node.class == WirableClass::AudioListener)
                    .filter(|node| {
                        node.listener().is_some_and(|listener| {
                            listener.interaction_group == group && listener.world_cframe.is_some()
                        })
                    })
                    .filter_map(|node| Ref::new(node.id))
                    .map(|referent| AudioValue::Variant(Variant::Ref(Some(referent))))
                    .collect();
                Ok(Some(AudioResultValue::Array(listeners)))
            }
            "GetInteractingEmitters" => {
                self.sync_nodes_of_class("AudioEmitter");
                let group = self
                    .graph
                    .node(id)
                    .and_then(GraphNode::listener)
                    .map(|listener| listener.interaction_group.clone())
                    .unwrap_or_default();
                let emitters: Vec<AudioValue> = self
                    .graph
                    .nodes()
                    .filter(|node| node.class == WirableClass::AudioEmitter)
                    .filter(|node| {
                        node.emitter().is_some_and(|emitter| {
                            emitter.interaction_group == group && emitter.world_cframe.is_some()
                        })
                    })
                    .filter_map(|node| Ref::new(node.id))
                    .map(|referent| AudioValue::Variant(Variant::Ref(Some(referent))))
                    .collect();
                Ok(Some(AudioResultValue::Array(emitters)))
            }
            "Reset" => Ok(Some(nil_result())),
            _ => Ok(None),
        }
    }

    fn set_curve(
        &mut self,
        id: u64,
        pairs: Option<Vec<(f32, f32)>>,
        distance: bool,
    ) -> Result<(), AudioServiceError> {
        let result = if let Some(node) = self.graph.node_mut(id) {
            if let Some(emitter) = node.emitter_mut() {
                if distance {
                    emitter.attenuation.set_distance_curve(pairs.as_deref())
                } else {
                    emitter.attenuation.set_angle_curve(pairs.as_deref())
                }
            } else if let Some(listener) = node.listener_mut() {
                if distance {
                    listener.attenuation.set_distance_curve(pairs.as_deref())
                } else {
                    listener.attenuation.set_angle_curve(pairs.as_deref())
                }
            } else {
                return Err(AudioServiceError::InvalidArgument(
                    "the instance has no attenuation curves".to_owned(),
                ));
            }
        } else {
            return Err(AudioServiceError::MissingInstance);
        };
        result.map_err(|error| AudioServiceError::InvalidArgument(error.to_string()))
    }

    fn sound_service_method(
        &mut self,
        instance: &Instance,
        method: &str,
        args: &[AudioArgument],
    ) -> Result<Option<AudioResultValue>, AudioServiceError> {
        match method {
            "PlayLocalSound" => {
                let Some(AudioArgument::Value(Variant::Ref(Some(sound)))) = args.first() else {
                    return Err(AudioServiceError::InvalidArgument(
                        "PlayLocalSound expects a Sound".to_owned(),
                    ));
                };
                Ok(Some(self.play_local_sound(*sound)?))
            }
            "GetListener" => {
                let raw = self.read_enum(instance, "ListenerType").unwrap_or(0);
                let companion = match self
                    .enum_item_name("ListenerType", raw)
                    .as_deref()
                    .unwrap_or("Camera")
                {
                    "CFrame" => Variant::CFrame(
                        self.read_cframe(instance, "ListenerCFrame")
                            .unwrap_or(CFrame::IDENTITY),
                    ),
                    "ObjectPosition" | "ObjectCFrame" => {
                        Variant::Ref(self.read_ref(instance, "ListenerObject"))
                    }
                    _ => Variant::Ref(None),
                };
                Ok(Some(values(vec![
                    AudioValue::Enum(AudioEnumValue {
                        enumeration: "ListenerType".to_owned(),
                        value: raw,
                    }),
                    AudioValue::Variant(companion),
                ])))
            }
            "SetListener" => {
                let kind = match args.first() {
                    Some(AudioArgument::Value(Variant::Enum(EnumValue(value)))) => *value,
                    Some(AudioArgument::Value(Variant::Float64(value))) => *value as u32,
                    _ => {
                        return Err(AudioServiceError::InvalidArgument(
                            "SetListener expects an Enum.ListenerType".to_owned(),
                        ));
                    }
                };
                let companion = match args.get(1) {
                    Some(AudioArgument::Value(value)) => value.clone(),
                    _ => Variant::Ref(None),
                };
                let name = self
                    .enum_item_name("ListenerType", kind)
                    .unwrap_or_else(|| "Camera".to_owned());
                match name.as_str() {
                    "CFrame" => {
                        if !matches!(companion, Variant::CFrame(_)) {
                            return Err(AudioServiceError::InvalidArgument(
                                "SetListener expects a CFrame for ListenerType.CFrame".to_owned(),
                            ));
                        }
                        self.store(instance, "ListenerCFrame", companion)?;
                    }
                    "ObjectPosition" | "ObjectCFrame" => {
                        let Variant::Ref(Some(referent)) = companion else {
                            return Err(AudioServiceError::InvalidArgument(
                                "SetListener expects an Instance for the object listener types"
                                    .to_owned(),
                            ));
                        };
                        if self.dom.instance(referent).is_none() {
                            return Err(AudioServiceError::MissingInstance);
                        }
                        self.store(instance, "ListenerObject", Variant::Ref(Some(referent)))?;
                    }
                    _ => {
                        // `Camera` has a nil companion per the spec.
                    }
                }
                self.store(instance, "ListenerType", Variant::Enum(EnumValue(kind)))?;
                Ok(Some(nil_result()))
            }
            "GetListenerWorldCFrame" => Ok(Some(values(vec![AudioValue::Variant(
                Variant::CFrame(self.legacy_listener().unwrap_or(CFrame::IDENTITY)),
            )]))),
            "GetMixerTime" => Ok(Some(values(vec![AudioValue::Variant(Variant::Float64(
                self.mixer_time,
            ))]))),
            _ => Ok(None),
        }
    }
}

impl AudioHost {
    /// Probes the graph once per frame for the script stream objects.
    ///
    /// Analyzers meter the signal arriving at their `Input` pin, readers copy
    /// it into their ring buffer, and a recording recorder appends it to its
    /// recording. The tap starts at each player's current playhead and does
    /// not move it, so the block covers the frame about to be advanced.
    fn advance_taps(&mut self, frames: usize) {
        if frames == 0 {
            return;
        }
        let updates: Vec<TapUpdate> = {
            let mut tap = GraphTap::new(&self.graph, SAMPLE_RATE as f32);
            for (referent, buffer) in &self.assets {
                tap.add_source(referent.get(), buffer.as_ref());
            }
            for (referent, stream) in &self.streams {
                if self.is_class(*referent, "AudioStreamWriter") {
                    tap.add_source(referent.get(), &stream.ring);
                }
            }
            let mut updates = Vec::new();
            if !self.server {
                for referent in self.analyzers.keys() {
                    if !self.in_model(*referent) {
                        continue;
                    }
                    tap.set_channels(1);
                    updates.push(TapUpdate::Analyzer(
                        *referent,
                        tap.probe_input_mono(referent.get(), "Input", frames),
                    ));
                }
                for (referent, recorder) in &self.recorders {
                    if !recorder.recording || !self.in_model(*referent) {
                        continue;
                    }
                    tap.set_channels(recorder.layout.channel_count());
                    updates.push(TapUpdate::Recorder(
                        *referent,
                        tap.probe_input(referent.get(), "Input", frames),
                    ));
                }
            }
            for (referent, stream) in &self.streams {
                if !self.is_class(*referent, "AudioStreamReader") || !self.in_model(*referent) {
                    continue;
                }
                tap.set_channels(stream.layout.channel_count());
                updates.push(TapUpdate::Reader(
                    *referent,
                    tap.probe_input(referent.get(), "Input", frames),
                ));
            }
            updates
        };
        for update in updates {
            match update {
                TapUpdate::Analyzer(referent, samples) => {
                    if let Some(state) = self.analyzers.get_mut(&referent) {
                        state.spectrum.push(&samples);
                    }
                }
                TapUpdate::Reader(referent, samples) => {
                    if let Some(state) = self.streams.get_mut(&referent) {
                        state.ring.write(&samples);
                    }
                }
                TapUpdate::Recorder(referent, samples) => {
                    if let Some(state) = self.recorders.get_mut(&referent) {
                        let channels = state.layout.channel_count();
                        let limit =
                            (RECORDER_LIMIT_SECONDS * f64::from(SAMPLE_RATE)) as usize * channels;
                        let room = limit.saturating_sub(state.samples.len());
                        let take = room.min(samples.len());
                        state.samples.extend_from_slice(&samples[..take]);
                        if state.samples.len() >= limit {
                            state.recording = false;
                        }
                    }
                }
            }
        }
    }

    /// Whether `referent` names an instance of `class`.
    fn is_class(&self, referent: Ref, class: &str) -> bool {
        self.dom
            .instance(referent)
            .is_some_and(|instance| instance.class_name() == class)
    }

    /// Whether `referent` is a descendant of the `DataModel`.
    fn in_model(&self, referent: Ref) -> bool {
        self.dom
            .instance(referent)
            .is_some_and(|instance| instance.is_descendant_of(&self.dom.root()))
    }

    // -- Script stream, metering and media methods ------------------------

    /// `AudioAnalyzer:GetSpectrum`.
    fn analyzer_method(
        &mut self,
        instance: &Instance,
        method: &str,
        _args: &[AudioArgument],
    ) -> Result<Option<AudioResultValue>, AudioServiceError> {
        if method != "GetSpectrum" {
            return Ok(None);
        }
        let referent = instance.referent();
        self.sync_analyzer(instance);
        let enabled = self.read_bool(instance, "SpectrumEnabled", true);
        let refused = self.server
            || !enabled
            || self.upstream_reaches(referent.get(), WirableClass::AudioDeviceInput);
        if refused {
            return Ok(Some(AudioResultValue::Array(Vec::new())));
        }
        let bins = self
            .analyzers
            .get(&referent)
            .map(|state| state.spectrum.spectrum().to_vec())
            .unwrap_or_default()
            .into_iter()
            .map(|value| AudioValue::Variant(Variant::Float32(value)))
            .collect();
        Ok(Some(AudioResultValue::Array(bins)))
    }

    /// `AudioDeviceInput:GetUserIdAccessList` and
    /// `AudioDeviceInput:SetUserIdAccessList`.
    fn device_input_method(
        &mut self,
        instance: &Instance,
        method: &str,
        args: &[AudioArgument],
    ) -> Result<Option<AudioResultValue>, AudioServiceError> {
        let referent = instance.referent();
        match method {
            "GetUserIdAccessList" => {
                let list = self
                    .access_lists
                    .get(&referent)
                    .map(|list| {
                        list.iter()
                            .map(|id| AudioValue::Variant(Variant::Int64(*id)))
                            .collect()
                    })
                    .unwrap_or_default();
                Ok(Some(AudioResultValue::Array(list)))
            }
            "SetUserIdAccessList" => {
                let Some(AudioArgument::Array(values)) = args.first() else {
                    return Err(AudioServiceError::InvalidArgument(
                        "SetUserIdAccessList expects an array of user ids".to_owned(),
                    ));
                };
                let mut list = Vec::with_capacity(values.len());
                for value in values {
                    let id = match value {
                        Variant::Int64(value) => *value,
                        Variant::Int32(value) => i64::from(*value),
                        Variant::Float64(value)
                            if value.is_finite()
                                && value.fract() == 0.0
                                && *value >= 0.0
                                && *value <= i64::MAX as f64 =>
                        {
                            *value as i64
                        }
                        _ => {
                            return Err(AudioServiceError::InvalidArgument(
                                "SetUserIdAccessList expects whole non-negative user ids"
                                    .to_owned(),
                            ));
                        }
                    };
                    if !list.contains(&id) {
                        list.push(id);
                    }
                }
                self.access_lists.insert(referent, list);
                Ok(Some(nil_result()))
            }
            _ => Ok(None),
        }
    }

    /// `AudioFilter:GetGainAt`.
    fn filter_method(
        &mut self,
        instance: &Instance,
        method: &str,
        args: &[AudioArgument],
    ) -> Result<Option<AudioResultValue>, AudioServiceError> {
        if method != "GetGainAt" {
            return Ok(None);
        }
        let frequency = number(args, 0)?;
        if !frequency.is_finite() || frequency < 0.0 {
            return Err(AudioServiceError::InvalidArgument(
                "GetGainAt expects a frequency of at least 0 Hz".to_owned(),
            ));
        }
        self.sync_node(instance);
        let params = self.filter_params(instance);
        let gain = params.gain_at_db(frequency as f32, SAMPLE_RATE as f32);
        Ok(Some(values(vec![AudioValue::Variant(Variant::Float32(
            gain,
        ))])))
    }

    /// `AudioRecorder` recording control.
    fn recorder_method(
        &mut self,
        instance: &Instance,
        method: &str,
        _args: &[AudioArgument],
    ) -> Result<Option<AudioResultValue>, AudioServiceError> {
        let referent = instance.referent();
        self.sync_recorder(instance);
        let limit_samples = || (RECORDER_LIMIT_SECONDS * f64::from(SAMPLE_RATE)) as usize;
        match method {
            "CanRecordAsync" => {
                let can = match self.recorders.get(&referent) {
                    Some(state) => {
                        state.samples.len() / state.layout.channel_count() < limit_samples()
                    }
                    None => true,
                };
                Ok(Some(values(vec![AudioValue::Variant(Variant::Bool(can))])))
            }
            "Clear" => {
                if let Some(state) = self.recorders.get_mut(&referent) {
                    state.samples.clear();
                    state.recording = false;
                }
                Ok(Some(nil_result()))
            }
            "Stop" => {
                if let Some(state) = self.recorders.get_mut(&referent) {
                    state.recording = false;
                }
                Ok(Some(nil_result()))
            }
            "RecordAsync" => {
                let Some(state) = self.recorders.get_mut(&referent) else {
                    return Err(AudioServiceError::MissingInstance);
                };
                if state.recording {
                    return Err(AudioServiceError::InvalidArgument(
                        "AudioRecorder:RecordAsync is already recording".to_owned(),
                    ));
                }
                if state.samples.len() / state.layout.channel_count() >= limit_samples() {
                    return Err(AudioServiceError::InvalidArgument(
                        "AudioRecorder:RecordAsync cannot start: the recording reached its \
                         60 second limit; call Clear first"
                            .to_owned(),
                    ));
                }
                state.recording = true;
                Ok(Some(nil_result()))
            }
            "GetTemporaryContent" => {
                let uri = format!("{RECORDER_CONTENT_PREFIX}{}", referent.get());
                Ok(Some(values(vec![AudioValue::Variant(Variant::Content(
                    rbx_variant::Content::Uri(uri),
                ))])))
            }
            "GetUnrecordableInstancesAsync" => {
                self.sync_node(instance);
                let unrecordable = self
                    .unrecordable_instances(referent.get())
                    .into_iter()
                    .map(|id| AudioValue::Variant(Variant::Ref(Ref::new(id))))
                    .collect();
                Ok(Some(AudioResultValue::Array(unrecordable)))
            }
            _ => Ok(None),
        }
    }

    /// The `AudioDeviceInput` nodes upstream of a recorder's `Input` pin.
    fn unrecordable_instances(&self, recorder: u64) -> Vec<u64> {
        let mut found = Vec::new();
        let mut seen = BTreeSet::new();
        let mut stack = vec![recorder];
        while let Some(current) = stack.pop() {
            if !seen.insert(current) {
                continue;
            }
            for binding in self.graph.connected_bindings().values() {
                if binding.target != current {
                    continue;
                }
                if self
                    .graph
                    .node(binding.source)
                    .is_some_and(|node| node.class == WirableClass::AudioDeviceInput)
                {
                    found.push(binding.source);
                }
                stack.push(binding.source);
            }
        }
        found
    }

    /// `AudioStreamReader:Read`/`Peek` and `AudioStreamWriter:Write`/`Space`.
    fn stream_method(
        &mut self,
        instance: &Instance,
        method: &str,
        args: &[AudioArgument],
        reader: bool,
    ) -> Result<Option<AudioResultValue>, AudioServiceError> {
        let referent = instance.referent();
        self.sync_stream(instance);
        let Some(state) = self.streams.get_mut(&referent) else {
            return Err(AudioServiceError::MissingInstance);
        };
        let layout = state.layout;
        let channels = layout.channel_count();
        match (method, reader) {
            ("Space", false) => Ok(Some(values(vec![AudioValue::Variant(Variant::Int64(
                state.ring.space() as i64,
            ))]))),
            ("Read", true) | ("Peek", true) => {
                let Some(AudioArgument::Buffers(columns)) = args.first() else {
                    return Err(AudioServiceError::InvalidArgument(
                        "Read and Peek expect an array of buffers".to_owned(),
                    ));
                };
                if columns.len() != channels {
                    return Err(AudioServiceError::InvalidArgument(format!(
                        "AudioStreamReader:{method} expects {channels} buffers for its \
                         {layout:?} layout, got {}",
                        columns.len()
                    )));
                }
                let frames = columns.iter().map(Vec::len).min().unwrap_or(0);
                let mut interleaved = vec![0.0f32; frames * channels];
                let moved = if method == "Read" {
                    state.ring.read(&mut interleaved)
                } else {
                    state.ring.peek(&mut interleaved)
                };
                let mut output = Vec::with_capacity(channels);
                for channel in 0..channels {
                    output.push(
                        (0..moved)
                            .map(|frame| interleaved[frame * channels + channel])
                            .collect(),
                    );
                }
                Ok(Some(AudioResultValue::Buffers {
                    frames: moved,
                    channels: output,
                }))
            }
            ("Write", false) => {
                let Some(AudioArgument::Buffers(columns)) = args.first() else {
                    return Err(AudioServiceError::InvalidArgument(
                        "Write expects an array of buffers".to_owned(),
                    ));
                };
                if columns.len() != channels {
                    return Err(AudioServiceError::InvalidArgument(format!(
                        "AudioStreamWriter:Write expects {channels} buffers for its {layout:?} \
                         layout, got {}",
                        columns.len()
                    )));
                }
                let frames = columns.iter().map(Vec::len).min().unwrap_or(0);
                let mut interleaved = Vec::with_capacity(frames * channels);
                for frame in 0..frames {
                    for column in columns {
                        let sample = column[frame];
                        if !sample.is_finite() {
                            return Err(AudioServiceError::InvalidArgument(
                                "stream samples must be finite".to_owned(),
                            ));
                        }
                        interleaved.push(sample);
                    }
                }
                let written = state.ring.write(&interleaved);
                Ok(Some(AudioResultValue::Buffers {
                    frames: written,
                    channels: Vec::new(),
                }))
            }
            _ => Ok(None),
        }
    }

    /// `AudioTextToSpeech`: the player surface plus the speech-only members.
    fn text_to_speech_method(
        &mut self,
        instance: &Instance,
        method: &str,
        args: &[AudioArgument],
    ) -> Result<Option<AudioResultValue>, AudioServiceError> {
        let player = self.player_method(instance, method, args)?;
        if player.is_some() {
            return Ok(player);
        }
        match method {
            "Pause" => {
                self.sync_node(instance);
                if let Some(player) = self
                    .graph
                    .node_mut(instance.referent().get())
                    .and_then(GraphNode::player_mut)
                {
                    // `Pause` keeps `TimePosition` and stops the playhead.
                    player.stop(None);
                }
                Ok(Some(nil_result()))
            }
            "Unload" => {
                self.sync_node(instance);
                if let Some(player) = self
                    .graph
                    .node_mut(instance.referent().get())
                    .and_then(GraphNode::player_mut)
                {
                    player.unload();
                }
                self.store(instance, "TimePosition", Variant::Float64(0.0))?;
                Ok(Some(nil_result()))
            }
            "LoadAsync" => Err(unavailable(
                "AudioTextToSpeech",
                "LoadAsync",
                "this host has no text-to-speech synthesiser; speech audio is generated by \
                 Roblox's speech service",
            )),
            "GetWaveformAsync" => {
                match args.first() {
                    Some(AudioArgument::Value(Variant::NumberRange(_))) => {}
                    _ => {
                        return Err(AudioServiceError::InvalidArgument(
                            "GetWaveformAsync expects a NumberRange time range".to_owned(),
                        ));
                    }
                }
                if number(args, 1)? < 1.0 {
                    return Err(AudioServiceError::InvalidArgument(
                        "GetWaveformAsync expects at least one sample".to_owned(),
                    ));
                }
                Err(unavailable(
                    "AudioTextToSpeech",
                    "GetWaveformAsync",
                    "this host has no text-to-speech synthesiser; there is no generated \
                     waveform to sample",
                ))
            }
            _ => Ok(None),
        }
    }

    /// `RealtimeMedia`: connection control, with the transport unavailable.
    fn realtime_media_method(
        &mut self,
        instance: &Instance,
        method: &str,
        args: &[AudioArgument],
    ) -> Result<Option<AudioResultValue>, AudioServiceError> {
        match method {
            "ConnectAsync" => {
                let _ = string(args, 0)?;
                if !matches!(args.get(1), Some(AudioArgument::Array(_))) {
                    return Err(AudioServiceError::InvalidArgument(
                        "ConnectAsync expects a connection-parameters table".to_owned(),
                    ));
                }
                let _ = instance;
                Err(unavailable(
                    "RealtimeMedia",
                    "ConnectAsync",
                    "this host has no realtime media transport",
                ))
            }
            "SendMessage" => {
                let _ = string(args, 0)?;
                let binary = match args.get(1) {
                    Some(AudioArgument::Value(Variant::Bool(value))) => *value,
                    _ => {
                        return Err(AudioServiceError::InvalidArgument(
                            "SendMessage expects a binary flag".to_owned(),
                        ));
                    }
                };
                let _ = binary;
                Err(unavailable(
                    "RealtimeMedia",
                    "SendMessage",
                    "this host has no realtime media transport",
                ))
            }
            // A client that never connected has nothing to disconnect; the
            // documented `Disconnected(expected, reason)` event only follows a
            // real connection.
            "Disconnect" => Ok(Some(nil_result())),
            _ => Ok(None),
        }
    }

    /// `VideoPlayer`: state and validation, with decoding unavailable.
    fn video_player_method(
        &mut self,
        instance: &Instance,
        method: &str,
        _args: &[AudioArgument],
    ) -> Result<Option<AudioResultValue>, AudioServiceError> {
        match method {
            "Play" => Err(unavailable(
                "VideoPlayer",
                "Play",
                "this host has no video decoder; VideoContent cannot be decoded or rendered",
            )),
            "LoadAsync" => Err(unavailable(
                "VideoPlayer",
                "LoadAsync",
                "this host has no video decoder; VideoContent cannot be decoded or rendered",
            )),
            // Nothing is decoding, so pausing keeps the stored position and
            // `IsPlaying` stays false.
            "Pause" => {
                self.sync_node(instance);
                Ok(Some(nil_result()))
            }
            "Unload" => {
                self.store(instance, "TimePosition", Variant::Float64(0.0))?;
                Ok(Some(nil_result()))
            }
            _ => Ok(None),
        }
    }

    /// `VideoFrame:Play`/`Pause`: sets `Playing`, the documented effect.
    fn video_frame_method(
        &mut self,
        instance: &Instance,
        method: &str,
        _args: &[AudioArgument],
    ) -> Result<Option<AudioResultValue>, AudioServiceError> {
        let playing = match method {
            "Play" => true,
            "Pause" => false,
            _ => return Ok(None),
        };
        self.store(instance, "Playing", Variant::Bool(playing))?;
        Ok(Some(nil_result()))
    }

    /// `VideoSampler:GetSamplesAtTimesAsync`.
    fn video_sampler_method(
        &mut self,
        instance: &Instance,
        method: &str,
        args: &[AudioArgument],
    ) -> Result<Option<AudioResultValue>, AudioServiceError> {
        if method != "GetSamplesAtTimesAsync" {
            return Ok(None);
        }
        let Some(AudioArgument::Array(times)) = args.first() else {
            return Err(AudioServiceError::InvalidArgument(
                "GetSamplesAtTimesAsync expects an array of timestamps".to_owned(),
            ));
        };
        for time in times {
            let time = f64_value(time)?;
            if !time.is_finite() || time < 0.0 {
                return Err(AudioServiceError::InvalidArgument(
                    "GetSamplesAtTimesAsync timestamps must be finite and at least 0".to_owned(),
                ));
            }
        }
        let _ = instance;
        Err(unavailable(
            "VideoSampler",
            "GetSamplesAtTimesAsync",
            "this host has no video decoder; frames cannot be sampled",
        ))
    }
}

impl AudioService for AudioHost {
    fn advance(&mut self, seconds: f64) {
        let delta = if seconds.is_finite() && seconds > 0.0 {
            seconds
        } else {
            0.0
        };
        self.mixer_time += delta;
        self.sync();
        self.sync_detached_preloads();
        self.refresh_spatial(delta);
        if delta == 0.0 {
            return;
        }
        for (referent, state) in &mut self.sounds {
            state.sound.advance(delta);
            for event in state.sound.take_events() {
                self.events.push(AudioEvent::Sound {
                    sound: *referent,
                    event: map_sound_event(event),
                });
            }
        }
        for local in &mut self.local_sounds {
            local.sound.advance(delta);
            local.sound.take_events();
        }
        let frames = (delta * f64::from(SAMPLE_RATE)).round() as usize;
        self.advance_taps(frames);
        let player_ids: Vec<u64> = self
            .graph
            .nodes()
            .filter(|node| {
                matches!(
                    node.class,
                    WirableClass::AudioPlayer | WirableClass::AudioTextToSpeech
                )
            })
            .map(|node| node.id)
            .collect();
        for id in player_ids {
            let Some(player) = self.graph.node_mut(id).and_then(GraphNode::player_mut) else {
                continue;
            };
            player.advance(self.mixer_time, delta);
            for event in player.take_events() {
                let Some(referent) = Ref::new(id) else {
                    continue;
                };
                let event = match event {
                    EnginePlayerEvent::Ended => HostPlayerEvent::Ended,
                    EnginePlayerEvent::Looped => HostPlayerEvent::Looped,
                };
                self.events.push(AudioEvent::Player {
                    player: referent,
                    event,
                });
            }
        }
        self.local_sounds.retain(|local| local.sound.is_playing());
    }

    fn take_events(&mut self) -> Vec<AudioEvent> {
        std::mem::take(&mut self.events)
    }

    fn has_method(&self, instance: Ref, method: &str) -> bool {
        let Some(instance) = self.dom.instance(instance) else {
            return false;
        };
        let class = instance.class_name();
        match class {
            "Sound" => matches!(method, "Play" | "Stop" | "Pause" | "Resume"),
            "SoundService" => matches!(
                method,
                "PlayLocalSound"
                    | "GetListener"
                    | "SetListener"
                    | "GetListenerWorldCFrame"
                    | "GetMixerTime"
            ),
            "AudioPlayer" => matches!(
                method,
                "Play"
                    | "Stop"
                    | "Cancel"
                    | "GetPlaybackState"
                    | "GetConnectedWires"
                    | "GetInputPins"
                    | "GetOutputPins"
            ),
            "AudioTextToSpeech" => matches!(
                method,
                "Play"
                    | "Stop"
                    | "Cancel"
                    | "Pause"
                    | "Unload"
                    | "LoadAsync"
                    | "GetWaveformAsync"
                    | "GetPlaybackState"
                    | "GetConnectedWires"
                    | "GetInputPins"
                    | "GetOutputPins"
            ),
            "AudioAnalyzer" => matches!(
                method,
                "GetSpectrum" | "GetConnectedWires" | "GetInputPins" | "GetOutputPins"
            ),
            "AudioDeviceInput" => matches!(
                method,
                "GetUserIdAccessList"
                    | "SetUserIdAccessList"
                    | "GetConnectedWires"
                    | "GetInputPins"
                    | "GetOutputPins"
            ),
            "AudioFilter" => matches!(
                method,
                "GetGainAt" | "GetConnectedWires" | "GetInputPins" | "GetOutputPins"
            ),
            "AudioRecorder" => matches!(
                method,
                "CanRecordAsync"
                    | "Clear"
                    | "GetTemporaryContent"
                    | "GetUnrecordableInstancesAsync"
                    | "RecordAsync"
                    | "Stop"
                    | "GetConnectedWires"
                    | "GetInputPins"
                    | "GetOutputPins"
            ),
            "AudioStreamReader" => matches!(
                method,
                "Peek" | "Read" | "GetConnectedWires" | "GetInputPins" | "GetOutputPins"
            ),
            "AudioStreamWriter" => matches!(
                method,
                "Space" | "Write" | "GetConnectedWires" | "GetInputPins" | "GetOutputPins"
            ),
            "RealtimeMedia" => matches!(
                method,
                "ConnectAsync"
                    | "Disconnect"
                    | "SendMessage"
                    | "GetConnectedWires"
                    | "GetInputPins"
                    | "GetOutputPins"
            ),
            "VideoPlayer" => matches!(
                method,
                "LoadAsync"
                    | "Pause"
                    | "Play"
                    | "Unload"
                    | "GetConnectedWires"
                    | "GetInputPins"
                    | "GetOutputPins"
            ),
            "VideoFrame" => matches!(method, "Play" | "Pause"),
            "VideoSampler" => method == "GetSamplesAtTimesAsync",
            "AudioEmitter" => matches!(
                method,
                "GetAudibilityFor"
                    | "GetInteractingListeners"
                    | "GetWorldCFrame"
                    | "GetDistanceAttenuation"
                    | "SetDistanceAttenuation"
                    | "GetAngleAttenuation"
                    | "SetAngleAttenuation"
                    | "GetConnectedWires"
                    | "GetInputPins"
                    | "GetOutputPins"
            ),
            "AudioListener" => matches!(
                method,
                "GetInteractingEmitters"
                    | "GetWorldCFrame"
                    | "GetDistanceAttenuation"
                    | "SetDistanceAttenuation"
                    | "GetAngleAttenuation"
                    | "SetAngleAttenuation"
                    | "GetAudibilityFor"
                    | "GetConnectedWires"
                    | "GetInputPins"
                    | "GetOutputPins"
                    | "Reset"
            ),
            "Wire" => method == "RenameToDefault",
            _ => {
                wirable_class(class).is_some()
                    && matches!(
                        method,
                        "GetConnectedWires" | "GetInputPins" | "GetOutputPins"
                    )
            }
        }
    }

    fn property(&mut self, instance: Ref, property: &str) -> Option<Variant> {
        let instance = self.dom.instance(instance)?;
        let referent = instance.referent();
        match instance.class_name() {
            "Sound" => self.sound_property(&instance, property),
            "AudioPlayer" | "AudioTextToSpeech" => self.player_property(&instance, property),
            "AudioAnalyzer" => {
                if !matches!(property, "PeakLevel" | "RmsLevel") {
                    return None;
                }
                self.sync_analyzer(&instance);
                let (peak, rms) = match self.analyzers.get(&referent) {
                    Some(state) if !self.server => (state.spectrum.peak(), state.spectrum.rms()),
                    _ => (0.0, 0.0),
                };
                Some(Variant::Float32(if property == "PeakLevel" {
                    peak
                } else {
                    rms
                }))
            }
            "AudioStreamReader" | "AudioStreamWriter" => match property {
                "SampleRate" => Some(Variant::Int32(SAMPLE_RATE as i32)),
                // `Enum.AudioSampleFormat.Float32`.
                "SampleFormat" => Some(Variant::Enum(EnumValue(1))),
                _ => None,
            },
            "AudioRecorder" => {
                self.sync_recorder(&instance);
                let state = self.recorders.get(&referent);
                match property {
                    "IsRecording" => {
                        Some(Variant::Bool(state.is_some_and(|state| state.recording)))
                    }
                    "TimeLength" => {
                        let frames = state.map_or(0, |state| {
                            state.samples.len() / state.layout.channel_count()
                        });
                        Some(Variant::Float64(frames as f64 / f64::from(SAMPLE_RATE)))
                    }
                    _ => None,
                }
            }
            "VideoPlayer" | "VideoFrame" => match property {
                "IsLoaded" | "IsPlaying" => Some(Variant::Bool(false)),
                "TimeLength" => Some(Variant::Float64(0.0)),
                "Resolution" => Some(Variant::Vector2(rbx_math::Vector2::new(0.0, 0.0))),
                _ => None,
            },
            "VideoSampler" => match property {
                "TimeLength" => Some(Variant::Float64(0.0)),
                _ => None,
            },
            "RealtimeMedia" => match property {
                "IsConnected" | "AudioInputActive" | "IsConnectionWeak" => {
                    Some(Variant::Bool(false))
                }
                _ => None,
            },
            "Wire" => {
                if property != "Connected" {
                    return None;
                }
                self.ensure_wire(&instance);
                Some(Variant::Bool(
                    self.graph.wire_connected(instance.referent().get()),
                ))
            }
            _ => None,
        }
    }

    fn write_property(
        &mut self,
        instance: Ref,
        property: &str,
        value: &Variant,
    ) -> Result<bool, AudioServiceError> {
        let Some(instance) = self.dom.instance(instance) else {
            return Err(AudioServiceError::MissingInstance);
        };
        let class = instance.class_name();
        if matches!(
            (class, property),
            ("Sound", "SoundId" | "AudioContent")
                | (
                    "AudioPlayer" | "AudioTextToSpeech",
                    "Asset" | "AudioContent"
                )
        ) && !instance.is_descendant_of(&self.dom.root())
        {
            // An unparented instance stores the reference without starting a
            // request; `PreloadAsync` may load it later, so keep its ref.
            self.detached_audio.insert(instance.referent());
        }
        match (class, property) {
            // `AudioTextToSpeech` narrows the player ranges: `Volume` is
            // 0..3, `Speed` 0.5..2, `Pitch` -12..12 semitones and
            // `PlaybackSpeed` 0..20. `Text` is limited to 300 characters.
            ("AudioTextToSpeech", "Volume") => {
                let volume = f32_value(value)?.clamp(0.0, 3.0);
                self.store(&instance, property, Variant::Float32(volume))?;
                Ok(true)
            }
            ("AudioTextToSpeech", "Speed") => {
                let speed = f32_value(value)?.clamp(0.5, 2.0);
                self.store(&instance, property, Variant::Float32(speed))?;
                Ok(true)
            }
            ("AudioTextToSpeech", "Pitch") => {
                let pitch = f32_value(value)?.clamp(-12.0, 12.0);
                self.store(&instance, property, Variant::Float32(pitch))?;
                Ok(true)
            }
            ("AudioTextToSpeech", "PlaybackSpeed") => {
                let speed = f64_value(value)?;
                if speed.is_nan() {
                    return Err(AudioServiceError::NotANumber);
                }
                self.store(
                    &instance,
                    property,
                    Variant::Float64(speed.clamp(0.0, 20.0)),
                )?;
                Ok(true)
            }
            ("AudioTextToSpeech", "Text") => {
                let Variant::String(text) = value else {
                    return Err(AudioServiceError::InvalidArgument(
                        "Text must be a string".to_owned(),
                    ));
                };
                if text.chars().count() > 300 {
                    return Err(AudioServiceError::InvalidArgument(
                        "AudioTextToSpeech.Text is limited to 300 characters".to_owned(),
                    ));
                }
                self.store(&instance, property, Variant::String(text.clone()))?;
                Ok(true)
            }
            ("VideoFrame", "Volume") => {
                let volume = f32_value(value)?.clamp(0.0, 100.0);
                self.store(&instance, property, Variant::Float32(volume))?;
                Ok(true)
            }
            ("VideoPlayer", "Volume") => {
                let volume = f32_value(value)?.clamp(0.0, 3.0);
                self.store(&instance, property, Variant::Float32(volume))?;
                Ok(true)
            }
            ("VideoPlayer" | "VideoFrame", "TimePosition") => {
                let position = f64_value(value)?;
                if position.is_nan() {
                    return Err(AudioServiceError::NotANumber);
                }
                self.store(&instance, property, Variant::Float64(position.max(0.0)))?;
                Ok(true)
            }
            ("Sound", "Playing") => {
                let playing = bool_value(value)?;
                self.ensure_sound(&instance);
                if let Some(state) = self.sounds.get_mut(&instance.referent()) {
                    state.sound.set_playing(playing);
                }
                Ok(true)
            }
            ("Sound", "TimePosition") => {
                let position = f64_value(value)?;
                if position.is_nan() {
                    return Err(AudioServiceError::NotANumber);
                }
                self.ensure_sound(&instance);
                if let Some(state) = self.sounds.get_mut(&instance.referent()) {
                    state
                        .sound
                        .set_time_position(position)
                        .map_err(|_| AudioServiceError::NotANumber)?;
                }
                Ok(true)
            }
            ("Sound", "Volume") => {
                let volume = f32_value(value)?.clamp(0.0, 10.0);
                self.store(&instance, property, Variant::Float32(volume))?;
                Ok(true)
            }
            ("Sound", "PlaybackSpeed") => {
                let speed = f32_value(value)?.clamp(0.0, 20.0);
                self.store(&instance, property, Variant::Float32(speed))?;
                Ok(true)
            }
            ("Sound", "RollOffMinDistance" | "RollOffMaxDistance") => {
                let distance = f32_value(value)?.max(0.0);
                self.store(&instance, property, Variant::Float32(distance))?;
                Ok(true)
            }
            ("SoundGroup", "Volume") => {
                let volume = f32_value(value)?.clamp(0.0, 10.0);
                self.store(&instance, property, Variant::Float32(volume))?;
                Ok(true)
            }
            ("AudioPlayer" | "AudioTextToSpeech", "TimePosition") => {
                let position = f64_value(value)?;
                if position.is_nan() {
                    return Err(AudioServiceError::NotANumber);
                }
                self.sync_node(&instance);
                if let Some(player) = self
                    .graph
                    .node_mut(instance.referent().get())
                    .and_then(GraphNode::player_mut)
                {
                    player
                        .set_time_position(position)
                        .map_err(|_| AudioServiceError::NotANumber)?;
                }
                Ok(true)
            }
            ("AudioPlayer", "Volume") => {
                let volume = f32_value(value)?.clamp(0.0, 10.0);
                self.store(&instance, property, Variant::Float32(volume))?;
                Ok(true)
            }
            ("AudioPlayer", "PlaybackSpeed") => {
                let speed = f64_value(value)?.clamp(0.0, 20.0);
                self.store(&instance, property, Variant::Float64(speed))?;
                Ok(true)
            }
            ("AudioFader", "Volume") => {
                let volume = f32_value(value)?.clamp(0.0, 10.0);
                self.store(&instance, property, Variant::Float32(volume))?;
                Ok(true)
            }
            ("AudioDeviceInput", "Volume") => {
                let volume = f32_value(value)?.clamp(0.0, 3.0);
                self.store(&instance, property, Variant::Float32(volume))?;
                Ok(true)
            }
            (
                "Wire",
                "SourceInstance" | "SourceName" | "TargetInstance" | "TargetName" | "Parent",
            ) => {
                self.store(&instance, property, value.clone())?;
                self.sync_wire(&instance);
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    fn call(
        &mut self,
        instance: Ref,
        method: &str,
        args: &[AudioArgument],
    ) -> Result<Option<AudioResultValue>, AudioServiceError> {
        let Some(instance) = self.dom.instance(instance) else {
            return Err(AudioServiceError::MissingInstance);
        };
        // Every wirable class shares the pin queries, whichever class-specific
        // dispatch the member name would otherwise take.
        if matches!(
            method,
            "GetConnectedWires" | "GetInputPins" | "GetOutputPins"
        ) && wirable_class(instance.class_name()).is_some()
        {
            return self.endpoint_method(&instance, method, args);
        }
        match instance.class_name() {
            "Sound" => Ok(self.sound_method(&instance, method)),
            "SoundService" => self.sound_service_method(&instance, method, args),
            "AudioPlayer" => self.player_method(&instance, method, args),
            "AudioTextToSpeech" => self.text_to_speech_method(&instance, method, args),
            "AudioAnalyzer" => self.analyzer_method(&instance, method, args),
            "AudioDeviceInput" => self.device_input_method(&instance, method, args),
            "AudioFilter" => self.filter_method(&instance, method, args),
            "AudioRecorder" => self.recorder_method(&instance, method, args),
            "AudioStreamReader" => self.stream_method(&instance, method, args, true),
            "AudioStreamWriter" => self.stream_method(&instance, method, args, false),
            "RealtimeMedia" => self.realtime_media_method(&instance, method, args),
            "VideoPlayer" => self.video_player_method(&instance, method, args),
            "VideoFrame" => self.video_frame_method(&instance, method, args),
            "VideoSampler" => self.video_sampler_method(&instance, method, args),
            "Wire" => {
                if method != "RenameToDefault" {
                    return Ok(None);
                }
                self.ensure_wire(&instance);
                let id = instance.referent().get();
                self.graph.rename_wire_to_default(id);
                self.store(
                    &instance,
                    "SourceName",
                    Variant::String("Output".to_owned()),
                )?;
                self.store(&instance, "TargetName", Variant::String("Input".to_owned()))?;
                Ok(Some(nil_result()))
            }
            "AudioEmitter" | "AudioListener" => self.endpoint_method(&instance, method, args),
            class => {
                if wirable_class(class).is_some()
                    && matches!(
                        method,
                        "GetConnectedWires" | "GetInputPins" | "GetOutputPins"
                    )
                {
                    self.endpoint_method(&instance, method, args)
                } else {
                    Ok(None)
                }
            }
        }
    }
}

/// One sound's position-dependent state for the current legacy listener.
#[derive(Debug, Clone, Copy)]
struct SoundSpatial {
    positional: bool,
    emitter: Option<Vector3>,
    distance: Option<f32>,
    left: f32,
    right: f32,
    scale: f32,
}

impl SoundSpatial {
    /// The distance rolloff gain for a sound's current distance.
    fn rolloff_gain(&self, sound: &EngineSound) -> f32 {
        if !self.positional {
            return 1.0;
        }
        match self.distance {
            Some(distance) => sound.roll_off_gain(distance, self.scale),
            None => 0.0,
        }
    }
}

/// Applies the master volume and the device clamp to a finished mix.
fn apply_output_volume(output: &mut [f32], master_volume: f32) {
    let volume = if master_volume.is_finite() {
        master_volume.clamp(0.0, 1.0)
    } else {
        1.0
    };
    for sample in output {
        *sample = if sample.is_finite() {
            (*sample * volume).clamp(-1.0, 1.0)
        } else {
            0.0
        };
    }
}

fn mix_legacy_sound(
    output: &mut [f32],
    sound: &EngineSound,
    buffer: &SampleBuffer,
    effects: &[LegacyEffect],
    groups: &SoundGroups,
    group: Option<Ref>,
    mix: VoiceMix,
) {
    let offset = sound.time_position() * f64::from(buffer.sample_rate());
    let source = OffsetSource {
        source: buffer,
        offset,
    };
    let options = LegacyVoiceOptions {
        start_group: group.map(Ref::get),
        rolloff_gain: mix.rolloff,
        doppler: mix.doppler,
        output_sample_rate: SAMPLE_RATE as f32,
        output_channels: CHANNELS,
    };
    let mut voice = LegacyVoice::for_sound(&source, sound, effects, groups, options);
    voice.mix_into(output);
}

/// The per-frame rolloff and Doppler gains of one legacy voice.
#[derive(Debug, Clone, Copy)]
struct VoiceMix {
    /// The distance rolloff gain.
    rolloff: f32,
    /// The Doppler pitch multiplier.
    doppler: f32,
}

/// The per-frame gains applied to one legacy voice in a stereo render.
#[derive(Debug, Clone, Copy)]
struct VoiceGains {
    /// The distance rolloff gain.
    rolloff: f32,
    /// The constant-power left pan gain.
    left: f32,
    /// The constant-power right pan gain.
    right: f32,
    /// The Doppler pitch multiplier.
    doppler: f32,
}

/// Mixes one legacy voice into an interleaved stereo buffer with pan gains.
fn mix_legacy_sound_stereo(
    output: &mut [f32],
    sound: &EngineSound,
    buffer: &SampleBuffer,
    effects: &[LegacyEffect],
    groups: &SoundGroups,
    group: Option<Ref>,
    gains: VoiceGains,
) {
    let offset = sound.time_position() * f64::from(buffer.sample_rate());
    let source = OffsetSource {
        source: buffer,
        offset,
    };
    let options = LegacyVoiceOptions {
        start_group: group.map(Ref::get),
        rolloff_gain: gains.rolloff,
        doppler: gains.doppler,
        output_sample_rate: SAMPLE_RATE as f32,
        output_channels: STEREO_CHANNELS,
    };
    let mut voice = LegacyVoice::for_sound(&source, sound, effects, groups, options);
    voice.mix_into_stereo(output, gains.left, gains.right);
}

/// A [`SampleSource`] view starting at a playback position.
#[derive(Debug)]
struct OffsetSource<'a> {
    source: &'a SampleBuffer,
    offset: f64,
}

impl SampleSource for OffsetSource<'_> {
    fn sample_rate(&self) -> u32 {
        self.source.sample_rate()
    }

    fn channels(&self) -> usize {
        self.source.channels()
    }

    fn frames(&self) -> u64 {
        let frames = self.source.frames() as f64;
        (frames - self.offset).max(0.0) as u64
    }

    fn sample(&self, frame: u64, channel: usize) -> f32 {
        self.source
            .sample_linear(self.offset + frame as f64, channel)
    }
}

/// Whether a canonical ready key names `asset`.
fn asset_matches(keys: &[String], asset: &str) -> bool {
    let canonical = rbx_assets::ContentRef::parse(asset)
        .key()
        .map(str::to_owned);
    keys.iter()
        .any(|key| key == asset || canonical.as_deref() == Some(key.as_str()))
}

fn resolve_buffer(resolver: &dyn SoundAssetResolver, asset: &str) -> Option<SampleBuffer> {
    sound_buffer(resolver.resolve(asset)?)
}

/// Converts decoded samples into the mixer's buffer form.
fn sound_buffer(asset: SoundAsset) -> Option<SampleBuffer> {
    let (sample_rate, channels, samples) = asset.into_parts();
    SampleBuffer::new(sample_rate, channels, samples).ok()
}

/// The classes whose instance properties the audio mirror reads.
///
/// A change to one of these classes, or to any parenting, requires the mirror
/// walk; changes to any other class cannot affect it.
const AUDIO_CLASSES: &[&str] = &[
    "Sound",
    "SoundGroup",
    "Wire",
    "SoundService",
    "AudioPlayer",
    "AudioEmitter",
    "AudioListener",
    "AudioDeviceOutput",
    "AudioDeviceInput",
    "AudioTextToSpeech",
    "AudioSpeechToText",
    "AudioRecorder",
    "AudioAnalyzer",
    "AudioFader",
    "AudioEqualizer",
    "AudioCompressor",
    "AudioDistortion",
    "AudioEcho",
    "AudioFlanger",
    "AudioPitchShifter",
    "AudioReverb",
    "AudioTremolo",
    "AudioChorus",
    "AudioLimiter",
    "AudioFilter",
    "AudioGate",
    "AudioChannelMixer",
    "AudioChannelSplitter",
    "AudioStreamReader",
    "AudioStreamWriter",
    "AudioWindSynthesizer",
    "RealtimeMedia",
    "VideoPlayer",
    "VideoDisplay",
    "ChorusSoundEffect",
    "CompressorSoundEffect",
    "DistortionSoundEffect",
    "EchoSoundEffect",
    "EqualizerSoundEffect",
    "FlangeSoundEffect",
    "PitchShiftSoundEffect",
    "ReverbSoundEffect",
    "TremoloSoundEffect",
];

fn wirable_class(class: &str) -> Option<WirableClass> {
    Some(match class {
        "AudioPlayer" => WirableClass::AudioPlayer,
        "AudioEmitter" => WirableClass::AudioEmitter,
        "AudioListener" => WirableClass::AudioListener,
        "AudioDeviceOutput" => WirableClass::AudioDeviceOutput,
        "AudioDeviceInput" => WirableClass::AudioDeviceInput,
        "AudioTextToSpeech" => WirableClass::AudioTextToSpeech,
        "AudioSpeechToText" => WirableClass::AudioSpeechToText,
        "AudioRecorder" => WirableClass::AudioRecorder,
        "AudioAnalyzer" => WirableClass::AudioAnalyzer,
        "AudioFader" => WirableClass::AudioFader,
        "AudioEqualizer" => WirableClass::AudioEqualizer,
        "AudioCompressor" => WirableClass::AudioCompressor,
        "AudioDistortion" => WirableClass::AudioDistortion,
        "AudioEcho" => WirableClass::AudioEcho,
        "AudioFlanger" => WirableClass::AudioFlanger,
        "AudioPitchShifter" => WirableClass::AudioPitchShifter,
        "AudioReverb" => WirableClass::AudioReverb,
        "AudioTremolo" => WirableClass::AudioTremolo,
        "AudioChorus" => WirableClass::AudioChorus,
        "AudioLimiter" => WirableClass::AudioLimiter,
        "AudioFilter" => WirableClass::AudioFilter,
        "AudioGate" => WirableClass::AudioGate,
        "AudioChannelMixer" => WirableClass::AudioChannelMixer,
        "AudioChannelSplitter" => WirableClass::AudioChannelSplitter,
        "AudioStreamReader" => WirableClass::AudioStreamReader,
        "AudioStreamWriter" => WirableClass::AudioStreamWriter,
        "AudioWindSynthesizer" => WirableClass::AudioWindSynthesizer,
        "RealtimeMedia" => WirableClass::RealtimeMedia,
        "VideoPlayer" => WirableClass::VideoPlayer,
        "VideoDisplay" => WirableClass::VideoDisplay,
        _ => return None,
    })
}

fn legacy_effect_class(class: &str) -> Option<LegacyEffectClass> {
    Some(match class {
        "ChorusSoundEffect" => LegacyEffectClass::Chorus,
        "CompressorSoundEffect" => LegacyEffectClass::Compressor,
        "DistortionSoundEffect" => LegacyEffectClass::Distortion,
        "EchoSoundEffect" => LegacyEffectClass::Echo,
        "EqualizerSoundEffect" => LegacyEffectClass::Equalizer,
        "FlangeSoundEffect" => LegacyEffectClass::Flange,
        "PitchShiftSoundEffect" => LegacyEffectClass::PitchShift,
        "ReverbSoundEffect" => LegacyEffectClass::Reverb,
        "TremoloSoundEffect" => LegacyEffectClass::Tremolo,
        _ => return None,
    })
}

fn map_sound_event(event: EngineSoundEvent) -> HostSoundEvent {
    match event {
        EngineSoundEvent::Loaded { sound_id } => HostSoundEvent::Loaded { sound_id },
        EngineSoundEvent::Played { sound_id } => HostSoundEvent::Played { sound_id },
        EngineSoundEvent::Paused { sound_id } => HostSoundEvent::Paused { sound_id },
        EngineSoundEvent::Resumed { sound_id } => HostSoundEvent::Resumed { sound_id },
        EngineSoundEvent::Stopped { sound_id } => HostSoundEvent::Stopped { sound_id },
        EngineSoundEvent::Ended { sound_id } => HostSoundEvent::Ended { sound_id },
        EngineSoundEvent::DidLoop { sound_id, count } => HostSoundEvent::DidLoop {
            sound_id,
            count: count as i64,
        },
    }
}

fn nil_result() -> AudioResultValue {
    AudioResultValue::Values(Vec::new())
}

/// A typed failure naming the script member and the backend it needs.
fn unavailable(class: &str, member: &str, reason: &str) -> AudioServiceError {
    AudioServiceError::Unavailable {
        member: format!("{class}:{member}"),
        reason: reason.to_owned(),
    }
}

fn values(values: Vec<AudioValue>) -> AudioResultValue {
    AudioResultValue::Values(values)
}

fn action_result(action: Option<i64>) -> AudioResultValue {
    match action {
        Some(id) => values(vec![AudioValue::Variant(Variant::Int64(id))]),
        None => nil_result(),
    }
}

fn number(args: &[AudioArgument], index: usize) -> Result<f64, AudioServiceError> {
    let value = match args.get(index) {
        Some(AudioArgument::Value(Variant::Float64(value))) => *value,
        Some(AudioArgument::Value(Variant::Float32(value))) => f64::from(*value),
        Some(AudioArgument::Value(Variant::Int64(value))) => *value as f64,
        Some(AudioArgument::Value(Variant::Int32(value))) => f64::from(*value),
        _ => {
            return Err(AudioServiceError::InvalidArgument(
                "a number argument is required".to_owned(),
            ));
        }
    };
    if !value.is_finite() {
        return Err(AudioServiceError::NotANumber);
    }
    Ok(value)
}

fn optional_number(args: &[AudioArgument], index: usize) -> Result<Option<f64>, AudioServiceError> {
    match args.get(index) {
        None => Ok(None),
        Some(AudioArgument::Value(Variant::Ref(None))) => Ok(None),
        Some(_) => Ok(Some(number(args, index)?)),
    }
}

fn string(args: &[AudioArgument], index: usize) -> Result<String, AudioServiceError> {
    match args.get(index) {
        Some(AudioArgument::Value(Variant::String(value))) => Ok(value.clone()),
        _ => Err(AudioServiceError::InvalidArgument(
            "a string argument is required".to_owned(),
        )),
    }
}

fn curve(
    args: &[AudioArgument],
    index: usize,
) -> Result<Option<Vec<(f32, f32)>>, AudioServiceError> {
    match args.get(index) {
        Some(AudioArgument::Curve(points)) => Ok(points.as_ref().map(|points| {
            points
                .iter()
                .map(|(key, value)| (*key as f32, *value as f32))
                .collect()
        })),
        _ => Err(AudioServiceError::InvalidArgument(
            "a curve table or nil is required".to_owned(),
        )),
    }
}

fn bool_value(value: &Variant) -> Result<bool, AudioServiceError> {
    match value {
        Variant::Bool(value) => Ok(*value),
        _ => Err(AudioServiceError::InvalidArgument(
            "a boolean is required".to_owned(),
        )),
    }
}

fn f32_value(value: &Variant) -> Result<f32, AudioServiceError> {
    let value = match value {
        Variant::Float32(value) => f64::from(*value),
        Variant::Float64(value) => *value,
        Variant::Int32(value) => f64::from(*value),
        Variant::Int64(value) => *value as f64,
        _ => {
            return Err(AudioServiceError::InvalidArgument(
                "a number is required".to_owned(),
            ));
        }
    };
    if value.is_nan() {
        return Err(AudioServiceError::NotANumber);
    }
    Ok(value as f32)
}

fn f64_value(value: &Variant) -> Result<f64, AudioServiceError> {
    match value {
        Variant::Float32(value) => Ok(f64::from(*value)),
        Variant::Float64(value) => Ok(*value),
        Variant::Int32(value) => Ok(f64::from(*value)),
        Variant::Int64(value) => Ok(*value as f64),
        _ => Err(AudioServiceError::InvalidArgument(
            "a number is required".to_owned(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::apply_output_volume;

    #[test]
    fn the_master_volume_scales_the_final_mix_and_clamps() {
        let mut output = [0.8_f32, -0.8, 0.25, -0.25];
        apply_output_volume(&mut output, 0.5);
        assert_eq!(output, [0.4, -0.4, 0.125, -0.125]);
        let mut output = [0.8_f32, -0.8];
        apply_output_volume(&mut output, 4.0);
        assert_eq!(output, [0.8, -0.8], "the master volume clamps to one");
        let mut output = [0.8_f32, -0.8];
        apply_output_volume(&mut output, -1.0);
        assert_eq!(output, [0.0, 0.0], "a negative volume is silent");
        let mut output = [f32::NAN, 2.0];
        apply_output_volume(&mut output, 1.0);
        assert_eq!(output, [0.0, 1.0]);
    }
}
