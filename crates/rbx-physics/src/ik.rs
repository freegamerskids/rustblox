//! Deterministic inverse kinematics for the `IKControl` script API.
//!
//! The solver is a cyclic-coordinate-descent (CCD) pass over a chain of world
//! frames. It rotates each node about its own origin, from the node nearest
//! the end effector toward the chain root, so the end effector's pivot
//! reaches the target. A fixed iteration count and a fixed tolerance bound
//! the work; there is no clock, no randomness and no hash-ordered state, so
//! the same input always produces the same output.
//!
//! The chain has no physical meaning here: the caller passes the world frames
//! of the parts and bones between the chain root and the end effector, plus
//! the end effector's pivot in the last node's local space. The caller applies
//! the result; this module never touches an instance tree or a physics world.
//!
//! The observable rules implemented here are documented in
//! `docs/spec/physics.md` section 3.12: `Position` matches the target
//! position, `Rotation` matches its orientation, `Transform` matches both,
//! `LookAt` moves the effector toward the target and points its look axis at
//! it, `Weight` blends the solved pose with the input pose, and `Pole`
//! chooses which side the intermediate joints bend toward.

use rbx_math::{CFrame, Vector3};

/// The CCD passes one solve may run before it stops.
pub const IK_MAX_ITERATIONS: u32 = 64;

/// The end-effector position error at which a solve counts as converged, in
/// studs.
pub const IK_TOLERANCE: f32 = 1e-3;

/// A segment shorter than this contributes no rotation, in studs.
const MIN_SEGMENT: f32 = 1e-6;

/// What part of the target frame an `IKControl` matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum IkKind {
    /// Match the target's position and orientation.
    #[default]
    Transform,
    /// Match the target's position.
    Position,
    /// Match the target's orientation.
    Rotation,
    /// Move the effector toward the target and point its look axis at it.
    LookAt,
}

impl IkKind {
    /// Whether the kind moves the end effector to the target position.
    pub const fn moves_position(self) -> bool {
        matches!(self, IkKind::Transform | IkKind::Position | IkKind::LookAt)
    }

    /// Whether the kind matches the end effector's orientation.
    pub const fn matches_rotation(self) -> bool {
        matches!(self, IkKind::Transform | IkKind::Rotation | IkKind::LookAt)
    }
}

/// The parameters of one inverse-kinematics solve.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IkRequest<'a> {
    /// The chain's world frames, ordered from the chain root to the node that
    /// owns the end effector.
    pub nodes: &'a [CFrame],
    /// The end effector's pivot relative to the last node.
    pub effector: CFrame,
    /// The world frame the end effector should reach.
    pub target: CFrame,
    /// What part of `target` is matched.
    pub kind: IkKind,
    /// An optional world point the intermediate joints bend toward.
    pub pole: Option<Vector3>,
    /// The blend between the input pose (`0`) and the solved pose (`1`).
    pub weight: f32,
}

/// The result of one inverse-kinematics solve.
#[derive(Debug, Clone, PartialEq)]
pub struct IkSolution {
    /// The solved world frames, one per input node.
    pub nodes: Vec<CFrame>,
    /// The CCD passes that ran.
    pub iterations: u32,
    /// The end-effector position error after the solve, in studs.
    pub error: f32,
}

/// Solves `request` and returns the solved chain.
///
/// The chain root is fixed. Every other node keeps its distance from the
/// previous node: CCD rotates sub-chains about a node's origin, so the segment
/// lengths never change. An unreachable target leaves the chain extended
/// toward it with `error` reporting the remaining distance instead of failing.
pub fn solve(request: &IkRequest<'_>) -> IkSolution {
    let original = request.nodes.to_vec();
    let mut nodes = original.clone();
    if nodes.is_empty() {
        return IkSolution {
            nodes,
            iterations: 0,
            error: 0.0,
        };
    }
    let weight = request.weight.clamp(0.0, 1.0);
    let goal = request.target.position();
    let mut iterations = 0;
    if request.kind.moves_position() {
        for pass in 0..IK_MAX_ITERATIONS {
            iterations = pass + 1;
            for index in (0..nodes.len()).rev() {
                let pivot = nodes[index].position();
                let effector = effector_position(&nodes, &request.effector);
                let to_effector = effector - pivot;
                let to_goal = goal - pivot;
                if to_effector.magnitude() < MIN_SEGMENT || to_goal.magnitude() < MIN_SEGMENT {
                    continue;
                }
                let rotation = rotation_between(to_effector, to_goal);
                rotate_from(&mut nodes, index, pivot, rotation);
            }
            if effector_error(&nodes, &request.effector, goal) <= IK_TOLERANCE {
                break;
            }
        }
    }
    if let Some(pole) = request.pole {
        apply_pole(&mut nodes, &request.effector, pole);
    }
    if request.kind.matches_rotation() {
        match request.kind {
            IkKind::LookAt => orient_look_at(&mut nodes, &request.effector, goal),
            _ => orient_toward(&mut nodes, &request.effector, request.target),
        }
    }
    if weight < 1.0 {
        for (node, start) in nodes.iter_mut().zip(original.iter()) {
            *node = start.lerp(*node, weight);
        }
    }
    let error = effector_error(&nodes, &request.effector, goal);
    IkSolution {
        nodes,
        iterations,
        error,
    }
}

/// The rotation that turns `from` onto `to` along the shortest arc.
///
/// The angle comes from `atan2(|from x to|, from . to)` rather than
/// `acos(from . to)`: the cosine of a near-parallel pair rounds to one in
/// `f32` long before the angle is negligible, which would stall the final CCD
/// passes above the convergence tolerance.
fn rotation_between(from: Vector3, to: Vector3) -> CFrame {
    let from = from.unit();
    let to = to.unit();
    let axis = from.cross(to);
    let sine = axis.magnitude();
    let cosine = from.dot(to);
    if sine < 1e-9 {
        if cosine > 0.0 {
            CFrame::IDENTITY
        } else {
            // Exactly opposite directions have no unique shortest arc; use
            // the well-conditioned perpendicular the math crate provides.
            CFrame::from_rotation_between_vectors(from, to)
        }
    } else {
        CFrame::from_axis_angle(axis, sine.atan2(cosine))
    }
}

/// The world position of the end effector's pivot.
fn effector_position(nodes: &[CFrame], effector: &CFrame) -> Vector3 {
    nodes
        .last()
        .map_or(Vector3::ZERO, |node| (*node * *effector).position())
}

/// The distance between the end effector's pivot and `goal`.
fn effector_error(nodes: &[CFrame], effector: &CFrame, goal: Vector3) -> f32 {
    (effector_position(nodes, effector) - goal).magnitude()
}

/// Rotates every frame from `index` on about the world point `pivot`.
fn rotate_from(nodes: &mut [CFrame], index: usize, pivot: Vector3, rotation: CFrame) {
    let translation = CFrame::from_position(pivot);
    let inverse = CFrame::from_position(-pivot);
    for node in &mut nodes[index..] {
        *node = translation * rotation * inverse * *node;
    }
}

/// Rotates the frames from the bend node on about the root-effector axis so
/// the chain bends toward `pole`.
///
/// The axis passes through the chain root and the end effector's pivot, so the
/// rotation cannot move the end effector. The bend node is the intermediate
/// node furthest from that axis, and the rotation angle puts its offset from
/// the axis in the pole's direction.
fn apply_pole(nodes: &mut [CFrame], effector: &CFrame, pole: Vector3) {
    if nodes.len() < 3 {
        return;
    }
    let root = nodes[0].position();
    let end = effector_position(nodes, effector);
    let axis = end - root;
    let length = axis.magnitude();
    if length < MIN_SEGMENT {
        return;
    }
    let direction = axis / length;
    let mut bend = None;
    let mut best = MIN_SEGMENT;
    for (index, node) in nodes.iter().enumerate().take(nodes.len() - 1).skip(1) {
        let offset = perpendicular(node.position() - root, direction);
        let distance = offset.magnitude();
        if distance > best {
            best = distance;
            bend = Some((index, offset));
        }
    }
    let Some((index, current)) = bend else {
        return;
    };
    let target = perpendicular(pole - root, direction);
    if target.magnitude() < MIN_SEGMENT {
        return;
    }
    let angle = current.angle_signed(target, direction);
    if angle.abs() < 1e-7 {
        return;
    }
    let rotation = CFrame::from_axis_angle(direction, angle);
    let translation = CFrame::from_position(root);
    let inverse = CFrame::from_position(-root);
    for node in &mut nodes[index..] {
        *node = translation * rotation * inverse * *node;
    }
}

/// The part of `vector` perpendicular to the unit vector `direction`.
fn perpendicular(vector: Vector3, direction: Vector3) -> Vector3 {
    vector - direction * vector.dot(direction)
}

/// Rotates the last node about the effector's pivot so the effector frame
/// matches `target`'s orientation.
fn orient_toward(nodes: &mut [CFrame], effector: &CFrame, target: CFrame) {
    let Some(last) = nodes.last().copied() else {
        return;
    };
    let world = last * *effector;
    let delta = target.rotation() * world.rotation().inverse();
    rotate_about_point(nodes, world.position(), delta);
}

/// Rotates the last node about the effector's pivot so the effector's look
/// axis points at `point`.
fn orient_look_at(nodes: &mut [CFrame], effector: &CFrame, point: Vector3) {
    let Some(last) = nodes.last().copied() else {
        return;
    };
    let world = last * *effector;
    let position = world.position();
    let direction = point - position;
    // A pivot exactly on the target has no look direction; the chain's own
    // extension direction is the well-defined fallback.
    let direction = if direction.magnitude() < MIN_SEGMENT {
        position - nodes[0].position()
    } else {
        direction
    };
    if direction.magnitude() < MIN_SEGMENT {
        return;
    }
    let desired = CFrame::look_at(position, position + direction);
    let delta = desired.rotation() * world.rotation().inverse();
    rotate_about_point(nodes, position, delta);
}

/// Rotates the last frame about a world point, keeping the effector pivot in
/// place.
fn rotate_about_point(nodes: &mut [CFrame], point: Vector3, rotation: CFrame) {
    let Some(last) = nodes.last_mut() else {
        return;
    };
    let translation = CFrame::from_position(point);
    let inverse = CFrame::from_position(-point);
    *last = translation * rotation * inverse * *last;
}
