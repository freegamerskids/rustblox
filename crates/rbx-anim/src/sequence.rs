//! `KeyframeSequence` data and keyframe pose evaluation.
//!
//! The public types mirror the instance-tree data (`KeyframeSequence`,
//! `Keyframe`, `Pose`, `KeyframeMarker`) without depending on `rbx-dom`.
//! `SequenceData` is the validated, time-sorted snapshot a track plays;
//! evaluating it produces one local `CFrame` per pose path, with pose easing
//! applied. See `docs/spec/tween-animation.md` sections 7.3, 9.1 and 9.2.

use std::collections::{BTreeMap, BTreeSet};

use rbx_math::CFrame;

use crate::easing::{PoseEasingDirection, PoseEasingStyle, pose_ease};

/// Tolerance for comparing accumulated animation times, in seconds.
const TIME_EPSILON: f32 = 1e-6;

/// The default keyframe name; a keyframe with this name does not fire
/// `KeyframeReached`.
pub const DEFAULT_KEYFRAME_NAME: &str = "Keyframe";

/// The `AnimationPriority` enum.
///
/// The numeric values follow the enum, but blending uses [`Self::rank`]:
/// `Core` has the numeric value `1000` and the **lowest** rank.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum AnimationPriority {
    /// `Core` (value 1000); the lowest rank.
    #[default]
    Core = 1000,
    /// `Idle`.
    Idle = 0,
    /// `Movement`.
    Movement = 1,
    /// `Action`.
    Action = 2,
    /// `Action2`.
    Action2 = 3,
    /// `Action3`.
    Action3 = 4,
    /// `Action4`; the highest rank.
    Action4 = 5,
}

impl AnimationPriority {
    /// The enum item value.
    pub const fn value(self) -> i32 {
        self as i32
    }

    /// Looks up an enum item value; unknown values return `None`.
    pub const fn from_value(value: i32) -> Option<Self> {
        Some(match value {
            1000 => Self::Core,
            0 => Self::Idle,
            1 => Self::Movement,
            2 => Self::Action,
            3 => Self::Action2,
            4 => Self::Action3,
            5 => Self::Action4,
            _ => return None,
        })
    }

    /// The blending rank, from `0` (lowest, `Core`) to `6` (highest,
    /// `Action4`).
    pub const fn rank(self) -> u8 {
        match self {
            Self::Core => 0,
            Self::Idle => 1,
            Self::Movement => 2,
            Self::Action => 3,
            Self::Action2 => 4,
            Self::Action3 => 5,
            Self::Action4 => 6,
        }
    }
}

/// A `Pose`: the local transform one joint receives from a keyframe.
///
/// A pose is named after the joint's `Part1`; its parent pose, if any, is
/// named after `Part0`. Direct children of a keyframe are root poses.
#[derive(Debug, Clone, PartialEq)]
pub struct Pose {
    name: String,
    cframe: CFrame,
    easing_style: PoseEasingStyle,
    easing_direction: PoseEasingDirection,
    sub_poses: Vec<Pose>,
}

impl Pose {
    /// A linear pose named `name`.
    pub fn new(name: impl Into<String>, cframe: CFrame) -> Self {
        Self {
            name: name.into(),
            cframe,
            easing_style: PoseEasingStyle::Linear,
            easing_direction: PoseEasingDirection::In,
            sub_poses: Vec::new(),
        }
    }

    /// Sets the easing used from this pose to the next pose of the channel.
    pub fn with_easing(mut self, style: PoseEasingStyle, direction: PoseEasingDirection) -> Self {
        self.easing_style = style;
        self.easing_direction = direction;
        self
    }

    /// Adds a sub-pose.
    pub fn add_sub_pose(&mut self, pose: Pose) {
        self.sub_poses.push(pose);
    }

    /// The pose name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The local transform relative to the joint's rest arrangement.
    pub const fn cframe(&self) -> CFrame {
        self.cframe
    }

    /// The easing style from this pose to the next pose of the channel.
    pub const fn easing_style(&self) -> PoseEasingStyle {
        self.easing_style
    }

    /// The easing direction from this pose to the next pose.
    pub const fn easing_direction(&self) -> PoseEasingDirection {
        self.easing_direction
    }

    /// The sub-poses, in child order.
    pub fn sub_poses(&self) -> &[Pose] {
        &self.sub_poses
    }

    /// Mutably borrows the sub-poses.
    pub fn sub_poses_mut(&mut self) -> &mut Vec<Pose> {
        &mut self.sub_poses
    }
}

/// A `KeyframeMarker`: a named string value fired when its keyframe is
/// reached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyframeMarker {
    /// The marker's signal name.
    pub name: String,
    /// The string passed to the signal.
    pub value: String,
}

impl KeyframeMarker {
    /// Builds a marker.
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
        }
    }
}

/// A `Keyframe` with its poses and markers.
#[derive(Debug, Clone, PartialEq)]
pub struct Keyframe {
    time: f32,
    name: String,
    poses: Vec<Pose>,
    markers: Vec<KeyframeMarker>,
}

impl Keyframe {
    /// A keyframe at `time` named `name`.
    pub fn new(time: f32, name: impl Into<String>) -> Self {
        Self {
            time,
            name: name.into(),
            poses: Vec::new(),
            markers: Vec::new(),
        }
    }

    /// A keyframe at `time` with the default name.
    pub fn unnamed(time: f32) -> Self {
        Self::new(time, DEFAULT_KEYFRAME_NAME)
    }

    /// The keyframe time in seconds.
    pub const fn time(&self) -> f32 {
        self.time
    }

    /// Sets the keyframe time.
    pub fn set_time(&mut self, time: f32) {
        self.time = time;
    }

    /// The keyframe name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Adds a top-level pose.
    pub fn add_pose(&mut self, pose: Pose) {
        self.poses.push(pose);
    }

    /// Adds a marker.
    pub fn add_marker(&mut self, marker: KeyframeMarker) {
        self.markers.push(marker);
    }

    /// The top-level poses, in child order.
    pub fn poses(&self) -> &[Pose] {
        &self.poses
    }

    /// The markers, in child order.
    pub fn markers(&self) -> &[KeyframeMarker] {
        &self.markers
    }
}

/// A `KeyframeSequence`: the clip data an `Animation` resolves to.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct KeyframeSequence {
    looped: bool,
    priority: AnimationPriority,
    keyframes: Vec<Keyframe>,
}

impl KeyframeSequence {
    /// An empty, non-looping `Core` sequence.
    pub fn new() -> Self {
        Self::default()
    }

    /// The `Loop` property.
    pub const fn looped(&self) -> bool {
        self.looped
    }

    /// Sets the `Loop` property.
    pub fn set_looped(&mut self, looped: bool) {
        self.looped = looped;
    }

    /// The `Priority` property. The unset default is `Core`.
    pub const fn priority(&self) -> AnimationPriority {
        self.priority
    }

    /// Sets the `Priority` property.
    pub fn set_priority(&mut self, priority: AnimationPriority) {
        self.priority = priority;
    }

    /// Adds a keyframe at the end of the child order.
    pub fn add_keyframe(&mut self, keyframe: Keyframe) {
        self.keyframes.push(keyframe);
    }

    /// The keyframes in child order (the order they were added).
    pub fn keyframes(&self) -> &[Keyframe] {
        &self.keyframes
    }

    /// The computed `Length`: the maximum keyframe time, or `0` when the
    /// sequence is empty.
    ///
    /// Negative times count as zero; non-finite times are rejected when the
    /// sequence is loaded.
    pub fn length(&self) -> f32 {
        self.keyframes
            .iter()
            .map(|keyframe| {
                if keyframe.time.is_nan() {
                    0.0
                } else {
                    keyframe.time.max(0.0)
                }
            })
            .fold(0.0, f32::max)
    }
}

/// A channel key: the pose name path from the root pose down.
pub(crate) type PosePath = Vec<String>;

/// The evaluated data of one pose channel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PoseData {
    pub(crate) cframe: CFrame,
    pub(crate) style: PoseEasingStyle,
    pub(crate) direction: PoseEasingDirection,
}

/// One validated keyframe.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct KeyframeData {
    pub(crate) time: f32,
    pub(crate) name: String,
    pub(crate) markers: Vec<(String, String)>,
    pub(crate) poses: BTreeMap<PosePath, PoseData>,
}

/// The validated, time-sorted snapshot a track plays.
///
/// Keyframes are sorted by time with a stable sort, so equal times keep child
/// order. `effective` holds the representative keyframe of each time: the
/// last one in child order.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SequenceData {
    pub(crate) keyframes: Vec<KeyframeData>,
    effective: Vec<usize>,
    length: f32,
    looped: bool,
    priority: AnimationPriority,
}

/// A data validation failure at `LoadAnimation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnimationDataError {
    /// A keyframe time is not finite.
    NonFiniteTime,
    /// A pose `CFrame` contains a non-finite component.
    NonFiniteTransform,
}

impl std::fmt::Display for AnimationDataError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NonFiniteTime => "keyframe time must be finite",
            Self::NonFiniteTransform => "pose transform must be finite",
        })
    }
}

impl std::error::Error for AnimationDataError {}

impl SequenceData {
    /// Snapshots and validates a sequence.
    ///
    /// Negative keyframe times clamp to zero; non-finite times and non-finite
    /// pose transforms are rejected.
    pub(crate) fn compile(sequence: &KeyframeSequence) -> Result<Self, AnimationDataError> {
        let mut keyframes = Vec::with_capacity(sequence.keyframes.len());
        for keyframe in &sequence.keyframes {
            if !keyframe.time.is_finite() {
                return Err(AnimationDataError::NonFiniteTime);
            }
            let mut poses = BTreeMap::new();
            for pose in &keyframe.poses {
                flatten_pose(pose, &mut Vec::new(), &mut poses)?;
            }
            keyframes.push(KeyframeData {
                time: keyframe.time.max(0.0),
                name: keyframe.name.clone(),
                markers: keyframe
                    .markers
                    .iter()
                    .map(|marker| (marker.name.clone(), marker.value.clone()))
                    .collect(),
                poses,
            });
        }
        keyframes.sort_by(|a, b| a.time.total_cmp(&b.time));
        let mut effective: Vec<usize> = Vec::new();
        for (index, keyframe) in keyframes.iter().enumerate() {
            if let Some(&last) = effective.last()
                && keyframes[last].time == keyframe.time
            {
                if let Some(slot) = effective.last_mut() {
                    *slot = index;
                }
                continue;
            }
            effective.push(index);
        }
        let length = keyframes
            .iter()
            .map(|keyframe| keyframe.time)
            .fold(0.0, f32::max);
        Ok(Self {
            keyframes,
            effective,
            length,
            looped: sequence.looped,
            priority: sequence.priority,
        })
    }

    /// The clip length.
    pub(crate) fn length(&self) -> f32 {
        self.length
    }

    /// The sequence's initial `Looped` value.
    pub(crate) fn looped(&self) -> bool {
        self.looped
    }

    /// The sequence's initial `Priority` value.
    pub(crate) fn priority(&self) -> AnimationPriority {
        self.priority
    }

    /// The earliest keyframe time with the given name.
    pub(crate) fn time_of_keyframe(&self, name: &str) -> Option<f32> {
        self.keyframes
            .iter()
            .find(|keyframe| keyframe.name == name)
            .map(|keyframe| keyframe.time)
    }

    /// Evaluates every channel at `time`.
    ///
    /// Before the first effective keyframe and at or after the last one, the
    /// poses of that keyframe are used directly. In between, every channel
    /// present in either endpoint is interpolated; a missing endpoint value
    /// is the identity, and the easing comes from the outgoing pose (or is
    /// linear when that keyframe has no pose for the channel).
    pub(crate) fn evaluate(&self, time: f32) -> BTreeMap<PosePath, CFrame> {
        let Some(&first) = self.effective.first() else {
            return BTreeMap::new();
        };
        let last = *self.effective.last().unwrap_or(&first);
        if time <= self.keyframes[first].time {
            return self.poses_of(first);
        }
        if time >= self.keyframes[last].time {
            return self.poses_of(last);
        }
        let mut span = None;
        for window in self.effective.windows(2) {
            let (start, end) = (window[0], window[1]);
            let start_time = self.keyframes[start].time;
            let end_time = self.keyframes[end].time;
            if time >= start_time && time < end_time {
                span = Some((start, end, start_time, end_time));
                break;
            }
        }
        let Some((start, end, start_time, end_time)) = span else {
            return self.poses_of(last);
        };
        let alpha = (time - start_time) / (end_time - start_time);
        if alpha <= 0.0 {
            return self.poses_of(start);
        }
        let start_frame = &self.keyframes[start];
        let end_frame = &self.keyframes[end];
        let mut paths: BTreeSet<&PosePath> = BTreeSet::new();
        paths.extend(start_frame.poses.keys());
        paths.extend(end_frame.poses.keys());
        let mut result = BTreeMap::new();
        for path in paths {
            let start_value = start_frame
                .poses
                .get(path)
                .map_or(CFrame::IDENTITY, |pose| pose.cframe);
            let end_value = end_frame
                .poses
                .get(path)
                .map_or(CFrame::IDENTITY, |pose| pose.cframe);
            let (style, direction) = start_frame
                .poses
                .get(path)
                .map_or((PoseEasingStyle::Linear, PoseEasingDirection::In), |pose| {
                    (pose.style, pose.direction)
                });
            let eased = pose_ease(alpha, style, direction);
            result.insert(path.clone(), start_value.lerp(end_value, eased));
        }
        result
    }

    fn poses_of(&self, index: usize) -> BTreeMap<PosePath, CFrame> {
        self.keyframes[index]
            .poses
            .iter()
            .map(|(path, pose)| (path.clone(), pose.cframe))
            .collect()
    }

    /// Keyframe indices crossed by forward playback from `from` to `to`.
    ///
    /// The interval is `(from, to]` unless `from_inclusive` is set, in which
    /// case it is `[from, to]`. `to_inclusive` controls the upper bound; both
    /// bounds use a small tolerance for accumulated times.
    pub(crate) fn forward_indices(
        &self,
        from: f32,
        to: f32,
        from_inclusive: bool,
        to_inclusive: bool,
    ) -> Vec<usize> {
        self.keyframes
            .iter()
            .enumerate()
            .filter(|(_, keyframe)| {
                let above = if from_inclusive {
                    keyframe.time >= from - TIME_EPSILON
                } else {
                    keyframe.time > from
                };
                let below = if to_inclusive {
                    keyframe.time <= to + TIME_EPSILON
                } else {
                    keyframe.time < to
                };
                above && below
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// Keyframe indices crossed by reverse playback, in descending time.
    ///
    /// The interval is `[from, to)` mapped to `to < time <= from`; the
    /// `from_inclusive` and `to_inclusive` flags mirror the forward call.
    /// Equal-time groups are returned with their child order reversed.
    pub(crate) fn reverse_indices(
        &self,
        lower: f32,
        upper: f32,
        lower_inclusive: bool,
        upper_inclusive: bool,
    ) -> Vec<usize> {
        let mut indices: Vec<usize> = self
            .keyframes
            .iter()
            .enumerate()
            .filter(|(_, keyframe)| {
                let above = if lower_inclusive {
                    keyframe.time >= lower - TIME_EPSILON
                } else {
                    keyframe.time > lower
                };
                let below = if upper_inclusive {
                    keyframe.time <= upper + TIME_EPSILON
                } else {
                    keyframe.time < upper
                };
                above && below
            })
            .map(|(index, _)| index)
            .collect();
        indices.reverse();
        indices
    }
}

/// Collects a pose and its sub-poses into path-keyed channel data.
fn flatten_pose(
    pose: &Pose,
    prefix: &mut PosePath,
    out: &mut BTreeMap<PosePath, PoseData>,
) -> Result<(), AnimationDataError> {
    if !components_are_finite(pose.cframe) {
        return Err(AnimationDataError::NonFiniteTransform);
    }
    prefix.push(pose.name.clone());
    out.insert(
        prefix.clone(),
        PoseData {
            cframe: pose.cframe,
            style: pose.easing_style,
            direction: pose.easing_direction,
        },
    );
    for sub_pose in &pose.sub_poses {
        flatten_pose(sub_pose, prefix, out)?;
    }
    prefix.pop();
    Ok(())
}

/// Whether every component of a frame is finite.
fn components_are_finite(cframe: CFrame) -> bool {
    cframe
        .get_components()
        .iter()
        .all(|value| value.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rbx_math::Vector3;

    fn yaw(degrees: f32) -> CFrame {
        CFrame::angles(0.0, degrees.to_radians(), 0.0)
    }

    #[test]
    fn length_and_sorting() {
        let mut sequence = KeyframeSequence::new();
        sequence.add_keyframe(Keyframe::unnamed(2.0));
        sequence.add_keyframe(Keyframe::unnamed(0.5));
        assert_eq!(sequence.length(), 2.0);
        let data = SequenceData::compile(&sequence).unwrap();
        assert_eq!(data.keyframes[0].time, 0.5);
        assert_eq!(data.keyframes[1].time, 2.0);
    }

    #[test]
    fn invalid_data_is_rejected() {
        let mut sequence = KeyframeSequence::new();
        sequence.add_keyframe(Keyframe::unnamed(f32::NAN));
        assert_eq!(
            SequenceData::compile(&sequence),
            Err(AnimationDataError::NonFiniteTime)
        );

        let mut sequence = KeyframeSequence::new();
        let mut keyframe = Keyframe::unnamed(0.0);
        keyframe.add_pose(Pose::new(
            "Arm",
            CFrame::from_components(
                f32::NAN,
                0.0,
                0.0,
                1.0,
                0.0,
                0.0,
                0.0,
                1.0,
                0.0,
                0.0,
                0.0,
                1.0,
            ),
        ));
        sequence.add_keyframe(keyframe);
        assert_eq!(
            SequenceData::compile(&sequence),
            Err(AnimationDataError::NonFiniteTransform)
        );
    }

    #[test]
    fn interpolation_uses_the_outgoing_pose_easing() {
        let mut sequence = KeyframeSequence::new();
        let mut first = Keyframe::unnamed(0.0);
        first.add_pose(
            Pose::new("Arm", CFrame::IDENTITY)
                .with_easing(PoseEasingStyle::CubicV2, PoseEasingDirection::Out),
        );
        let mut second = Keyframe::unnamed(1.0);
        second.add_pose(Pose::new("Arm", yaw(90.0)));
        sequence.add_keyframe(first);
        sequence.add_keyframe(second);
        let data = SequenceData::compile(&sequence).unwrap();
        let poses = data.evaluate(0.5);
        let path = vec!["Arm".to_owned()];
        let rotation = poses[&path].rotation() * Vector3::Z_AXIS;
        // 0.125 of 90 degrees is 11.25 degrees.
        assert!((rotation.x.atan2(rotation.z) - 11.25f32.to_radians()).abs() < 1e-4);
    }

    #[test]
    fn missing_endpoint_uses_identity() {
        let mut sequence = KeyframeSequence::new();
        let mut first = Keyframe::unnamed(0.0);
        first.add_pose(Pose::new("Arm", CFrame::new(0.0, 2.0, 0.0)));
        sequence.add_keyframe(first);
        let mut second = Keyframe::unnamed(2.0);
        second.add_pose(Pose::new("Other", CFrame::IDENTITY));
        sequence.add_keyframe(second);
        let data = SequenceData::compile(&sequence).unwrap();
        let poses = data.evaluate(1.0);
        let path = vec!["Arm".to_owned()];
        assert!((poses[&path].position().y - 1.0).abs() < 1e-6);
    }
}
