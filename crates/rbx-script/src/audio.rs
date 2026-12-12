//! The sound boundary between the script host and an audio engine.
//!
//! `rbx-script` owns no mixer and no content decoder. The integration layer
//! installs an [`AudioService`] with `ScriptContext::set_audio_service`; the
//! host then:
//!
//! - offers the service's methods as instance members
//!   ([`AudioService::has_method`]);
//! - reads host-computed properties through [`AudioService::property`] and
//!   routes host-owned writes through [`AudioService::write_property`];
//! - advances the mixer once per scheduler frame and drains
//!   [`AudioEvent`]s into the ordinary named-signal dispatch, so
//!   `Played`/`Ended`/`DidLoop`/`Loaded`/`WiringChanged` follow
//!   `SignalBehavior`.
//!
//! Asset decoding is a content-provider concern: [`SoundAssetResolver`]
//! returns already decoded interleaved PCM. Tests therefore install an
//! in-memory resolver and need no network, no files and no audio device.
//!
//! The service sees plain [`Ref`] handles and [`Variant`] values, so this
//! crate never depends on the audio implementation.

use std::cell::RefCell;
use std::error::Error;
use std::fmt;
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, MultiValue, Table, Value};
use rbx_variant::{EnumValue, Ref, Variant};

use crate::convert::{lua_to_variant, variant_to_lua};
use crate::enum_api;
use crate::error::ScriptError;
use crate::host::HostState;
use crate::instance_api::{self, InstanceData};
use crate::signal_api;

/// Decoded PCM samples for one sound asset.
///
/// Samples are interleaved by channel and already at the asset's sample rate.
/// The audio service resamples to its own device rate; nothing in this module
/// decodes or normalises the data.
#[derive(Debug, Clone, PartialEq)]
pub struct SoundAsset {
    sample_rate: u32,
    channels: usize,
    samples: Vec<f32>,
}

impl SoundAsset {
    /// Builds an asset from interleaved samples.
    ///
    /// Returns `None` when the sample rate or channel count is zero, when the
    /// sample count is not a whole number of frames, or when a sample is not
    /// finite. A malformed asset therefore behaves like a failed load instead
    /// of reaching the mixer.
    pub fn new(sample_rate: u32, channels: usize, samples: Vec<f32>) -> Option<Self> {
        if sample_rate == 0 || channels == 0 || !samples.len().is_multiple_of(channels) {
            return None;
        }
        if samples.iter().any(|sample| !sample.is_finite()) {
            return None;
        }
        Some(Self {
            sample_rate,
            channels,
            samples,
        })
    }

    /// Builds a mono asset.
    pub fn mono(sample_rate: u32, samples: Vec<f32>) -> Option<Self> {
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

    /// The interleaved samples.
    #[must_use]
    pub fn samples(&self) -> &[f32] {
        &self.samples
    }

    /// The duration in seconds.
    #[must_use]
    pub fn duration(&self) -> f64 {
        let frames = self.samples.len() / self.channels;
        frames as f64 / f64::from(self.sample_rate)
    }

    /// Splits the asset into its parts without copying the samples.
    #[must_use]
    pub fn into_parts(self) -> (u32, usize, Vec<f32>) {
        (self.sample_rate, self.channels, self.samples)
    }
}

/// A content provider that turns an asset reference into decoded samples.
///
/// The host calls the resolver when a `Sound` or `AudioPlayer` receives a new
/// asset reference. Returning `None` is a failed load: the instance stays
/// unloaded and produces no event.
pub trait SoundAssetResolver {
    /// Resolves `asset` (for example `rbxassetid://123`) to decoded PCM.
    fn resolve(&self, asset: &str) -> Option<SoundAsset>;
}

/// One event of the legacy `Sound` state machine.
///
/// The host fires these as named instance signals with the arguments in
/// `docs/spec/audio.md` section 4.9.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoundEvent {
    /// The asset finished loading.
    Loaded {
        /// The asset reference at completion.
        sound_id: String,
    },
    /// `Play()` started playback.
    Played {
        /// The asset reference at the transition.
        sound_id: String,
    },
    /// `Pause()` stopped a playing sound.
    Paused {
        /// The asset reference at the transition.
        sound_id: String,
    },
    /// `Resume()` restarted a stopped sound.
    Resumed {
        /// The asset reference at the transition.
        sound_id: String,
    },
    /// `Stop()` stopped a playing sound.
    Stopped {
        /// The asset reference at the transition.
        sound_id: String,
    },
    /// A non-looped playback reached its range end.
    Ended {
        /// The asset reference at completion.
        sound_id: String,
    },
    /// A loop wrap occurred.
    DidLoop {
        /// The asset reference at the wrap.
        sound_id: String,
        /// The loop number since the last `Stop()`, starting at 1.
        count: i64,
    },
}

/// One event of the advanced `AudioPlayer` state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerEvent {
    /// A non-looped playback reached its range end.
    Ended,
    /// A looping playback wrapped.
    Looped,
}

/// One `WiringChanged` occurrence for the endpoint that receives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WiringEvent {
    /// The endpoint whose `WiringChanged` fires.
    pub instance: Ref,
    /// True on connection, false on disconnection.
    pub connected: bool,
    /// The pin name on `instance`.
    pub pin: String,
    /// The wire instance.
    pub wire: Ref,
    /// The instance at the other end.
    pub other: Ref,
}

/// An observable audio event the host dispatches as a named signal.
#[derive(Debug, Clone, PartialEq)]
pub enum AudioEvent {
    /// A legacy `Sound` event.
    Sound {
        /// The sound instance.
        sound: Ref,
        /// The transition.
        event: SoundEvent,
    },
    /// An advanced player event without arguments.
    Player {
        /// The player instance.
        player: Ref,
        /// The transition.
        event: PlayerEvent,
    },
    /// A wiring transition.
    Wiring(WiringEvent),
}

/// An enumeration value returned by an audio method.
///
/// The numeric value alone is ambiguous across enums, so the enumeration name
/// travels with it and the host builds the matching `EnumItem`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioEnumValue {
    /// The enumeration name, for example `"ListenerType"`.
    pub enumeration: String,
    /// The item's numeric value.
    pub value: u32,
}

/// One value produced by an audio method.
#[derive(Debug, Clone, PartialEq)]
pub enum AudioValue {
    /// A stored variant: a primitive, datatype or instance reference.
    Variant(Variant),
    /// An enum item.
    Enum(AudioEnumValue),
    /// A piecewise-linear curve exposed as a Lua table keyed by number.
    Curve(Vec<(f32, f32)>),
}

/// The result of an audio method call.
#[derive(Debug, Clone, PartialEq)]
pub enum AudioResultValue {
    /// Positional return values; an empty list means `nil`.
    Values(Vec<AudioValue>),
    /// A Lua array table.
    Array(Vec<AudioValue>),
    /// Frames moved through a stream buffer, with the per-channel samples to
    /// copy back into the caller's Luau buffers.
    ///
    /// `channels` is empty for a write, whose input data is already in the
    /// stream.
    Buffers {
        /// Frames actually read, peeked or written.
        frames: usize,
        /// Per-channel samples to write back, one array per channel.
        channels: Vec<Vec<f32>>,
    },
}

/// One argument passed to an audio method.
#[derive(Debug, Clone, PartialEq)]
pub enum AudioArgument {
    /// A converted Luau value.
    Value(Variant),
    /// A curve argument: `None` for `nil`, `Some(empty)` for an empty table.
    Curve(Option<Vec<(f64, f64)>>),
    /// An array of per-channel sample arrays, decoded from a Luau `buffer`
    /// array.
    ///
    /// The `Read`, `Peek` and `Write` stream methods take one buffer per
    /// channel; the host sees the samples and returns how many frames it
    /// moved.
    Buffers(Vec<Vec<f32>>),
    /// A Luau array converted element by element.
    ///
    /// The user-id access list, the video sampler's timestamp list and the
    /// realtime connection parameters all arrive this way.
    Array(Vec<Variant>),
}

/// A rejection of an audio operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioServiceError {
    /// The instance or member does not belong to the audio service.
    UnknownMember {
        /// The instance's class.
        class: String,
        /// The requested member.
        member: String,
    },
    /// An argument has the wrong type or value.
    InvalidArgument(String),
    /// A numeric argument is NaN.
    NotANumber,
    /// A range or curve was rejected.
    InvalidRange,
    /// The relevant instance no longer exists.
    MissingInstance,
    /// The operation needs a backend this host does not have.
    ///
    /// `member` is the script member (`Class:Member` or `Class.Member`) and
    /// `reason` names the missing backend, so a script author can search for
    /// the message in `docs/spec/audio.md` and in the tests.
    Unavailable {
        /// The script member, for example `AudioTextToSpeech:LoadAsync`.
        member: String,
        /// Why the operation is unavailable.
        reason: String,
    },
}

impl fmt::Display for AudioServiceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownMember { class, member } => {
                write!(formatter, "{member} is not a valid member of {class}")
            }
            Self::InvalidArgument(message) => formatter.write_str(message),
            Self::NotANumber => formatter.write_str("value must not be NaN"),
            Self::InvalidRange => formatter.write_str("range minimum must not exceed its maximum"),
            Self::MissingInstance => formatter.write_str("the audio instance no longer exists"),
            Self::Unavailable { member, reason } => {
                write!(formatter, "{member} is unavailable: {reason}")
            }
        }
    }
}

impl Error for AudioServiceError {}

/// The audio engine interface the script host drives.
///
/// The integration layer implements this trait over its mixer. Every method
/// works with plain handles and variants so the host stays independent of the
/// audio crate's types.
pub trait AudioService {
    /// Advances the mixer by `seconds` of processed output.
    ///
    /// The host calls this once per scheduler frame. Boundary events
    /// (`Ended`, `DidLoop`, `Looped`) must be queued here, not on a property
    /// read or write.
    fn advance(&mut self, seconds: f64);

    /// Takes the events queued since the previous call, in emission order.
    fn take_events(&mut self) -> Vec<AudioEvent>;

    /// Whether `method` is an audio method of `instance`.
    fn has_method(&self, instance: Ref, method: &str) -> bool;

    /// Reads a host-computed property.
    ///
    /// `None` means the property is not host-owned, so the host falls back to
    /// the stored tree value.
    fn property(&mut self, instance: Ref, property: &str) -> Option<Variant>;

    /// Applies a host-owned property write.
    ///
    /// Returns `Ok(true)` when the service consumed the write; `Ok(false)`
    /// makes the host store it in the tree.
    fn write_property(
        &mut self,
        instance: Ref,
        property: &str,
        value: &Variant,
    ) -> Result<bool, AudioServiceError>;

    /// Calls an audio method.
    ///
    /// `Ok(None)` reports that the member is not an audio method. The service
    /// has already validated `has_method`, so this is only a consistency
    /// fallback.
    fn call(
        &mut self,
        instance: Ref,
        method: &str,
        args: &[AudioArgument],
    ) -> Result<Option<AudioResultValue>, AudioServiceError>;
}

/// The audio service installed in a context, if any.
fn service(host: &Rc<RefCell<HostState>>) -> Option<Rc<RefCell<dyn AudioService>>> {
    host.borrow().audio.clone()
}

/// Returns the Luau function for an audio method of `instance`.
pub(crate) fn member_function(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    key: &str,
) -> Option<Function> {
    let referent = instance.referent();
    let service = service(host)?;
    if !service.borrow().has_method(referent, key) {
        return None;
    }
    let host = Rc::clone(host);
    let name = key.to_owned();
    lua.create_function(move |lua, (this, args): (AnyUserData, MultiValue)| {
        call_method(lua, &host, &this, &name, args)
    })
    .ok()
}

/// The canonical property a deprecated `Sound` alias names.
fn alias(class: &str, name: &str) -> Option<&'static str> {
    if class != "Sound" {
        return None;
    }
    match name {
        "EmitterSize" | "MinDistance" => Some("RollOffMinDistance"),
        "MaxDistance" => Some("RollOffMaxDistance"),
        "Pitch" => Some("PlaybackSpeed"),
        "isPlaying" => Some("IsPlaying"),
        _ => None,
    }
}

/// Reads a host-computed property as a Luau value.
///
/// Deprecated `Sound` aliases resolve to the canonical host property or the
/// canonical stored value, so a script cannot observe a stale alias slot.
pub(crate) fn property(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    key: &str,
) -> Result<Option<Value>, ScriptError> {
    let Some(service) = service(host) else {
        return Ok(None);
    };
    let canonical = alias(instance.class_name(), key);
    let lookup = canonical.unwrap_or(key);
    let value = service.borrow_mut().property(instance.referent(), lookup);
    if let Some(value) = value {
        // A host-computed enum property must resolve inside its declared
        // enumeration; the bare numeric value is ambiguous across enums. The
        // metadata borrow ends before `enum_value` borrows the host again.
        let enumeration = host
            .borrow()
            .metadata
            .clone()
            .property_enum(instance.class_name(), lookup);
        if let (Variant::Enum(EnumValue(raw)), Some(enumeration)) = (&value, enumeration) {
            return Ok(Some(enum_value(lua, host, &enumeration, *raw)?));
        }
        return Ok(Some(variant_to_lua(lua, host, &value)?));
    }
    if canonical.is_some() {
        // A stored alias such as `EmitterSize` reads the canonical value.
        let Some(value) = instance.get_property(lookup) else {
            return Ok(None);
        };
        return Ok(Some(variant_to_lua(lua, host, &value)?));
    }
    Ok(None)
}

/// Routes a host-owned property write to the audio service.
///
/// Returns whether the service consumed the write.
pub(crate) fn write_property(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    name: &str,
    value: &Value,
) -> Result<bool, ScriptError> {
    let class = instance.class_name();
    if class != "Sound"
        && class != "SoundGroup"
        && class != "Wire"
        && !class.starts_with("Audio")
        && !matches!(
            class,
            "VideoPlayer" | "VideoFrame" | "VideoSampler" | "RealtimeMedia"
        )
    {
        return Ok(false);
    }
    let Some(service) = service(host) else {
        return Ok(false);
    };
    let variant = match value {
        Value::Nil => Variant::Ref(None),
        other => lua_to_variant(lua, host, other, None)?,
    };
    let name = alias(class, name).unwrap_or(name);
    let handled = {
        let mut service = service.borrow_mut();
        service
            .write_property(instance.referent(), name, &variant)
            .map_err(audio_error)?
    };
    if handled {
        // A host-owned write may also have stored a clamped value or a
        // companion property; deliver those occurrences now.
        crate::host::flush(lua, host)?;
        dispatch_events(lua, host)?;
    }
    Ok(handled)
}

/// Advances the audio mixer at the frame's audio row and dispatches the
/// resulting events.
pub(crate) fn advance_frame(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    seconds: f64,
) -> Result<(), ScriptError> {
    let Some(service) = service(host) else {
        return Ok(());
    };
    service.borrow_mut().advance(seconds);
    dispatch_events(lua, host)
}

fn call_method(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    method: &str,
    args: MultiValue,
) -> mlua::Result<MultiValue> {
    let (instance, referent) = {
        let data = this
            .borrow::<InstanceData>()
            .map_err(|_| mlua::Error::RuntimeError("expected an Instance".to_owned()))?;
        (data.instance.clone(), data.instance.referent())
    };
    let (args, buffers) = convert_arguments(lua, host, instance.class_name(), method, args)?;
    let service = service(host).ok_or_else(|| {
        mlua::Error::RuntimeError("this script host has no audio service".to_owned())
    })?;
    let result = {
        let mut service = service.borrow_mut();
        service
            .call(referent, method, &args)
            .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?
    };
    drop(service);
    crate::host::flush(lua, host)?;
    dispatch_events(lua, host)?;
    match result {
        Some(AudioResultValue::Buffers { frames, channels }) => {
            write_back_buffers(buffers.as_deref(), frames, &channels)
        }
        Some(result) => result_to_multi(lua, host, result),
        None => Err(mlua::Error::RuntimeError(format!(
            "{method} is not a valid member of {}",
            instance.class_name()
        ))),
    }
}

/// Copies samples back into the caller's Luau `buffer`s and returns the frame
/// count.
///
/// A write has no samples to copy back: the data already reached the stream.
fn write_back_buffers(
    buffers: Option<&[mlua::Buffer]>,
    frames: usize,
    channels: &[Vec<f32>],
) -> mlua::Result<MultiValue> {
    if !channels.is_empty() {
        let Some(buffers) = buffers else {
            return Err(mlua::Error::RuntimeError(
                "the audio host returned samples for a call without buffers".to_owned(),
            ));
        };
        for (buffer, samples) in buffers.iter().zip(channels.iter()) {
            // The host bounds the count by the requested buffer length; clamp
            // again so a host bug cannot write past the Luau buffer.
            let frames = frames.min(samples.len()).min(buffer.len() / 4);
            let mut bytes = Vec::with_capacity(frames * 4);
            for sample in &samples[..frames] {
                bytes.extend_from_slice(&sample.to_le_bytes());
            }
            if !bytes.is_empty() {
                buffer.write_bytes(0, &bytes);
            }
        }
    }
    let mut multi = MultiValue::new();
    multi.push_back(Value::Integer(frames as i64));
    Ok(multi)
}

/// Decodes a Luau array of `buffer`s into per-channel float samples.
fn stream_buffers(value: &Value) -> mlua::Result<Vec<(mlua::Buffer, Vec<f32>)>> {
    let Value::Table(table) = value else {
        return Err(mlua::Error::RuntimeError(format!(
            "expected an array of buffers, got {}",
            value.type_name()
        )));
    };
    let mut columns = Vec::new();
    for entry in table.sequence_values::<Value>() {
        let entry = entry?;
        let Some(buffer) = entry.as_buffer() else {
            return Err(mlua::Error::RuntimeError(format!(
                "expected a buffer, got {}",
                entry.type_name()
            )));
        };
        let bytes = buffer.to_vec();
        if !bytes.len().is_multiple_of(4) {
            return Err(mlua::Error::RuntimeError(
                "a stream buffer's length must be a multiple of 4 bytes".to_owned(),
            ));
        }
        let samples = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|chunk| f32::from_le_bytes(*chunk))
            .collect();
        columns.push((buffer.clone(), samples));
    }
    Ok(columns)
}

fn convert_arguments(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    class: &str,
    method: &str,
    args: MultiValue,
) -> mlua::Result<(Vec<AudioArgument>, Option<Vec<mlua::Buffer>>)> {
    let buffer_method = matches!(class, "AudioStreamReader" | "AudioStreamWriter")
        && matches!(method, "Read" | "Peek" | "Write");
    if buffer_method {
        let mut args = args.into_iter();
        let value = args.next().ok_or_else(|| {
            mlua::Error::RuntimeError(format!("{class}:{method} expects an array of buffers"))
        })?;
        let columns = stream_buffers(&value)?;
        let handles: Vec<mlua::Buffer> = columns.iter().map(|(buffer, _)| buffer.clone()).collect();
        let samples: Vec<Vec<f32>> = columns.into_iter().map(|(_, samples)| samples).collect();
        return Ok((vec![AudioArgument::Buffers(samples)], Some(handles)));
    }
    let curve_method = matches!(method, "SetDistanceAttenuation" | "SetAngleAttenuation");
    let mut converted = Vec::with_capacity(args.len());
    for value in args {
        if curve_method && matches!(value, Value::Nil | Value::Table(_)) {
            converted.push(AudioArgument::Curve(match value {
                Value::Nil => None,
                Value::Table(table) => Some(curve_entries(&table)?),
                _ => None,
            }));
            continue;
        }
        if let Value::Table(table) = &value {
            let mut items = Vec::new();
            for entry in table.sequence_values::<Value>() {
                let entry = entry?;
                items.push(lua_to_variant(lua, host, &entry, None)?);
            }
            converted.push(AudioArgument::Array(items));
            continue;
        }
        let value = match value {
            Value::Nil => AudioArgument::Value(Variant::Ref(None)),
            other => AudioArgument::Value(lua_to_variant(lua, host, &other, None)?),
        };
        converted.push(value);
    }
    Ok((converted, None))
}

/// Reads a Luau curve table: unique numeric keys with numeric values.
fn curve_entries(table: &Table) -> mlua::Result<Vec<(f64, f64)>> {
    let mut entries = Vec::new();
    for pair in table.pairs::<Value, Value>() {
        let (key, value) = pair?;
        let key = number_argument(&key, "curve key")?;
        let value = number_argument(&value, "curve value")?;
        entries.push((key, value));
    }
    Ok(entries)
}

fn number_argument(value: &Value, what: &str) -> mlua::Result<f64> {
    match value {
        Value::Integer(value) => Ok(*value as f64),
        Value::Number(value) => Ok(*value),
        other => Err(mlua::Error::RuntimeError(format!(
            "{what} must be a number, got {}",
            other.type_name()
        ))),
    }
}

fn result_to_multi(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    result: AudioResultValue,
) -> mlua::Result<MultiValue> {
    match result {
        AudioResultValue::Buffers { frames, .. } => {
            let mut multi = MultiValue::new();
            multi.push_back(Value::Integer(frames as i64));
            Ok(multi)
        }
        AudioResultValue::Values(values) => {
            let mut multi = MultiValue::new();
            for value in values {
                multi.push_back(audio_value_to_lua(lua, host, value)?);
            }
            Ok(multi)
        }
        AudioResultValue::Array(values) => {
            let table = lua.create_table()?;
            for (index, value) in values.into_iter().enumerate() {
                table.set(index + 1, audio_value_to_lua(lua, host, value)?)?;
            }
            let mut multi = MultiValue::new();
            multi.push_back(Value::Table(table));
            Ok(multi)
        }
    }
}

fn audio_value_to_lua(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    value: AudioValue,
) -> mlua::Result<Value> {
    match value {
        AudioValue::Variant(variant) => {
            variant_to_lua(lua, host, &variant).map_err(mlua::Error::from)
        }
        AudioValue::Enum(AudioEnumValue { enumeration, value }) => {
            enum_value(lua, host, &enumeration, value)
        }
        AudioValue::Curve(points) => {
            let table = lua.create_table()?;
            for (key, value) in points {
                table.set(f64::from(key), f64::from(value))?;
            }
            Ok(Value::Table(table))
        }
    }
}

fn enum_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    enumeration: &str,
    value: u32,
) -> mlua::Result<Value> {
    let items = host
        .borrow()
        .metadata
        .enum_items(enumeration)
        .unwrap_or_default();
    let Some((item, _)) = items.iter().find(|(_, item)| *item == value) else {
        return Ok(Value::Integer(i64::from(value)));
    };
    let item = enum_api::item_value(lua, host, enumeration, item).map_err(mlua::Error::from)?;
    Ok(Value::UserData(item))
}

/// Dispatches every queued audio event as a named instance signal.
fn dispatch_events(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let Some(service) = service(host) else {
        return Ok(());
    };
    // A handler may itself call `Play` or `Stop`; drain until the service has
    // no more transitions, like the ordinary deferred queue.
    loop {
        let events = {
            let mut service = service.borrow_mut();
            service.take_events()
        };
        if events.is_empty() {
            return Ok(());
        }
        for event in events {
            dispatch_event(lua, host, event)?;
        }
    }
}

fn dispatch_event(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    event: AudioEvent,
) -> Result<(), ScriptError> {
    match event {
        AudioEvent::Sound { sound, event } => match event {
            SoundEvent::Loaded { sound_id } => {
                fire_sound(lua, host, sound, "Loaded", sound_id, None)
            }
            SoundEvent::Played { sound_id } => {
                fire_sound(lua, host, sound, "Played", sound_id, None)
            }
            SoundEvent::Paused { sound_id } => {
                fire_sound(lua, host, sound, "Paused", sound_id, None)
            }
            SoundEvent::Resumed { sound_id } => {
                fire_sound(lua, host, sound, "Resumed", sound_id, None)
            }
            SoundEvent::Stopped { sound_id } => {
                fire_sound(lua, host, sound, "Stopped", sound_id, None)
            }
            SoundEvent::Ended { sound_id } => fire_sound(lua, host, sound, "Ended", sound_id, None),
            SoundEvent::DidLoop { sound_id, count } => {
                fire_sound(lua, host, sound, "DidLoop", sound_id, Some(count))
            }
        },
        AudioEvent::Player { player, event } => {
            let name = match event {
                PlayerEvent::Ended => "Ended",
                PlayerEvent::Looped => "Looped",
            };
            signal_api::fire_named(lua, host, player, name, Vec::new())
        }
        AudioEvent::Wiring(event) => {
            let wire = instance_value(lua, host, event.wire)?;
            let other = instance_value(lua, host, event.other)?;
            signal_api::fire_named(
                lua,
                host,
                event.instance,
                "WiringChanged",
                vec![
                    Value::Boolean(event.connected),
                    Value::String(lua.create_string(&event.pin)?),
                    wire,
                    other,
                ],
            )
        }
    }
}

fn fire_sound(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    sound: Ref,
    name: &str,
    sound_id: String,
    count: Option<i64>,
) -> Result<(), ScriptError> {
    let mut args = vec![Value::String(lua.create_string(&sound_id)?)];
    if let Some(count) = count {
        args.push(Value::Integer(count));
    }
    signal_api::fire_named(lua, host, sound, name, args)
}

fn instance_value(lua: &Lua, host: &Rc<RefCell<HostState>>, referent: Ref) -> mlua::Result<Value> {
    match host.borrow().instance(referent) {
        Some(instance) => {
            let value = instance_api::instance_value(lua, host, &instance)?;
            Ok(Value::UserData(value))
        }
        None => Ok(Value::Nil),
    }
}

fn audio_error(error: AudioServiceError) -> ScriptError {
    ScriptError::Lua(error.to_string())
}
