//! Tweening and skeletal animation: easing curves, tween timelines, keyframe
//! pose evaluation and blending (dom-independent).
//!
//! The crate is independent of `rbx-dom`. It models the observable behaviour
//! in `docs/spec/tween-animation.md` over plain ids:
//!
//! - [`easing`] holds every `EasingStyle`/`EasingDirection` curve, the pose
//!   easing styles, and the pure `GetValue` function.
//! - [`tween_info`] is the immutable `TweenInfo` value with its construction
//!   validation.
//! - [`value`] holds the property-value model and the per-type interpolation
//!   rules for the tweenable types.
//! - [`tween`] is the tween timeline state machine and the
//!   `(target, property)` channel-ownership registry. The host advances it
//!   with an explicit `frameDelta` and supplies property reads and writes
//!   through [`tween::PropertySource`].
//! - [`sequence`] holds `KeyframeSequence`/`Keyframe`/`Pose` data and pose
//!   evaluation.
//! - [`track`] is the `AnimationTrack` state machine (fades, speed, looping,
//!   markers and events).
//! - [`animator`] manages tracks, blends poses with the priority budget and
//!   produces the per-joint `Motor6D.Transform` values.
//!
//! An [`animator::Rig`] maps the blended transforms back onto part
//! `CFrame`s with the joint equation. A host maps instance ids and part names
//! onto these plain structures; that wiring belongs to the `player` crate.

#![warn(missing_docs)]

pub mod anim_error;
pub mod animator;
pub mod easing;
pub mod error;
pub mod sequence;
pub mod track;
pub mod tween;
pub mod tween_info;
pub mod value;

pub use anim_error::AnimError;
pub use animator::{AnimationStep, Animator, Motor6D, Rig, RigPart};
pub use easing::{
    EasingDirection, EasingStyle, NoCurveError, PoseEasingDirection, PoseEasingStyle, get_value,
    pose_ease,
};
pub use error::TweenError;
pub use sequence::{
    AnimationDataError, AnimationPriority, DEFAULT_KEYFRAME_NAME, Keyframe, KeyframeMarker,
    KeyframeSequence, Pose,
};
pub use track::{AnimationEvent, AnimationTrack, TrackId, TrackState};
pub use tween::{
    ChannelSpec, PlaybackState, PropertySource, PropertyStore, TargetId, Tween, TweenAdvance,
    TweenEvent, TweenId, TweenService, TweenWrite,
};
pub use tween_info::{Optional, TweenInfo, TweenInfoArgs, TweenInfoError};
pub use value::{EnumItem, PropertyKind, PropertyValue, TweenValue};
