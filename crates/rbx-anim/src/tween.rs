//! The tween timeline state machine and the channel-ownership registry.
//!
//! A tween is advanced with an explicit `frameDelta` from the host's
//! Heartbeat phase; the crate never reads a clock. Property reads and writes
//! go through [`PropertySource`], so the timeline is independent of
//! `rbx-dom`. See `docs/spec/tween-animation.md` sections 6 and 10.1.

use std::collections::{BTreeMap, BTreeSet};

use crate::easing::get_value;
use crate::error::TweenError;
use crate::tween_info::TweenInfo;
use crate::value::{PropertyKind, PropertyValue, TweenValue};

/// Identifies a tween in a [`TweenService`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TweenId(pub u64);

/// Identifies a tween target, normally an instance id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TargetId(pub u64);

/// A tolerance for comparing accumulated frame times, in seconds.
const TIME_EPSILON: f64 = 1e-6;

/// `PlaybackState` enum values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PlaybackState {
    /// Created, never played.
    Begin = 0,
    /// Played, waiting out `DelayTime`.
    Delayed = 1,
    /// A leg is running.
    Playing = 2,
    /// Paused by script.
    Paused = 3,
    /// The final leg reached its endpoint.
    Completed = 4,
    /// Cancelled by script, a conflicting tween or a destroyed target.
    Cancelled = 5,
}

impl PlaybackState {
    /// The enum item value.
    pub const fn value(self) -> i32 {
        self as i32
    }

    /// Looks up an enum item value; unknown values return `None`.
    pub const fn from_value(value: i32) -> Option<Self> {
        Some(match value {
            0 => Self::Begin,
            1 => Self::Delayed,
            2 => Self::Playing,
            3 => Self::Paused,
            4 => Self::Completed,
            5 => Self::Cancelled,
            _ => return None,
        })
    }

    /// Whether the state can still own channels and advance.
    pub const fn is_active(self) -> bool {
        matches!(self, Self::Delayed | Self::Playing | Self::Paused)
    }

    /// Whether the state is terminal.
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Cancelled)
    }
}

/// One property entry of a tween goal table, validated against its property
/// type.
///
/// Construction applies the `Create` validation order of the spec: a goal
/// whose type differs from the property's declared type is a
/// [`TweenError::TypeMismatch`]; a matching goal whose type is not tweenable
/// is a [`TweenError::UnsupportedType`].
#[derive(Debug, Clone, PartialEq)]
pub struct ChannelSpec {
    property: String,
    property_type: PropertyKind,
    goal: TweenValue,
}

impl ChannelSpec {
    /// Validates one goal-table entry.
    ///
    /// # Errors
    ///
    /// See the type-level documentation.
    pub fn new(
        property: impl Into<String>,
        property_type: PropertyKind,
        goal: PropertyValue,
    ) -> Result<Self, TweenError> {
        let goal_type = goal.kind();
        if goal_type != property_type {
            return Err(TweenError::TypeMismatch {
                expected: property_type,
                given: goal_type,
            });
        }
        Ok(Self {
            property: property.into(),
            property_type,
            goal: goal.into_tween_value()?,
        })
    }

    /// The property name; lookup is case-sensitive.
    pub fn property(&self) -> &str {
        &self.property
    }

    /// The property's declared value type.
    pub const fn property_type(&self) -> PropertyKind {
        self.property_type
    }

    /// The goal value, copied at creation time.
    pub const fn goal(&self) -> &TweenValue {
        &self.goal
    }
}

/// A property read/write sink supplied by the host.
///
/// The host maps its ids onto instances. `read` returns `None` when the
/// property does not exist, which lets `Play` report
/// [`TweenError::MissingProperty`]; `exists` lets the registry cancel tweens
/// whose target was destroyed.
pub trait PropertySource {
    /// Reads a property's current value.
    fn read(&self, target: TargetId, property: &str) -> Option<PropertyValue>;

    /// Writes a property value.
    fn write(&mut self, target: TargetId, property: &str, value: TweenValue);

    /// Whether the target still exists.
    fn exists(&self, target: TargetId) -> bool;
}

/// Usable in-memory [`PropertySource`] for hosts and tests.
#[derive(Debug, Clone, Default)]
pub struct PropertyStore {
    values: BTreeMap<(u64, String), PropertyValue>,
    missing: BTreeSet<u64>,
}

impl PropertyStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Stores a property value.
    pub fn set(&mut self, target: TargetId, property: impl Into<String>, value: PropertyValue) {
        self.values.insert((target.0, property.into()), value);
    }

    /// Reads a stored value.
    pub fn get(&self, target: TargetId, property: &str) -> Option<&PropertyValue> {
        self.values.get(&(target.0, property.to_owned()))
    }

    /// Marks a target as destroyed, leaving its values readable so tests can
    /// inspect the last written state.
    pub fn destroy(&mut self, target: TargetId) {
        self.missing.insert(target.0);
    }
}

impl PropertySource for PropertyStore {
    fn read(&self, target: TargetId, property: &str) -> Option<PropertyValue> {
        self.get(target, property).cloned()
    }

    fn write(&mut self, target: TargetId, property: &str, value: TweenValue) {
        let converted = match value {
            TweenValue::Number(v) => PropertyValue::Number(v),
            TweenValue::Boolean(v) => PropertyValue::Boolean(v),
            TweenValue::Vector2(v) => PropertyValue::Vector2(v),
            TweenValue::Vector3(v) => PropertyValue::Vector3(v),
            TweenValue::Vector2int16(v) => PropertyValue::Vector2int16(v),
            TweenValue::CFrame(v) => PropertyValue::CFrame(v),
            TweenValue::Color3(v) => PropertyValue::Color3(v),
            TweenValue::UDim(v) => PropertyValue::UDim(v),
            TweenValue::UDim2(v) => PropertyValue::UDim2(v),
            TweenValue::Rect(v) => PropertyValue::Rect(v),
            TweenValue::EnumItem(v) => PropertyValue::EnumItem(v),
        };
        self.values
            .insert((target.0, property.to_owned()), converted);
    }

    fn exists(&self, target: TargetId) -> bool {
        !self.missing.contains(&target.0)
    }
}

/// A channel at play time.
#[derive(Debug, Clone)]
struct TweenChannel {
    property: String,
    goal: TweenValue,
    start: Option<TweenValue>,
    last: Option<TweenValue>,
}

impl TweenChannel {
    fn new(spec: &ChannelSpec) -> Self {
        Self {
            property: spec.property.clone(),
            goal: spec.goal.clone(),
            start: None,
            last: None,
        }
    }

    fn release(&mut self) {
        self.start = None;
        self.last = None;
    }
}

/// One leg of the timeline.
#[derive(Debug, Clone, Copy)]
struct Leg {
    forward: bool,
    alpha: f32,
}

/// One `Completed` event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TweenEvent {
    /// The tween that ended.
    pub tween: TweenId,
    /// The tween's target.
    pub target: TargetId,
    /// `Completed` or `Cancelled`.
    pub state: PlaybackState,
}

/// One property write produced by [`TweenService::advance`].
#[derive(Debug, Clone, PartialEq)]
pub struct TweenWrite {
    /// The owning tween.
    pub tween: TweenId,
    /// The tween's target.
    pub target: TargetId,
    /// The property name.
    pub property: String,
    /// The written value.
    pub value: TweenValue,
}

/// The result of advancing every active tween by one frame.
#[derive(Debug, Clone, Default)]
pub struct TweenAdvance {
    /// Completion events, in tween creation order.
    pub events: Vec<TweenEvent>,
    /// Property writes, in tween creation order and channel order.
    pub writes: Vec<TweenWrite>,
}

/// The state of one tween instance.
#[derive(Debug, Clone)]
pub struct Tween {
    id: TweenId,
    target: TargetId,
    info: TweenInfo,
    channels: Vec<TweenChannel>,
    state: PlaybackState,
    play_clock: f64,
    delay_clock: f64,
}

impl Tween {
    fn new(id: TweenId, target: TargetId, info: TweenInfo, specs: Vec<ChannelSpec>) -> Self {
        Self {
            id,
            target,
            info,
            channels: specs.iter().map(TweenChannel::new).collect(),
            state: PlaybackState::Begin,
            play_clock: 0.0,
            delay_clock: 0.0,
        }
    }

    /// The tween id.
    pub const fn id(&self) -> TweenId {
        self.id
    }

    /// The target id.
    pub const fn target(&self) -> TargetId {
        self.target
    }

    /// The settings copied at creation.
    pub const fn info(&self) -> TweenInfo {
        self.info
    }

    /// The current playback state.
    pub const fn playback_state(&self) -> PlaybackState {
        self.state
    }

    /// The number of channels.
    pub fn channel_count(&self) -> usize {
        self.channels.len()
    }

    /// The channel property names, in goal-table order.
    pub fn channel_properties(&self) -> impl Iterator<Item = &str> {
        self.channels
            .iter()
            .map(|channel| channel.property.as_str())
    }

    fn keys(&self) -> impl Iterator<Item = (u64, String)> + '_ {
        let target = self.target.0;
        self.channels
            .iter()
            .map(move |channel| (target, channel.property.clone()))
    }

    fn release(&mut self) {
        for channel in &mut self.channels {
            channel.release();
        }
    }

    /// Advances the tween by one frame of wall-clock time.
    fn advance(&mut self, frame_delta: f32) -> TweenUpdate {
        let delta = f64::from(frame_delta.max(0.0));
        let advance_by = match self.state {
            PlaybackState::Delayed => {
                self.delay_clock += delta;
                let delay = f64::from(self.info.delay_time());
                if self.delay_clock + TIME_EPSILON < delay {
                    return TweenUpdate::default();
                }
                let overshoot = (self.delay_clock - delay).max(0.0);
                self.state = PlaybackState::Playing;
                self.play_clock = 0.0;
                overshoot
            }
            PlaybackState::Playing => delta,
            _ => return TweenUpdate::default(),
        };
        self.play_clock += advance_by;

        // An empty goal table completes on its first update after `Play` (and
        // after any delay).
        if self.channels.is_empty() {
            self.state = PlaybackState::Completed;
            return TweenUpdate {
                writes: Vec::new(),
                completed: true,
            };
        }

        let duration = f64::from(self.info.time());
        let leg = if duration <= 0.0 {
            Leg {
                forward: !self.info.reverses(),
                alpha: 1.0,
            }
        } else if let Some(total) = self.info.total_duration() {
            if self.play_clock >= total - TIME_EPSILON {
                Leg {
                    forward: !self.info.reverses(),
                    alpha: 1.0,
                }
            } else {
                self.leg_at(self.play_clock, duration)
            }
        } else {
            self.leg_at(self.play_clock, duration)
        };
        let completed = self.is_at_end(leg, duration);
        let eased = get_value(
            leg.alpha,
            self.info.easing_style(),
            self.info.easing_direction(),
        )
        .unwrap_or(leg.alpha);
        let mut writes = Vec::new();
        for channel in &mut self.channels {
            let Some(start) = channel.start.as_ref() else {
                continue;
            };
            if channel.last.is_none() {
                continue;
            }
            let value = if leg.forward {
                start.lerp(&channel.goal, leg.alpha, eased)
            } else {
                channel.goal.lerp(start, leg.alpha, eased)
            };
            let Ok(value) = value else {
                continue;
            };
            if channel.last.as_ref() != Some(&value) {
                writes.push((channel.property.clone(), value.clone()));
                channel.last = Some(value);
            }
        }
        if completed {
            self.state = PlaybackState::Completed;
            self.release();
        }
        TweenUpdate { writes, completed }
    }

    /// Maps the play clock to a leg for a live (non-completed) tween.
    fn leg_at(&self, u: f64, duration: f64) -> Leg {
        if self.info.reverses() {
            let cycle = (u / (2.0 * duration)).floor();
            let w = u - cycle * 2.0 * duration;
            if w < duration {
                Leg {
                    forward: true,
                    alpha: (w / duration).clamp(0.0, 1.0) as f32,
                }
            } else {
                Leg {
                    forward: false,
                    alpha: ((w - duration) / duration).clamp(0.0, 1.0) as f32,
                }
            }
        } else {
            let ratio = u / duration;
            let exact_boundary = u > TIME_EPSILON && (ratio - ratio.round()).abs() <= TIME_EPSILON;
            if exact_boundary {
                Leg {
                    forward: true,
                    alpha: 1.0,
                }
            } else {
                let cycle = ratio.floor();
                Leg {
                    forward: true,
                    alpha: ((u - cycle * duration) / duration) as f32,
                }
            }
        }
    }

    /// Whether this update completed the tween.
    fn is_at_end(&self, leg: Leg, duration: f64) -> bool {
        if duration <= 0.0 {
            return true;
        }
        match self.info.total_duration() {
            Some(total) => self.play_clock >= total - TIME_EPSILON && leg.alpha >= 1.0,
            None => false,
        }
    }
}

/// The channel updates produced by one tween update.
#[derive(Debug, Default)]
struct TweenUpdate {
    writes: Vec<(String, TweenValue)>,
    completed: bool,
}

/// The registry that creates, advances and cancels tweens.
///
/// Channel ownership is keyed by `(target id, property)`. Playing a tween
/// cancels every other tween that owns one of its channels, in whole.
#[derive(Debug, Default)]
pub struct TweenService {
    next_id: u64,
    tweens: BTreeMap<u64, Tween>,
    owners: BTreeMap<(u64, String), TweenId>,
}

impl TweenService {
    /// An empty service.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a tween's goal table without writing any property.
    ///
    /// The spec's argument-type checks (`instance`, `tweenInfo`,
    /// `propertyTable`) are enforced by the Rust types; the per-property type
    /// and tweenability checks happen in [`ChannelSpec::new`]. An empty goal
    /// table is accepted and completes on its first update after `Play`.
    pub fn create(
        &mut self,
        target: TargetId,
        info: TweenInfo,
        channels: Vec<ChannelSpec>,
    ) -> TweenId {
        let id = TweenId(self.next_id);
        self.next_id += 1;
        self.tweens
            .insert(id.0, Tween::new(id, target, info, channels));
        id
    }

    /// The tween with this id, if any.
    pub fn tween(&self, id: TweenId) -> Option<&Tween> {
        self.tweens.get(&id.0)
    }

    /// The current playback state, if the tween exists.
    pub fn playback_state(&self, id: TweenId) -> Option<PlaybackState> {
        self.tween(id).map(Tween::playback_state)
    }

    /// The tween that currently owns a channel.
    pub fn channel_owner(&self, target: TargetId, property: &str) -> Option<TweenId> {
        self.owners.get(&(target.0, property.to_owned())).copied()
    }

    /// The number of registered tweens.
    pub fn len(&self) -> usize {
        self.tweens.len()
    }

    /// Whether no tween is registered.
    pub fn is_empty(&self) -> bool {
        self.tweens.is_empty()
    }

    /// Starts or resumes a tween.
    ///
    /// From `Begin`, `Completed` or `Cancelled` this captures fresh start
    /// values, resets both clocks and claims the channels, cancelling any
    /// other tween that owns one of them. From `Paused` it resumes without
    /// re-capturing or re-applying the delay. From `Delayed` or `Playing` it
    /// has no effect.
    ///
    /// # Errors
    ///
    /// Returns [`TweenError::UnknownTween`] for an unknown id,
    /// [`TweenError::MissingProperty`] when a channel cannot be read, and
    /// [`TweenError::TypeMismatch`] when a captured value's type no longer
    /// matches the goal (including an enumeration mismatch).
    pub fn play(
        &mut self,
        id: TweenId,
        source: &mut impl PropertySource,
    ) -> Result<Vec<TweenEvent>, TweenError> {
        let (state, target, properties) = {
            let tween = self
                .tweens
                .get(&id.0)
                .ok_or(TweenError::UnknownTween(id.0))?;
            (
                tween.state,
                tween.target,
                tween
                    .channels
                    .iter()
                    .map(|channel| channel.property.clone())
                    .collect::<Vec<_>>(),
            )
        };
        match state {
            PlaybackState::Delayed | PlaybackState::Playing => return Ok(Vec::new()),
            PlaybackState::Paused => {
                if let Some(tween) = self.tweens.get_mut(&id.0) {
                    tween.state = PlaybackState::Playing;
                }
                return Ok(Vec::new());
            }
            PlaybackState::Begin | PlaybackState::Completed | PlaybackState::Cancelled => {}
        }

        let starts = {
            let tween = &self.tweens[&id.0];
            let mut starts = Vec::with_capacity(tween.channels.len());
            for channel in &tween.channels {
                let value = source
                    .read(target, &channel.property)
                    .ok_or_else(|| TweenError::MissingProperty(channel.property.clone()))?;
                if value.kind() != channel.goal.kind() {
                    return Err(TweenError::TypeMismatch {
                        expected: channel.goal.kind(),
                        given: value.kind(),
                    });
                }
                let value = value.into_tween_value()?;
                if let (TweenValue::EnumItem(start), TweenValue::EnumItem(goal)) =
                    (&value, &channel.goal)
                    && !start.same_enumeration(goal)
                {
                    return Err(TweenError::TypeMismatch {
                        expected: PropertyKind::EnumItem,
                        given: PropertyKind::EnumItem,
                    });
                }
                starts.push(value);
            }
            starts
        };

        let mut cancelled = BTreeSet::new();
        for property in &properties {
            if let Some(owner) = self.owners.get(&(target.0, property.clone()))
                && owner.0 != id.0
            {
                cancelled.insert(owner.0);
            }
        }
        let mut events = Vec::new();
        for owner in cancelled {
            events.extend(self.cancel_tween(TweenId(owner)));
        }

        if let Some(tween) = self.tweens.get_mut(&id.0) {
            for (channel, start) in tween.channels.iter_mut().zip(starts) {
                channel.last = Some(start.clone());
                channel.start = Some(start);
            }
            tween.play_clock = 0.0;
            tween.delay_clock = 0.0;
            tween.state = if tween.info.delay_time() > 0.0 {
                PlaybackState::Delayed
            } else {
                PlaybackState::Playing
            };
        }
        for property in properties {
            self.owners.insert((target.0, property), id);
        }
        Ok(events)
    }

    /// Pauses a playing tween; other states are unchanged.
    ///
    /// # Errors
    ///
    /// Returns [`TweenError::UnknownTween`] for an unknown id.
    pub fn pause(&mut self, id: TweenId) -> Result<(), TweenError> {
        let tween = self
            .tweens
            .get_mut(&id.0)
            .ok_or(TweenError::UnknownTween(id.0))?;
        if tween.state == PlaybackState::Playing {
            tween.state = PlaybackState::Paused;
        }
        Ok(())
    }

    /// Cancels a tween, leaving every property at its current value.
    ///
    /// From an active state this releases the channels, enters `Cancelled`
    /// and returns one `Completed(Cancelled)` event. From `Completed` or
    /// `Cancelled` it does nothing and returns no event.
    ///
    /// # Errors
    ///
    /// Returns [`TweenError::UnknownTween`] for an unknown id.
    pub fn cancel(&mut self, id: TweenId) -> Result<Vec<TweenEvent>, TweenError> {
        if !self.tweens.contains_key(&id.0) {
            return Err(TweenError::UnknownTween(id.0));
        }
        Ok(self.cancel_tween(id))
    }

    fn cancel_tween(&mut self, id: TweenId) -> Vec<TweenEvent> {
        let Some(tween) = self.tweens.get_mut(&id.0) else {
            return Vec::new();
        };
        if tween.state.is_terminal() {
            return Vec::new();
        }
        tween.state = PlaybackState::Cancelled;
        tween.play_clock = 0.0;
        tween.delay_clock = 0.0;
        let target = tween.target;
        let keys = tween.keys().collect::<Vec<_>>();
        tween.release();
        for key in keys {
            if self.owners.get(&key) == Some(&id) {
                self.owners.remove(&key);
            }
        }
        vec![TweenEvent {
            tween: id,
            target,
            state: PlaybackState::Cancelled,
        }]
    }

    /// Advances every active tween by one frame's `frameDelta` and applies
    /// its channel writes to `source`.
    ///
    /// Tweens are processed in creation order. A tween whose target no
    /// longer exists is cancelled with `Completed(Cancelled)` instead of
    /// being updated.
    pub fn advance(&mut self, frame_delta: f32, source: &mut impl PropertySource) -> TweenAdvance {
        let mut result = TweenAdvance::default();
        let ids = self.tweens.keys().copied().collect::<Vec<_>>();
        for raw in ids {
            let id = TweenId(raw);
            let destroyed = {
                let tween = &self.tweens[&raw];
                tween.state.is_active() && !source.exists(tween.target)
            };
            if destroyed {
                result.events.extend(self.cancel_tween(id));
                continue;
            }
            let Some(tween) = self.tweens.get_mut(&raw) else {
                continue;
            };
            let (target, update) = (tween.target, tween.advance(frame_delta));
            for (property, value) in update.writes {
                source.write(target, &property, value.clone());
                result.writes.push(TweenWrite {
                    tween: id,
                    target,
                    property,
                    value,
                });
            }
            if update.completed {
                result.events.push(TweenEvent {
                    tween: id,
                    target,
                    state: PlaybackState::Completed,
                });
                if let Some(tween) = self.tweens.get_mut(&raw) {
                    let keys = tween.keys().collect::<Vec<_>>();
                    for key in keys {
                        if self.owners.get(&key) == Some(&id) {
                            self.owners.remove(&key);
                        }
                    }
                }
            }
        }
        result
    }
}
