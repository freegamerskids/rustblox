//! The `Animator`: track management, priority-budgeted pose blending and the
//! Motor6D transform output.
//!
//! The animator is independent of `rbx-dom`. A host supplies a [`Rig`]: plain
//! part names with their current `CFrame`s and Motor6D joints in depth-first
//! order. Animation updates are advanced with an explicit `simDelta` and
//! return the blended `Transform` of every animated joint, keyed by the
//! joint's `Part1` name, plus the frame's events and root-motion values. See
//! `docs/spec/tween-animation.md` sections 8, 9 and 10.2.

use std::collections::{BTreeMap, BTreeSet};

use rbx_math::{CFrame, Vector3};

use crate::anim_error::AnimError;
use crate::sequence::{AnimationPriority, KeyframeSequence, PosePath, SequenceData};
use crate::track::{AnimationEvent, AnimationTrack, TrackId, TrackState};

/// One part of a rig: a name and its current world `CFrame`.
#[derive(Debug, Clone, PartialEq)]
pub struct RigPart {
    /// The part name, matched against pose names.
    pub name: String,
    /// The part's current world transform.
    pub cframe: CFrame,
}

impl RigPart {
    /// Builds a rig part.
    pub fn new(name: impl Into<String>, cframe: CFrame) -> Self {
        Self {
            name: name.into(),
            cframe,
        }
    }
}

/// One `Motor6D` joint of a rig.
///
/// `part0` and `part1` are `None` when the corresponding property is unset;
/// an unset or disabled joint is not animated.
#[derive(Debug, Clone, PartialEq)]
pub struct Motor6D {
    /// The `Part0` name.
    pub part0: Option<String>,
    /// The `Part1` name.
    pub part1: Option<String>,
    /// The rest arrangement for `Part0`.
    pub c0: CFrame,
    /// The rest arrangement for `Part1`.
    pub c1: CFrame,
    /// Whether the joint is enabled.
    pub enabled: bool,
}

impl Motor6D {
    /// Builds an enabled joint.
    pub fn new(part0: impl Into<String>, part1: impl Into<String>, c0: CFrame, c1: CFrame) -> Self {
        Self {
            part0: Some(part0.into()),
            part1: Some(part1.into()),
            c0,
            c1,
            enabled: true,
        }
    }

    /// Sets whether the joint is enabled.
    pub fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

/// A rig description: named parts and Motor6D joints in depth-first order.
#[derive(Debug, Clone, Default)]
pub struct Rig {
    parts: Vec<RigPart>,
    joints: Vec<Motor6D>,
}

impl Rig {
    /// Builds a rig from parts and joints.
    ///
    /// Joints must be in depth-first order (a parent joint before any joint
    /// whose `Part0` is its `Part1`) so posed transforms compose correctly.
    pub fn new(parts: Vec<RigPart>, joints: Vec<Motor6D>) -> Self {
        Self { parts, joints }
    }

    /// The rig's parts.
    pub fn parts(&self) -> &[RigPart] {
        &self.parts
    }

    /// The rig's joints, in depth-first order.
    pub fn joints(&self) -> &[Motor6D] {
        &self.joints
    }

    /// A part's current world transform.
    pub fn part_cframe(&self, name: &str) -> Option<CFrame> {
        self.parts
            .iter()
            .find(|part| part.name == name)
            .map(|part| part.cframe)
    }

    /// Assigns a part's transform. Returns whether the part exists.
    pub fn set_part_cframe(&mut self, name: &str, cframe: CFrame) -> bool {
        if let Some(part) = self.parts.iter_mut().find(|part| part.name == name) {
            part.cframe = cframe;
            true
        } else {
            false
        }
    }

    /// Applies blended joint transforms with the joint equation
    /// `Part1.CFrame = Part0.CFrame * C0 * Transform * C1:Inverse()`.
    ///
    /// Joints are processed in their stored depth-first order, so a child
    /// joint reads the parent's freshly updated `Part1.CFrame`.
    pub fn apply_transforms(&mut self, transforms: &BTreeMap<String, CFrame>) {
        let joints = self.joints.clone();
        for joint in &joints {
            let (Some(part0), Some(part1)) = (&joint.part0, &joint.part1) else {
                continue;
            };
            let Some(transform) = transforms.get(part1) else {
                continue;
            };
            let Some(part0_cframe) = self.part_cframe(part0) else {
                continue;
            };
            let part1_cframe = part0_cframe * joint.c0 * *transform * joint.c1.inverse();
            self.set_part_cframe(part1, part1_cframe);
        }
    }

    /// Applies an animation step's transforms.
    pub fn apply(&mut self, step: &AnimationStep) {
        self.apply_transforms(&step.transforms);
    }
}

/// The result of one animation update.
#[derive(Debug, Clone)]
pub struct AnimationStep {
    /// The blended `Motor6D.Transform` of every animated joint, keyed by the
    /// joint's `Part1` name.
    pub transforms: BTreeMap<String, CFrame>,
    /// Events in firing order.
    pub events: Vec<AnimationEvent>,
    /// The blended root pose.
    pub root_motion: CFrame,
    /// The total weight assigned to the root channel, clamped to `[0, 1]`.
    pub root_motion_weight: f32,
}

impl Default for AnimationStep {
    fn default() -> Self {
        Self {
            transforms: BTreeMap::new(),
            events: Vec::new(),
            root_motion: CFrame::IDENTITY,
            root_motion_weight: 0.0,
        }
    }
}

/// Owns the animation tracks of one rig.
#[derive(Debug, Default)]
pub struct Animator {
    tracks: Vec<AnimationTrack>,
    next_track_id: u64,
}

impl Animator {
    /// An animator with no tracks.
    pub fn new() -> Self {
        Self::default()
    }

    /// Snapshots a resolved sequence as a new track.
    ///
    /// Every call creates a new track; tracks are never reused. Editing the
    /// source sequence afterwards does not affect the track.
    ///
    /// # Errors
    ///
    /// Returns [`AnimError::InvalidAnimationData`] when a keyframe time or a
    /// pose `CFrame` is not finite.
    pub fn load_animation(
        &mut self,
        animation_id: impl Into<String>,
        sequence: &KeyframeSequence,
    ) -> Result<TrackId, AnimError> {
        let data = SequenceData::compile(sequence).map_err(AnimError::InvalidAnimationData)?;
        let id = TrackId(self.next_track_id);
        self.next_track_id += 1;
        self.tracks
            .push(AnimationTrack::new(id, animation_id.into(), data));
        Ok(id)
    }

    /// Every loaded track, including tracks that have ended.
    pub fn tracks(&self) -> &[AnimationTrack] {
        &self.tracks
    }

    /// A track by id.
    pub fn track(&self, id: TrackId) -> Option<&AnimationTrack> {
        self.tracks.iter().find(|track| track.id() == id)
    }

    /// A track by id, mutably.
    ///
    /// Mutating methods that are only meaningful while playing ignore calls
    /// in other states.
    pub fn track_mut(&mut self, id: TrackId) -> Option<&mut AnimationTrack> {
        self.tracks.iter_mut().find(|track| track.id() == id)
    }

    /// The first track whose `Animation.AnimationId` matches, in creation
    /// order. Searches stopped and ended tracks too.
    pub fn track_by_animation_id(&self, animation_id: &str) -> Option<TrackId> {
        self.tracks
            .iter()
            .find(|track| track.animation_id() == animation_id)
            .map(AnimationTrack::id)
    }

    /// Active tracks in creation order: played and not yet ended, including
    /// tracks that are fading out.
    pub fn get_playing_animation_tracks(&self) -> Vec<TrackId> {
        self.tracks
            .iter()
            .filter(|track| matches!(track.state(), TrackState::Playing | TrackState::Stopping))
            .map(AnimationTrack::id)
            .collect()
    }

    /// Plays or restarts a track and returns the `AnimationPlayed` event.
    ///
    /// # Errors
    ///
    /// Returns [`AnimError::UnknownTrack`] for an unknown id.
    pub fn play(
        &mut self,
        id: TrackId,
        fade_time: f32,
        weight: f32,
        speed: f32,
    ) -> Result<Vec<AnimationEvent>, AnimError> {
        let track = self
            .tracks
            .iter_mut()
            .find(|track| track.id() == id)
            .ok_or(AnimError::UnknownTrack(id))?;
        track.play(fade_time, weight, speed);
        Ok(vec![AnimationEvent::AnimationPlayed { track: id }])
    }

    /// Stops a track, firing `Stopped` immediately and `Ended` once its
    /// weight reaches zero. A loaded or ended track is unchanged.
    ///
    /// # Errors
    ///
    /// Returns [`AnimError::UnknownTrack`] for an unknown id.
    pub fn stop(&mut self, id: TrackId, fade_time: f32) -> Result<Vec<AnimationEvent>, AnimError> {
        let track = self
            .tracks
            .iter_mut()
            .find(|track| track.id() == id)
            .ok_or(AnimError::UnknownTrack(id))?;
        if matches!(
            track.state(),
            TrackState::Loaded | TrackState::Stopping | TrackState::Ended
        ) {
            return Ok(Vec::new());
        }
        let ended = track.stop(fade_time);
        let mut events = vec![AnimationEvent::Stopped { track: id }];
        if ended {
            events.push(AnimationEvent::Ended { track: id });
        }
        Ok(events)
    }

    /// Fades the weight toward `weight` while playing.
    ///
    /// # Errors
    ///
    /// Returns [`AnimError::UnknownTrack`] for an unknown id.
    pub fn adjust_weight(
        &mut self,
        id: TrackId,
        weight: f32,
        fade_time: f32,
    ) -> Result<(), AnimError> {
        let track = self
            .tracks
            .iter_mut()
            .find(|track| track.id() == id)
            .ok_or(AnimError::UnknownTrack(id))?;
        track.adjust_weight(weight, fade_time);
        Ok(())
    }

    /// Sets the playback speed while playing.
    ///
    /// # Errors
    ///
    /// Returns [`AnimError::UnknownTrack`] for an unknown id.
    pub fn adjust_speed(&mut self, id: TrackId, speed: f32) -> Result<(), AnimError> {
        let track = self
            .tracks
            .iter_mut()
            .find(|track| track.id() == id)
            .ok_or(AnimError::UnknownTrack(id))?;
        track.adjust_speed(speed);
        Ok(())
    }

    /// Repositions playback without firing events; effective only while
    /// playing.
    ///
    /// # Errors
    ///
    /// Returns [`AnimError::UnknownTrack`] for an unknown id.
    pub fn set_time_position(&mut self, id: TrackId, time: f32) -> Result<(), AnimError> {
        let track = self
            .tracks
            .iter_mut()
            .find(|track| track.id() == id)
            .ok_or(AnimError::UnknownTrack(id))?;
        track.set_time_position(time);
        Ok(())
    }

    /// Advances every active track by `sim_delta`, evaluates and blends the
    /// poses against `rig`, and returns the frame's events and transforms.
    pub fn advance(&mut self, sim_delta: f32, rig: &Rig) -> AnimationStep {
        let dt = if sim_delta.is_finite() {
            sim_delta.max(0.0)
        } else {
            0.0
        };
        let mut events = Vec::new();
        let mut samples: Vec<Sample> = Vec::new();
        for track in &mut self.tracks {
            if matches!(track.state(), TrackState::Loaded | TrackState::Ended) {
                continue;
            }
            let step = track.step(dt);
            events.extend(step.events);
            if let Some((time, weight)) = step.pose
                && weight > 0.0
            {
                samples.push(Sample {
                    priority: track.priority(),
                    weight,
                    channels: track.evaluate(time),
                });
            }
        }

        let mut transforms = BTreeMap::new();
        let mut matched: BTreeSet<PosePath> = BTreeSet::new();
        for joint in rig.joints() {
            if !joint.enabled {
                continue;
            }
            let (Some(part0), Some(part1)) = (&joint.part0, &joint.part1) else {
                continue;
            };
            let mut contributions = Vec::new();
            for sample in &samples {
                if let Some((path, cframe)) = select_channel(&sample.channels, part0, part1) {
                    contributions.push(Contribution {
                        weight: sample.weight,
                        priority: sample.priority,
                        cframe,
                    });
                    matched.insert(path.clone());
                }
            }
            if let Some((cframe, _)) = blend(&contributions) {
                transforms.insert(part1.clone(), cframe);
            }
        }

        let mut root_contributions = Vec::new();
        for sample in &samples {
            let root = sample
                .channels
                .iter()
                .find(|(path, _)| path.len() == 1 && !matched.contains(*path));
            if let Some((_, cframe)) = root {
                root_contributions.push(Contribution {
                    weight: sample.weight,
                    priority: sample.priority,
                    cframe: *cframe,
                });
            }
        }
        let (root_motion, root_motion_weight) =
            blend(&root_contributions).unwrap_or((CFrame::IDENTITY, 0.0));

        AnimationStep {
            transforms,
            events,
            root_motion,
            root_motion_weight,
        }
    }

    /// `Animator:StepAnimations(deltaTime)`: one manual animation update with
    /// the supplied delta.
    pub fn step_animations(&mut self, delta_time: f32, rig: &Rig) -> AnimationStep {
        self.advance(delta_time, rig)
    }
}

/// One track's evaluated pose for the current update.
#[derive(Debug)]
struct Sample {
    priority: AnimationPriority,
    weight: f32,
    channels: BTreeMap<PosePath, CFrame>,
}

/// One track's contribution to a joint or root blend.
#[derive(Debug, Clone, Copy)]
struct Contribution {
    weight: f32,
    priority: AnimationPriority,
    cframe: CFrame,
}

/// Selects the channel a joint receives.
///
/// A pose whose name is `part1` and whose parent pose name is `part0` is
/// preferred; a top-level pose named `part1` is accepted when no
/// parent-qualified pose exists. The first match in path order wins.
fn select_channel<'a>(
    channels: &'a BTreeMap<PosePath, CFrame>,
    part0: &str,
    part1: &str,
) -> Option<(&'a PosePath, CFrame)> {
    let mut fallback = None;
    for (path, cframe) in channels {
        if path.last().is_some_and(|name| name == part1) {
            if path.len() >= 2 && path[path.len() - 2] == part0 {
                return Some((path, *cframe));
            }
            if fallback.is_none() {
                fallback = Some((path, *cframe));
            }
        }
    }
    fallback
}

/// Blends one joint's contributions with the priority budget.
///
/// Returns the blended `CFrame` and the consumed weight (including the rest
/// remainder), or `None` when nothing contributes.
fn blend(contributions: &[Contribution]) -> Option<(CFrame, f32)> {
    let mut remaining = 1.0f32;
    let mut used: Vec<(f32, CFrame)> = Vec::new();
    for rank in (0..=6u8).rev() {
        let group: Vec<&Contribution> = contributions
            .iter()
            .filter(|contribution| {
                contribution.priority.rank() == rank && contribution.weight > 0.0
            })
            .collect();
        if group.is_empty() {
            continue;
        }
        let sum: f32 = group.iter().map(|contribution| contribution.weight).sum();
        if sum <= 0.0 {
            continue;
        }
        let take = sum.min(remaining);
        if take <= 0.0 {
            break;
        }
        for contribution in &group {
            used.push((contribution.weight * take / sum, contribution.cframe));
        }
        remaining -= take;
        if remaining <= 0.0 {
            remaining = 0.0;
            break;
        }
    }
    if used.is_empty() {
        return None;
    }
    let mut position = Vector3::ZERO;
    let reference = quaternion(used[0].1);
    let mut sum = Quat::ZERO;
    for (weight, cframe) in &used {
        position = position + cframe.position() * *weight;
        let mut q = quaternion(*cframe);
        if q.dot(reference) < 0.0 {
            q = q.negated();
        }
        sum = sum.add(q.scaled(*weight));
    }
    if remaining > 0.0 {
        let mut rest = Quat::IDENTITY;
        if rest.dot(reference) < 0.0 {
            rest = rest.negated();
        }
        sum = sum.add(rest.scaled(remaining));
    }
    let rotation = if sum.norm() < 1e-6 {
        reference
    } else {
        sum.normalized()
    };
    let cframe = CFrame::from_quaternion(
        position.x, position.y, position.z, rotation.x, rotation.y, rotation.z, rotation.w,
    );
    Some((cframe, (1.0 - remaining).clamp(0.0, 1.0)))
}

/// A unit quaternion in the `(x, y, z, w)` convention.
#[derive(Debug, Clone, Copy)]
struct Quat {
    x: f32,
    y: f32,
    z: f32,
    w: f32,
}

impl Quat {
    const ZERO: Self = Self {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        w: 0.0,
    };

    const IDENTITY: Self = Self {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        w: 1.0,
    };

    fn dot(self, other: Self) -> f32 {
        self.x * other.x + self.y * other.y + self.z * other.z + self.w * other.w
    }

    fn norm(self) -> f32 {
        self.dot(self).sqrt()
    }

    fn normalized(self) -> Self {
        let norm = self.norm();
        if norm < 1e-12 {
            Self::IDENTITY
        } else {
            Self {
                x: self.x / norm,
                y: self.y / norm,
                z: self.z / norm,
                w: self.w / norm,
            }
        }
    }

    fn add(self, other: Self) -> Self {
        Self {
            x: self.x + other.x,
            y: self.y + other.y,
            z: self.z + other.z,
            w: self.w + other.w,
        }
    }

    fn scaled(self, scale: f32) -> Self {
        Self {
            x: self.x * scale,
            y: self.y * scale,
            z: self.z * scale,
            w: self.w * scale,
        }
    }

    fn negated(self) -> Self {
        self.scaled(-1.0)
    }
}

/// Converts a rotation matrix to a unit quaternion.
fn quaternion(cframe: CFrame) -> Quat {
    let components = cframe.get_components();
    let (r00, r01, r02) = (components[3], components[4], components[5]);
    let (r10, r11, r12) = (components[6], components[7], components[8]);
    let (r20, r21, r22) = (components[9], components[10], components[11]);
    let trace = r00 + r11 + r22;
    let quat = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        Quat {
            x: (r21 - r12) / s,
            y: (r02 - r20) / s,
            z: (r10 - r01) / s,
            w: 0.25 * s,
        }
    } else if r00 > r11 && r00 > r22 {
        let s = (1.0 + r00 - r11 - r22).sqrt() * 2.0;
        Quat {
            x: 0.25 * s,
            y: (r01 + r10) / s,
            z: (r02 + r20) / s,
            w: (r21 - r12) / s,
        }
    } else if r11 > r22 {
        let s = (1.0 + r11 - r00 - r22).sqrt() * 2.0;
        Quat {
            x: (r01 + r10) / s,
            y: 0.25 * s,
            z: (r12 + r21) / s,
            w: (r02 - r20) / s,
        }
    } else {
        let s = (1.0 + r22 - r00 - r11).sqrt() * 2.0;
        Quat {
            x: (r02 + r20) / s,
            y: (r12 + r21) / s,
            z: 0.25 * s,
            w: (r10 - r01) / s,
        }
    };
    let finite =
        quat.x.is_finite() && quat.y.is_finite() && quat.z.is_finite() && quat.w.is_finite();
    if finite {
        quat.normalized()
    } else {
        Quat::IDENTITY
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn yaw(degrees: f32) -> CFrame {
        CFrame::angles(0.0, degrees.to_radians(), 0.0)
    }

    #[test]
    fn quaternion_round_trip() {
        let cframe = yaw(37.0);
        let q = quaternion(cframe);
        let rebuilt = CFrame::from_quaternion(0.0, 0.0, 0.0, q.x, q.y, q.z, q.w);
        assert!(rebuilt.fuzzy_eq(cframe));
    }

    #[test]
    fn priority_budget_normalizes() {
        let contributions = [
            Contribution {
                weight: 0.5,
                priority: AnimationPriority::Action,
                cframe: CFrame::new(0.0, 2.0, 0.0),
            },
            Contribution {
                weight: 1.0,
                priority: AnimationPriority::Movement,
                cframe: CFrame::IDENTITY,
            },
        ];
        let (cframe, consumed) = blend(&contributions).unwrap();
        assert!((cframe.position().y - 1.0).abs() < 1e-6);
        assert!((consumed - 1.0).abs() < 1e-6);
    }
}
