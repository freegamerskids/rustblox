//! `AnimationTrack`: playback state, weight fades, time advance, looping and
//! events.
//!
//! A track owns an immutable snapshot of its clip (`SequenceData`) and is
//! advanced with an explicit `simDelta`; see
//! `docs/spec/tween-animation.md` sections 8 and 10.2.

use crate::anim_error::AnimError;
use crate::sequence::{AnimationPriority, DEFAULT_KEYFRAME_NAME, PosePath, SequenceData};
use std::collections::BTreeMap;

use rbx_math::CFrame;

/// Tolerance for comparing accumulated animation times, in seconds.
///
/// The value is slightly larger than the spec's `1e-6` accumulation budget so
/// that a boundary reached by many `simDelta` additions still clamps or
/// wraps on the intended update.
const TIME_EPSILON: f32 = 1e-5;

/// Identifies an animation track inside one [`crate::Animator`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TrackId(pub u64);

/// The observable state of an `AnimationTrack`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrackState {
    /// Created by `LoadAnimation`, never played.
    Loaded,
    /// `Play` has succeeded and the track has not stopped.
    Playing,
    /// `Stop` was called; the weight is fading out and the pose is frozen.
    Stopping,
    /// The weight reached zero; the track no longer affects the rig.
    Ended,
}

/// An event produced by animation playback.
#[derive(Debug, Clone, PartialEq)]
pub enum AnimationEvent {
    /// `Animator.AnimationPlayed`.
    AnimationPlayed {
        /// The track that was played.
        track: TrackId,
    },
    /// `AnimationTrack.KeyframeReached` with a non-default keyframe name.
    KeyframeReached {
        /// The track that crossed the keyframe.
        track: TrackId,
        /// The keyframe name.
        name: String,
    },
    /// A marker's `GetMarkerReachedSignal` firing.
    MarkerReached {
        /// The track that crossed the keyframe.
        track: TrackId,
        /// The marker name (its signal).
        marker: String,
        /// The marker's `Value` string.
        value: String,
    },
    /// `AnimationTrack.DidLoop`.
    DidLoop {
        /// The track that wrapped.
        track: TrackId,
    },
    /// `AnimationTrack.Stopped`.
    Stopped {
        /// The track that stopped.
        track: TrackId,
    },
    /// `AnimationTrack.Ended`.
    Ended {
        /// The track whose weight reached zero.
        track: TrackId,
    },
}

/// One track's contribution to an animation update.
#[derive(Debug, Default)]
pub(crate) struct TrackStep {
    /// Events in firing order.
    pub(crate) events: Vec<AnimationEvent>,
    /// The pose time and the weight to use for this update's blend.
    pub(crate) pose: Option<(f32, f32)>,
}

/// One `AnimationTrack`.
#[derive(Debug, Clone)]
pub struct AnimationTrack {
    id: TrackId,
    animation_id: String,
    sequence: SequenceData,
    length: f32,
    looped: bool,
    priority: AnimationPriority,
    speed: f32,
    time_position: f32,
    is_playing: bool,
    weight_current: f32,
    weight_target: f32,
    fade_start: f32,
    fade_elapsed: f32,
    fade_duration: f32,
    state: TrackState,
    cursor: f32,
}

impl AnimationTrack {
    /// Builds a track over a validated snapshot.
    pub(crate) fn new(id: TrackId, animation_id: String, sequence: SequenceData) -> Self {
        let length = sequence.length();
        Self {
            id,
            animation_id,
            looped: sequence.looped(),
            priority: sequence.priority(),
            sequence,
            length,
            speed: 1.0,
            time_position: 0.0,
            is_playing: false,
            weight_current: 0.0,
            weight_target: 1.0,
            fade_start: 0.0,
            fade_elapsed: 0.0,
            fade_duration: 0.0,
            state: TrackState::Loaded,
            cursor: -TIME_EPSILON,
        }
    }

    /// The track id.
    pub const fn id(&self) -> TrackId {
        self.id
    }

    /// The resolved `Animation.AnimationId` this track was loaded from.
    pub fn animation_id(&self) -> &str {
        &self.animation_id
    }

    /// The clip length.
    pub const fn length(&self) -> f32 {
        self.length
    }

    /// The `Looped` property.
    pub const fn looped(&self) -> bool {
        self.looped
    }

    /// Sets `Looped`; a change takes effect at the next loop boundary.
    pub fn set_looped(&mut self, looped: bool) {
        self.looped = looped;
    }

    /// The `Priority` property.
    pub const fn priority(&self) -> AnimationPriority {
        self.priority
    }

    /// Sets `Priority`; a change takes effect at the next blend.
    pub fn set_priority(&mut self, priority: AnimationPriority) {
        self.priority = priority;
    }

    /// The `Speed` property.
    pub const fn speed(&self) -> f32 {
        self.speed
    }

    /// `AnimationTrack.TimePosition`.
    pub const fn time_position(&self) -> f32 {
        self.time_position
    }

    /// `AnimationTrack.WeightCurrent`.
    pub const fn weight_current(&self) -> f32 {
        self.weight_current
    }

    /// `AnimationTrack.WeightTarget`.
    pub const fn weight_target(&self) -> f32 {
        self.weight_target
    }

    /// `AnimationTrack.IsPlaying`.
    pub const fn is_playing(&self) -> bool {
        self.is_playing
    }

    /// The internal playback state.
    pub const fn state(&self) -> TrackState {
        self.state
    }

    /// The earliest keyframe time with the given name.
    ///
    /// # Errors
    ///
    /// Returns [`AnimError::UnknownKeyframe`] when no keyframe has the name.
    pub fn time_of_keyframe(&self, name: &str) -> Result<f32, AnimError> {
        self.sequence
            .time_of_keyframe(name)
            .ok_or_else(|| AnimError::UnknownKeyframe(name.to_owned()))
    }

    /// Evaluates every pose channel at `time`.
    pub(crate) fn evaluate(&self, time: f32) -> BTreeMap<PosePath, CFrame> {
        self.sequence.evaluate(time)
    }

    /// Starts or restarts playback.
    pub(crate) fn play(&mut self, fade_time: f32, weight: f32, speed: f32) {
        self.time_position = 0.0;
        self.cursor = -TIME_EPSILON;
        self.speed = sanitize_speed(speed);
        self.is_playing = true;
        self.state = TrackState::Playing;
        self.weight_target = sanitize_weight(weight);
        self.fade_start = self.weight_current;
        self.fade_elapsed = 0.0;
        self.fade_duration = sanitize_fade(fade_time);
        if self.fade_duration <= 0.0 {
            self.weight_current = self.weight_target;
        }
    }

    /// Starts the stop fade. Returns whether the track ended immediately.
    pub(crate) fn stop(&mut self, fade_time: f32) -> bool {
        if matches!(
            self.state,
            TrackState::Loaded | TrackState::Stopping | TrackState::Ended
        ) {
            return false;
        }
        self.is_playing = false;
        self.state = TrackState::Stopping;
        self.weight_target = 0.0;
        self.fade_start = self.weight_current;
        self.fade_elapsed = 0.0;
        self.fade_duration = sanitize_fade(fade_time);
        if self.fade_duration <= 0.0 {
            self.weight_current = 0.0;
            self.state = TrackState::Ended;
            return true;
        }
        false
    }

    /// Adjusts the target weight while playing.
    pub(crate) fn adjust_weight(&mut self, weight: f32, fade_time: f32) {
        if self.state != TrackState::Playing {
            return;
        }
        self.weight_target = sanitize_weight(weight);
        self.fade_start = self.weight_current;
        self.fade_elapsed = 0.0;
        self.fade_duration = sanitize_fade(fade_time);
        if self.fade_duration <= 0.0 {
            self.weight_current = self.weight_target;
        }
    }

    /// Adjusts the speed while playing.
    pub(crate) fn adjust_speed(&mut self, speed: f32) {
        if self.state == TrackState::Playing {
            self.speed = sanitize_speed(speed);
        }
    }

    /// Repositions playback without firing events. Only effective while
    /// playing.
    pub(crate) fn set_time_position(&mut self, time: f32) {
        if self.state != TrackState::Playing {
            return;
        }
        let time = time.max(0.0).min(self.length);
        self.time_position = time;
        self.cursor = time;
    }

    /// Advances weight and time by one simulation step.
    pub(crate) fn step(&mut self, dt: f32) -> TrackStep {
        let mut events = Vec::new();
        if matches!(self.state, TrackState::Loaded | TrackState::Ended) {
            return TrackStep::default();
        }
        self.advance_weight(dt);
        if self.state == TrackState::Stopping {
            if self.weight_current <= 0.0 {
                self.weight_current = 0.0;
                self.is_playing = false;
                self.state = TrackState::Ended;
                events.push(AnimationEvent::Ended { track: self.id });
                return TrackStep { events, pose: None };
            }
            return TrackStep {
                events,
                pose: Some((self.time_position, self.weight_current)),
            };
        }

        // A zero-length clip ends after its first update, looped or not.
        if self.length <= 0.0 {
            let indices = self.sequence.forward_indices(self.cursor, 0.0, true, true);
            self.emit(&indices, &mut events);
            self.time_position = 0.0;
            self.cursor = 0.0;
            let weight = self.weight_current;
            self.finish(&mut events);
            return TrackStep {
                events,
                pose: Some((0.0, weight)),
            };
        }

        let advance = dt * self.speed;
        if advance > 0.0 {
            let mut new_time = self.time_position + advance;
            let mut from = self.cursor;
            let mut wrapped = false;
            if self.looped {
                while new_time >= self.length - TIME_EPSILON {
                    let indices = self
                        .sequence
                        .forward_indices(from, self.length, wrapped, true);
                    self.emit(&indices, &mut events);
                    events.push(AnimationEvent::DidLoop { track: self.id });
                    new_time -= self.length;
                    if new_time < 0.0 {
                        new_time = 0.0;
                    }
                    from = 0.0;
                    wrapped = true;
                }
                let indices = self.sequence.forward_indices(from, new_time, wrapped, true);
                self.emit(&indices, &mut events);
                self.time_position = new_time;
                self.cursor = new_time;
            } else if new_time >= self.length - TIME_EPSILON {
                new_time = self.length;
                let indices = self
                    .sequence
                    .forward_indices(from, self.length, false, true);
                self.emit(&indices, &mut events);
                self.time_position = new_time;
                self.cursor = new_time;
                let weight = self.weight_current;
                self.finish(&mut events);
                return TrackStep {
                    events,
                    pose: Some((new_time, weight)),
                };
            } else {
                let indices = self.sequence.forward_indices(from, new_time, false, true);
                self.emit(&indices, &mut events);
                self.time_position = new_time;
                self.cursor = new_time;
            }
        } else if advance < 0.0 {
            let mut new_time = self.time_position + advance;
            if self.looped {
                let mut upper = self.cursor;
                let mut wrapped = false;
                while new_time <= 0.0 {
                    let indices = self.sequence.reverse_indices(0.0, upper, true, wrapped);
                    self.emit(&indices, &mut events);
                    events.push(AnimationEvent::DidLoop { track: self.id });
                    new_time += self.length;
                    if new_time > self.length {
                        new_time = self.length;
                    }
                    upper = self.length;
                    wrapped = true;
                }
                let indices = self
                    .sequence
                    .reverse_indices(new_time, upper, true, wrapped);
                self.emit(&indices, &mut events);
                self.time_position = new_time;
                self.cursor = new_time;
            } else if new_time <= TIME_EPSILON {
                new_time = 0.0;
                let indices = self.sequence.reverse_indices(0.0, self.cursor, true, false);
                self.emit(&indices, &mut events);
                self.time_position = new_time;
                self.cursor = new_time;
                let weight = self.weight_current;
                self.finish(&mut events);
                return TrackStep {
                    events,
                    pose: Some((new_time, weight)),
                };
            } else {
                let indices = self
                    .sequence
                    .reverse_indices(new_time, self.cursor, true, false);
                self.emit(&indices, &mut events);
                self.time_position = new_time;
                self.cursor = new_time;
            }
        }

        TrackStep {
            events,
            pose: Some((self.time_position, self.weight_current)),
        }
    }

    /// Advances the weight ramp by `dt`.
    fn advance_weight(&mut self, dt: f32) {
        if self.fade_duration > 0.0 && self.weight_current != self.weight_target {
            self.fade_elapsed += dt;
            if self.fade_elapsed >= self.fade_duration - TIME_EPSILON {
                self.weight_current = self.weight_target;
            } else {
                let fraction = (self.fade_elapsed / self.fade_duration).clamp(0.0, 1.0);
                self.weight_current =
                    self.fade_start + (self.weight_target - self.fade_start) * fraction;
            }
        } else {
            self.weight_current = self.weight_target;
        }
    }

    /// Emits marker and keyframe events for the given keyframe indices.
    fn emit(&self, indices: &[usize], events: &mut Vec<AnimationEvent>) {
        for &index in indices {
            let keyframe = &self.sequence.keyframes[index];
            for (name, value) in &keyframe.markers {
                events.push(AnimationEvent::MarkerReached {
                    track: self.id,
                    marker: name.clone(),
                    value: value.clone(),
                });
            }
            if keyframe.name != DEFAULT_KEYFRAME_NAME {
                events.push(AnimationEvent::KeyframeReached {
                    track: self.id,
                    name: keyframe.name.clone(),
                });
            }
        }
    }

    /// Ends the track with the implicit zero fade.
    fn finish(&mut self, events: &mut Vec<AnimationEvent>) {
        self.is_playing = false;
        self.weight_current = 0.0;
        self.weight_target = 0.0;
        self.state = TrackState::Ended;
        events.push(AnimationEvent::Stopped { track: self.id });
        events.push(AnimationEvent::Ended { track: self.id });
    }
}

/// Clamps a fade duration; `NaN` and negatives become zero.
fn sanitize_fade(value: f32) -> f32 {
    if value.is_nan() { 0.0 } else { value.max(0.0) }
}

/// Clamps a weight; `NaN` and negatives become zero.
fn sanitize_weight(value: f32) -> f32 {
    if value.is_nan() { 0.0 } else { value.max(0.0) }
}

/// Rejects a non-finite speed by freezing time.
fn sanitize_speed(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}
