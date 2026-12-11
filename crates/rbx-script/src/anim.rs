//! The tween and skeletal-animation boundary between the script host and an
//! engine.
//!
//! `TweenService` and `Animator` cannot be implemented by this crate: tween
//! timelines, pose evaluation and the joint update live in `rbx-anim`, and
//! writing the resulting properties requires the instance tree. The
//! integration layer supplies an implementation through [`AnimProvider`].
//!
//! Values cross the boundary by id and [`rbx_variant::Variant`]. The host
//! defers every property write until the provider borrow is released, so a
//! `Changed` handler can call back into the tween or animation surface
//! without re-entering a borrowed provider.
//!
//! When no provider is installed, the tween and animation members raise
//! [`AnimError::NoProvider`].

use std::error::Error;
use std::fmt;

use rbx_variant::{Ref, Variant};

/// The six immutable settings of a `TweenInfo`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TweenInfoSpec {
    /// Duration of one leg, in seconds.
    pub time: f64,
    /// The `EasingStyle` enum value.
    pub easing_style: u32,
    /// The `EasingDirection` enum value.
    pub easing_direction: u32,
    /// Additional cycles after the first; a negative value repeats forever.
    pub repeat_count: i32,
    /// Whether each cycle contains a reverse leg.
    pub reverses: bool,
    /// Delay before the first leg, in seconds.
    pub delay_time: f64,
}

impl Default for TweenInfoSpec {
    fn default() -> Self {
        Self {
            time: 1.0,
            easing_style: 3,
            easing_direction: 1,
            repeat_count: 0,
            reverses: false,
            delay_time: 0.0,
        }
    }
}

/// Identifies one tween registered with a provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TweenHandle(pub u64);

/// Identifies one animation track registered with a provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TrackHandle(pub u64);

/// The six `PlaybackState` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlaybackState {
    /// Created, never played.
    Begin,
    /// Played, waiting out the delay.
    Delayed,
    /// A leg is running.
    Playing,
    /// Paused by script.
    Paused,
    /// The final leg reached its endpoint.
    Completed,
    /// Cancelled by script, a conflicting tween or a destroyed target.
    Cancelled,
}

impl PlaybackState {
    /// The enum item value.
    pub const fn value(self) -> u32 {
        match self {
            Self::Begin => 0,
            Self::Delayed => 1,
            Self::Playing => 2,
            Self::Paused => 3,
            Self::Completed => 4,
            Self::Cancelled => 5,
        }
    }

    /// The enum item name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Begin => "Begin",
            Self::Delayed => "Delayed",
            Self::Playing => "Playing",
            Self::Paused => "Paused",
            Self::Completed => "Completed",
            Self::Cancelled => "Cancelled",
        }
    }
}

/// One `Tween.Completed` occurrence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TweenEvent {
    /// The tween that ended.
    pub tween: TweenHandle,
    /// `Completed` or `Cancelled`.
    pub state: PlaybackState,
}

/// One property write a provider computed but did not apply.
///
/// The host applies these after dropping the provider borrow, so a property
/// change handler never re-enters a borrowed provider.
#[derive(Debug, Clone, PartialEq)]
pub struct AnimWrite {
    /// The target instance.
    pub target: Ref,
    /// The property name.
    pub property: String,
    /// The new value.
    pub value: Variant,
}

impl AnimWrite {
    /// Builds a deferred property write.
    pub fn new(target: Ref, property: impl Into<String>, value: Variant) -> Self {
        Self {
            target,
            property: property.into(),
            value,
        }
    }
}

/// Everything one tween update contributes to a frame.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TweenAdvance {
    /// Completion events, in tween creation order.
    pub events: Vec<TweenEvent>,
    /// Channel writes, in creation and channel order.
    pub writes: Vec<AnimWrite>,
}

/// One animation playback event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnimationEvent {
    /// `Animator.AnimationPlayed`.
    AnimationPlayed {
        /// The track that was played.
        track: TrackHandle,
    },
    /// `AnimationTrack.KeyframeReached` with a non-default keyframe name.
    KeyframeReached {
        /// The track that crossed the keyframe.
        track: TrackHandle,
        /// The keyframe name.
        name: String,
    },
    /// A marker signal firing.
    MarkerReached {
        /// The track that crossed the marker's keyframe.
        track: TrackHandle,
        /// The marker's signal name.
        marker: String,
        /// The marker's string value.
        value: String,
    },
    /// `AnimationTrack.DidLoop`.
    DidLoop {
        /// The track that wrapped.
        track: TrackHandle,
    },
    /// `AnimationTrack.Stopped`.
    Stopped {
        /// The track that stopped.
        track: TrackHandle,
    },
    /// `AnimationTrack.Ended`.
    Ended {
        /// The track whose weight reached zero.
        track: TrackHandle,
    },
}

/// Everything one animation update contributes to a frame.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AnimationAdvance {
    /// Events in firing order.
    pub events: Vec<AnimationEvent>,
    /// `Motor6D.Transform` writes, in joint order.
    pub writes: Vec<AnimWrite>,
}

/// A read-only snapshot of one `AnimationTrack`.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackInfo {
    /// The owning `Animator` instance.
    pub animator: Ref,
    /// The `Animation` instance the track was loaded from.
    pub animation: Ref,
    /// The clip length in seconds.
    pub length: f32,
    /// The `Looped` property.
    pub looped: bool,
    /// The `AnimationPriority` enum value.
    pub priority: u32,
    /// The playback speed.
    pub speed: f32,
    /// The current time position in seconds.
    pub time_position: f32,
    /// The `IsPlaying` property.
    pub is_playing: bool,
    /// The current blend weight.
    pub weight_current: f32,
    /// The target blend weight.
    pub weight_target: f32,
}

/// Why a tween or animation operation failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnimError {
    /// The context has no [`AnimProvider`].
    NoProvider,
    /// An argument is not usable by the provider.
    InvalidArgument(String),
    /// A goal names a property the target does not declare.
    UnknownProperty {
        /// The target's class.
        class: String,
        /// The property name.
        property: String,
    },
    /// A goal value's type differs from the property's declared type.
    TypeMismatch {
        /// The property name.
        property: String,
        /// The declared type, in the provider's terms.
        expected: String,
        /// The supplied value's type.
        given: String,
    },
    /// The property exists with the matching type but cannot be tweened.
    UnsupportedType {
        /// The property name.
        property: String,
        /// The value type.
        value_type: String,
    },
    /// The `Animation` has no resolvable keyframe data.
    AnimationNotResolved,
    /// The `Animator` is not inside `Workspace`.
    NotInWorkspace,
    /// A `KeyframeSequence` holds a non-finite time or transform.
    InvalidAnimationData(String),
    /// No tween has this handle.
    UnknownTween(u64),
    /// No track has this handle.
    UnknownTrack(u64),
    /// No keyframe has this name.
    UnknownKeyframe(String),
}

impl fmt::Display for AnimError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoProvider => formatter.write_str(
                "tweens and animations require an animation provider, and this script host has none",
            ),
            Self::InvalidArgument(message) => formatter.write_str(message),
            Self::UnknownProperty { class, property } => {
                write!(formatter, "{property} is not a property of {class}")
            }
            Self::TypeMismatch {
                property,
                expected,
                given,
            } => write!(
                formatter,
                "property {property} cannot be tweened due to type mismatch \
                 (property is a {expected}, but given type is {given})"
            ),
            Self::UnsupportedType {
                property,
                value_type,
            } => write!(
                formatter,
                "property {property} of type {value_type} cannot be tweened"
            ),
            Self::AnimationNotResolved => {
                formatter.write_str("the animation has no resolvable keyframe data")
            }
            Self::NotInWorkspace => {
                formatter.write_str("the animator must be a descendant of Workspace")
            }
            Self::InvalidAnimationData(message) => {
                write!(formatter, "invalid animation data: {message}")
            }
            Self::UnknownTween(handle) => write!(formatter, "no tween with handle {handle}"),
            Self::UnknownTrack(handle) => write!(formatter, "no track with handle {handle}"),
            Self::UnknownKeyframe(name) => write!(formatter, "no keyframe named {name:?}"),
        }
    }
}

impl Error for AnimError {}

/// The tween and animation implementation installed by the integration layer.
///
/// Every method that writes a property returns the writes instead of applying
/// them, so the host can drop the provider borrow before dispatching change
/// signals.
pub trait AnimProvider {
    /// Validates a goal table and records a tween without writing or playing.
    fn create_tween(
        &mut self,
        target: Ref,
        info: &TweenInfoSpec,
        goals: &[(String, Variant)],
    ) -> Result<TweenHandle, AnimError>;

    /// Starts or resumes a tween, returning the `Completed(Cancelled)` events
    /// of any tweens it displaces.
    fn play_tween(&mut self, tween: TweenHandle) -> Result<Vec<TweenEvent>, AnimError>;

    /// Pauses a playing tween.
    fn pause_tween(&mut self, tween: TweenHandle) -> Result<(), AnimError>;

    /// Cancels a tween, returning its `Completed(Cancelled)` event, if any.
    fn cancel_tween(&mut self, tween: TweenHandle) -> Result<Vec<TweenEvent>, AnimError>;

    /// The current playback state.
    fn tween_state(&mut self, tween: TweenHandle) -> Option<PlaybackState>;

    /// Evaluates the easing curve for `TweenService:GetValue`.
    fn get_value(
        &mut self,
        alpha: f32,
        easing_style: u32,
        easing_direction: u32,
    ) -> Result<f32, AnimError>;

    /// Advances every active tween by one `frameDelta`.
    fn advance_tweens(&mut self, frame_delta: f64) -> TweenAdvance;

    /// Resolves an `Animation` and snapshots it as a new track.
    fn load_animation(&mut self, animator: Ref, animation: Ref) -> Result<TrackHandle, AnimError>;

    /// A read-only snapshot of one track.
    fn track_info(&mut self, track: TrackHandle) -> Option<TrackInfo>;

    /// Plays or restarts a track.
    fn play_track(
        &mut self,
        track: TrackHandle,
        fade_time: f64,
        weight: f32,
        speed: f32,
    ) -> Result<Vec<AnimationEvent>, AnimError>;

    /// Stops a track and starts its fade-out.
    fn stop_track(
        &mut self,
        track: TrackHandle,
        fade_time: f64,
    ) -> Result<Vec<AnimationEvent>, AnimError>;

    /// Sets a track's playback speed while it is playing.
    fn adjust_track_speed(&mut self, track: TrackHandle, speed: f32) -> Result<(), AnimError>;

    /// Fades a playing track's weight toward `weight`.
    fn adjust_track_weight(
        &mut self,
        track: TrackHandle,
        weight: f32,
        fade_time: f64,
    ) -> Result<(), AnimError>;

    /// Repositions playback without firing events.
    fn set_track_time(&mut self, track: TrackHandle, time: f32) -> Result<(), AnimError>;

    /// Sets the `Looped` property.
    fn set_track_looped(&mut self, track: TrackHandle, looped: bool) -> Result<(), AnimError>;

    /// Sets the `Priority` property.
    fn set_track_priority(&mut self, track: TrackHandle, priority: u32) -> Result<(), AnimError>;

    /// The earliest keyframe time with the given name.
    fn track_marker_time(&mut self, track: TrackHandle, name: &str) -> Result<f32, AnimError>;

    /// The animator's active tracks in creation order.
    fn playing_tracks(&mut self, animator: Ref) -> Vec<TrackHandle>;

    /// Advances every active track by one `simDelta` and blends its pose.
    fn advance_animations(&mut self, sim_delta: f64) -> AnimationAdvance;

    /// Applies the pending joint transforms after `PreSimulation`.
    fn apply_animation_transforms(&mut self) -> Vec<AnimWrite>;
}
