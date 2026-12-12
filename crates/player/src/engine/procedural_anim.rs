//! The rustblox-original procedural character animation.
//!
//! This module implements `docs/spec/humanoid-character.md` section 3.14: a
//! numeric replacement for the default character animation that poses the
//! body with `Motor6D.Transform` rotations. It never creates an `Animation`
//! instance, never fetches an asset and never fires an animation-track event.
//!
//! The animator runs on every player character in `Workspace`, local and
//! remote. A character model with the
//! `RustbloxDisableDefaultAnimation = true` attribute is left untouched.

use std::cell::RefCell;
use std::collections::HashMap;

use rbx_dom::{Dom, Instance};
use rbx_math::{CFrame, Vector3};
use rbx_script::{AnimProvider, CharacterService};
use rbx_variant::Variant;

use super::character::state;
use super::humanoid::CharacterSystem;

/// Material enum value of `Air`, the no-floor material.
const MATERIAL_AIR: u32 = 1792;

/// `R15` part and joint names are welded; `R6` names contain spaces. The
/// animator resolves either spelling for each joint.
const R6_JOINTS: [(&str, &str); 5] = [
    ("Left Shoulder", "LeftShoulder"),
    ("Right Shoulder", "RightShoulder"),
    ("Left Hip", "LeftHip"),
    ("Right Hip", "RightHip"),
    ("Neck", "Neck"),
];

/// The numeric parameters of the procedural animation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AnimationConfig {
    /// Pose cross-fade time in seconds.
    pub blend_time: f64,
    /// Ground speed that the cycle amplitudes normalise to, in studs/s.
    pub walk_speed: f32,
    /// Stride length in studs; the walk cycle is `speed / stride` Hz.
    pub stride: f32,
    /// Idle cycle frequency in Hz.
    pub idle_frequency: f32,
    /// Climb and swim cycle frequency in Hz.
    pub climb_frequency: f32,
    /// Walk shoulder and hip swing at full amplitude, in degrees.
    pub walk_swing: f32,
    /// Walk neck swing, in degrees.
    pub walk_neck: f32,
    /// Idle neck swing, in degrees.
    pub idle_neck: f32,
    /// Idle shoulder swing, in degrees.
    pub idle_shoulder: f32,
}

impl Default for AnimationConfig {
    fn default() -> Self {
        Self {
            blend_time: 0.1,
            walk_speed: 16.0,
            stride: 4.0,
            idle_frequency: 0.5,
            climb_frequency: 1.0,
            walk_swing: 30.0,
            walk_neck: 3.0,
            idle_neck: 2.0,
            idle_shoulder: 1.5,
        }
    }
}

/// One of the poses the selector can produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharacterPose {
    /// Standing still.
    Idle,
    /// The walk/run cycle.
    Walk,
    /// Takeoff.
    Jump,
    /// Airtime.
    Fall,
    /// The short landing crouch.
    Land,
    /// Climb cycle.
    Climb,
    /// Swim cycle.
    Swim,
    /// Sitting.
    Sit,
}

/// One joint's canonical name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Joint {
    LeftShoulder,
    RightShoulder,
    LeftHip,
    RightHip,
    Neck,
}

impl Joint {
    fn index(self) -> usize {
        match self {
            Self::LeftShoulder => 0,
            Self::RightShoulder => 1,
            Self::LeftHip => 2,
            Self::RightHip => 3,
            Self::Neck => 4,
        }
    }
}

const JOINTS: [Joint; 5] = [
    Joint::LeftShoulder,
    Joint::RightShoulder,
    Joint::LeftHip,
    Joint::RightHip,
    Joint::Neck,
];

/// One character's animation state.
#[derive(Debug)]
struct PoseRuntime {
    pose: CharacterPose,
    spawned_at: f64,
    pose_started: f64,
    phase: f32,
    blend_elapsed: f64,
    source: [CFrame; 5],
    current: [CFrame; 5],
    last_root: Option<Vector3>,
}

/// The per-character procedural animation runtime.
#[derive(Debug)]
pub struct ProceduralAnimator {
    config: AnimationConfig,
    runtimes: HashMap<u64, PoseRuntime>,
}

impl Default for ProceduralAnimator {
    fn default() -> Self {
        Self::new()
    }
}

impl ProceduralAnimator {
    /// An animator with the spec's default parameters.
    pub fn new() -> Self {
        Self {
            config: AnimationConfig::default(),
            runtimes: HashMap::new(),
        }
    }

    /// The numeric configuration.
    pub fn config(&self) -> &AnimationConfig {
        &self.config
    }

    /// Replaces the numeric configuration.
    pub fn set_config(&mut self, config: AnimationConfig) {
        self.config = config;
    }

    /// Forgets every character, for example when a place is unloaded.
    pub fn clear(&mut self) {
        self.runtimes.clear();
    }

    /// Advances every player character by one frame.
    ///
    /// `characters` is the model/Humanoid pair of every player character in
    /// `Workspace`. The function writes `Motor6D.Transform` only when no
    /// script `AnimationTrack` is playing on the character.
    pub(crate) fn update(
        &mut self,
        dom: &Dom,
        characters: &[(Instance, Instance)],
        character_system: &mut CharacterSystem,
        anim: &RefCell<dyn AnimProvider>,
        time: f64,
        dt: f64,
    ) {
        let mut alive = Vec::with_capacity(characters.len());
        for (model, humanoid) in characters {
            let key = model.referent().get();
            alive.push(key);
            if disabled(model) || has_playing_script_animation(model, anim) {
                continue;
            }
            let humanoid_ref = humanoid.referent();
            let known_state = character_system.state_of(humanoid_ref);
            let speed = match known_state {
                Some(_) => character_system
                    .humanoid_get_relative_velocity_at_floor(humanoid_ref)
                    .magnitude(),
                None => 0.0,
            };
            let root_position = character_root_position(model);
            let runtime = self.runtimes.entry(key).or_insert_with(|| {
                let pose = select_pose(known_state, infer_pose(humanoid, speed), speed)
                    .unwrap_or(CharacterPose::Idle);
                PoseRuntime {
                    pose,
                    spawned_at: time,
                    pose_started: time,
                    phase: 0.0,
                    blend_elapsed: f64::INFINITY,
                    source: [CFrame::IDENTITY; 5],
                    current: [CFrame::IDENTITY; 5],
                    last_root: root_position,
                }
            });
            let speed = match known_state {
                Some(_) => speed,
                None => runtime
                    .last_root
                    .map(|previous| {
                        root_position
                            .map(|current| (current - previous).magnitude() / dt.max(1.0e-9) as f32)
                            .unwrap_or(0.0)
                    })
                    .unwrap_or(0.0),
            };
            let inferred = infer_pose(humanoid, speed);
            let Some(pose) = select_pose(known_state, inferred, speed) else {
                runtime.last_root = root_position;
                continue;
            };
            let new_pose = pose != runtime.pose;
            if new_pose {
                runtime.source = runtime.current;
                runtime.blend_elapsed = 0.0;
                runtime.pose = pose;
                runtime.pose_started = time;
                if pose == CharacterPose::Walk {
                    runtime.phase = 0.0;
                }
            }
            if pose == CharacterPose::Walk {
                let frequency = speed / self.config.stride;
                runtime.phase += std::f32::consts::TAU * frequency * dt as f32;
            }
            let target = pose_targets(&self.config, pose, runtime, time, speed);
            let blend = if new_pose { 0.0 } else { runtime.blend_elapsed };
            let alpha = if !blend.is_finite() || blend >= self.config.blend_time {
                1.0
            } else {
                (blend / self.config.blend_time) as f32
            };
            let mut next = [CFrame::IDENTITY; 5];
            for joint in JOINTS {
                let index = joint.index();
                next[index] = if alpha >= 1.0 {
                    target[index]
                } else {
                    runtime.source[index].lerp(target[index], alpha.clamp(0.0, 1.0))
                };
            }
            runtime.current = next;
            runtime.blend_elapsed += dt;
            runtime.last_root = root_position;

            let animator = model
                .find_first_child_of_class("Animator")
                .or_else(|| humanoid.find_first_child_of_class("Animator"));
            if let Some(animator) = animator {
                let active = {
                    let mut provider = anim.borrow_mut();
                    let tracks = provider.playing_tracks(animator.referent());
                    tracks.into_iter().any(|track| {
                        provider
                            .track_info(track)
                            .is_some_and(|info| info.is_playing && info.weight_current > 0.0)
                    })
                };
                if active {
                    // A script track with weight takes the joint budget from
                    // the native `Core` pose; leave the joints to it.
                    continue;
                }
            }
            let joints = joint_instances(model);
            for joint in JOINTS {
                let Some(instance) = joints[joint.index()].as_ref() else {
                    continue;
                };
                let transform = runtime.current[joint.index()];
                dom.without_event_observer(|| {
                    let _ = instance.load_property("Transform", Variant::CFrame(transform));
                });
            }
        }
        self.runtimes.retain(|key, _| alive.contains(key));
    }
}

/// Builds one pose's joint targets.
fn pose_targets(
    config: &AnimationConfig,
    pose: CharacterPose,
    runtime: &PoseRuntime,
    time: f64,
    speed: f32,
) -> [CFrame; 5] {
    let mut targets = [CFrame::IDENTITY; 5];
    let t = (time - runtime.pose_started).max(0.0) as f32;
    match pose {
        CharacterPose::Idle => {
            let idle_time = (time - runtime.spawned_at).max(0.0) as f32;
            let cycle = (std::f32::consts::TAU * config.idle_frequency * idle_time).sin();
            targets[Joint::Neck.index()] = rotate_x(config.idle_neck.to_radians() * cycle);
            let swing = config.idle_shoulder.to_radians() * cycle;
            targets[Joint::LeftShoulder.index()] = rotate_x(swing);
            targets[Joint::RightShoulder.index()] = rotate_x(-swing);
        }
        CharacterPose::Walk => {
            let s = (speed / config.walk_speed).clamp(0.0, 1.5);
            let amplitude = config.walk_swing.to_radians() * s.min(1.0);
            let sine = runtime.phase.sin();
            targets[Joint::LeftShoulder.index()] = rotate_x(amplitude * sine);
            targets[Joint::RightShoulder.index()] = rotate_x(-amplitude * sine);
            targets[Joint::LeftHip.index()] = rotate_x(-amplitude * sine);
            targets[Joint::RightHip.index()] = rotate_x(amplitude * sine);
            targets[Joint::Neck.index()] =
                rotate_x(config.walk_neck.to_radians() * (2.0 * runtime.phase).sin());
        }
        CharacterPose::Jump => {
            targets[Joint::LeftShoulder.index()] = rotate_x(-55.0_f32.to_radians());
            targets[Joint::RightShoulder.index()] = rotate_x(-55.0_f32.to_radians());
            targets[Joint::LeftHip.index()] = rotate_x(20.0_f32.to_radians());
            targets[Joint::RightHip.index()] = rotate_x(20.0_f32.to_radians());
            targets[Joint::Neck.index()] = rotate_x(-5.0_f32.to_radians());
        }
        CharacterPose::Fall => {
            targets[Joint::LeftShoulder.index()] = rotate_z(-55.0_f32.to_radians());
            targets[Joint::RightShoulder.index()] = rotate_z(55.0_f32.to_radians());
            targets[Joint::LeftHip.index()] = rotate_x(10.0_f32.to_radians());
            targets[Joint::RightHip.index()] = rotate_x(10.0_f32.to_radians());
            targets[Joint::Neck.index()] = rotate_x(5.0_f32.to_radians());
        }
        CharacterPose::Land => {
            targets[Joint::LeftHip.index()] = rotate_x(25.0_f32.to_radians());
            targets[Joint::RightHip.index()] = rotate_x(25.0_f32.to_radians());
        }
        CharacterPose::Climb => {
            let sine = (std::f32::consts::TAU * config.climb_frequency * t).sin();
            targets[Joint::LeftShoulder.index()] = rotate_x(45.0_f32.to_radians() * sine);
            targets[Joint::RightShoulder.index()] = rotate_x(-45.0_f32.to_radians() * sine);
            targets[Joint::LeftHip.index()] = rotate_x(-30.0_f32.to_radians() * sine);
            targets[Joint::RightHip.index()] = rotate_x(30.0_f32.to_radians() * sine);
        }
        CharacterPose::Swim => {
            let sine = (std::f32::consts::TAU * config.climb_frequency * t).sin();
            targets[Joint::LeftShoulder.index()] = rotate_x(60.0_f32.to_radians() * sine);
            targets[Joint::RightShoulder.index()] = rotate_x(-60.0_f32.to_radians() * sine);
            targets[Joint::LeftHip.index()] = rotate_x(-20.0_f32.to_radians() * sine);
            targets[Joint::RightHip.index()] = rotate_x(20.0_f32.to_radians() * sine);
            targets[Joint::Neck.index()] = rotate_x(-15.0_f32.to_radians());
        }
        CharacterPose::Sit => {
            targets[Joint::LeftHip.index()] = rotate_x(90.0_f32.to_radians());
            targets[Joint::RightHip.index()] = rotate_x(90.0_f32.to_radians());
        }
    }
    targets
}

/// A state the animator can resolve from the tree alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct InferredPose {
    pose: CharacterPose,
}

/// Reads the state properties a replica carries when no controller runtime is
/// available on this host.
fn infer_pose(humanoid: &Instance, speed: f32) -> InferredPose {
    if bool_property(humanoid, "Sit") {
        return InferredPose {
            pose: CharacterPose::Sit,
        };
    }
    let floor = match humanoid.get_property("FloorMaterial") {
        Some(Variant::Enum(value)) => value.0,
        _ => MATERIAL_AIR,
    };
    let pose = if floor == MATERIAL_AIR {
        CharacterPose::Fall
    } else if speed < 0.05 {
        CharacterPose::Idle
    } else {
        CharacterPose::Walk
    };
    InferredPose { pose }
}

/// Chooses the pose for a state and speed.
///
/// `None` means the state holds its last pose and the joints are left alone.
fn select_pose(
    state_value: Option<u32>,
    inferred: InferredPose,
    speed: f32,
) -> Option<CharacterPose> {
    match state_value {
        Some(value) => match value {
            state::LANDED => Some(CharacterPose::Land),
            state::RUNNING => Some(if speed < 0.05 {
                CharacterPose::Idle
            } else {
                CharacterPose::Walk
            }),
            state::JUMPING => Some(CharacterPose::Jump),
            state::FREEFALL => Some(CharacterPose::Fall),
            state::CLIMBING => Some(CharacterPose::Climb),
            state::SWIMMING => Some(CharacterPose::Swim),
            state::SEATED => Some(CharacterPose::Sit),
            state::FALLING_DOWN | state::RAGDOLL | state::GETTING_UP => Some(CharacterPose::Fall),
            state::DEAD | state::PHYSICS | state::FLYING | state::PLATFORM_STANDING => None,
            _ => None,
        },
        None => Some(inferred.pose),
    }
}

/// Whether the place or the character disabled the native animator.
/// Whether a script animation track is playing on any `Animator` below the
/// character.
///
/// The default `Animate` LocalScript owns the joints while it plays; the
/// procedural fallback must not overwrite its `Motor6D.Transform` writes.
fn has_playing_script_animation(model: &Instance, anim: &RefCell<dyn AnimProvider>) -> bool {
    for descendant in model.descendants() {
        if !descendant.is_a("Animator") {
            continue;
        }
        if !anim
            .borrow_mut()
            .playing_tracks(descendant.referent())
            .is_empty()
        {
            return true;
        }
    }
    false
}

fn disabled(model: &Instance) -> bool {
    matches!(
        model.get_attribute("RustbloxDisableDefaultAnimation"),
        Some(Variant::Bool(true))
    )
}

/// The character root's current position.
fn character_root_position(model: &Instance) -> Option<Vector3> {
    let root = super::character::find_root(model)?;
    match root.get_property("CFrame") {
        Some(Variant::CFrame(cframe)) => Some(cframe.position()),
        _ => None,
    }
}

/// Resolves the five animated `Motor6D` joints of a rig.
fn joint_instances(model: &Instance) -> [Option<Instance>; 5] {
    let mut joints: [Option<Instance>; 5] = std::array::from_fn(|_| None);
    for descendant in model.descendants() {
        if !descendant.is_a("Motor6D") {
            continue;
        }
        let name = descendant.name();
        for (index, (r6, r15)) in R6_JOINTS.iter().enumerate() {
            if name == *r6 || name == *r15 {
                joints[index] = Some(descendant);
                break;
            }
        }
    }
    joints
}

/// A rotation about the character's local `+X` axis in radians.
fn rotate_x(radians: f32) -> CFrame {
    CFrame::from_axis_angle(Vector3::X_AXIS, radians)
}

/// A rotation about the character's local `+Z` axis in radians.
fn rotate_z(radians: f32) -> CFrame {
    CFrame::from_axis_angle(Vector3::Z_AXIS, radians)
}

fn bool_property(instance: &Instance, name: &str) -> bool {
    matches!(instance.get_property(name), Some(Variant::Bool(true)))
}
